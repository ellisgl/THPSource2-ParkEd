//! Piece shape derived from a model's bounding box (and kind).

use crate::kind::KIND_SOLID;
use parked_prk::{CELL_SIZE, LAYER_HEIGHT};

/// Grid cell count for an extent along one axis, matching the game's
/// `in_set_data` (`THPSource2-Linux/src/runtime/gen_objs_pool.cpp`).
///
/// Rounds up only if the leftover is within 3 units of a full cell — pieces
/// near but under a boundary take just one cell.
pub fn extent_to_cells(extent: i32, unit: i32) -> i32 {
    let cells = extent / unit;
    if extent % unit > unit - 4 { cells + 1 } else { cells }
}

/// Grid footprint and local offsets of a piece, derived from its bounding
/// box.
///
/// `bbox` fields are in game units in the order `(xmax, xmin, ymax, ymin,
/// zmax, zmin)` — matching `parked_data::read_psx_model_bboxes`. `kind` is
/// the piece-record kind byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PieceShape {
    pub xmin: i32,
    pub xmax: i32,
    pub zmin: i32,
    pub zmax: i32,
    pub width: i32,
    pub depth: i32,
    pub layers: i32,
}

impl PieceShape {
    pub fn from_bbox(bbox: [i16; 6], kind: u8) -> Self {
        let [xmax, xmin, ymax, ymin, zmax, zmin] = bbox.map(i32::from);
        let width = extent_to_cells(xmax - xmin, CELL_SIZE);
        let depth = extent_to_cells(zmax - zmin, CELL_SIZE);
        let layers_raw = extent_to_cells(ymax - ymin, LAYER_HEIGHT);
        let layers = if kind & KIND_SOLID != 0 { layers_raw.max(1) } else { 1 };
        Self { xmin, xmax, zmin, zmax, width, depth, layers }
    }

    /// `(width, depth)` in cells after `rotation` quarter turns.
    pub fn footprint(self, rotation: u8) -> (i32, i32) {
        if rotation & 1 != 0 { (self.depth, self.width) } else { (self.width, self.depth) }
    }

    /// `(a, b)`: how far the piece's origin sits from the cell corner, in
    /// game units, after `rotation` quarter turns (`turn_piece` in the game).
    pub fn offsets(self, rotation: u8) -> (i32, i32) {
        match rotation & 3 {
            0 => (-self.xmin, self.zmax),
            1 => (self.zmax, self.xmax),
            2 => (self.xmax, -self.zmin),
            _ => (-self.zmin, -self.xmin),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extent_boundary() {
        assert_eq!(extent_to_cells(CELL_SIZE, CELL_SIZE), 1);
        // Leftover of exactly CELL_SIZE-3 rounds up (past the "> unit - 4" threshold).
        assert_eq!(extent_to_cells(CELL_SIZE + CELL_SIZE - 3, CELL_SIZE), 2);
        // Leftover of CELL_SIZE-4 does not.
        assert_eq!(extent_to_cells(CELL_SIZE + CELL_SIZE - 4, CELL_SIZE), 1);
    }

    #[test]
    fn solid_keeps_layer_count_floor_otherwise() {
        // Tall piece (y extent of 3 layers) — KIND_SOLID keeps 3, no-solid clamps to 1.
        let tall = [CELL_SIZE as i16, 0, (LAYER_HEIGHT * 3) as i16, 0, CELL_SIZE as i16, 0];
        assert_eq!(PieceShape::from_bbox(tall, KIND_SOLID).layers, 3);
        assert_eq!(PieceShape::from_bbox(tall, 0).layers, 1);
    }

    #[test]
    fn footprint_swaps_on_odd_rotation() {
        let shape = PieceShape {
            xmin: 0,
            xmax: CELL_SIZE,
            zmin: 0,
            zmax: CELL_SIZE * 2,
            width: 1,
            depth: 2,
            layers: 1,
        };
        assert_eq!(shape.footprint(0), (1, 2));
        assert_eq!(shape.footprint(1), (2, 1));
        assert_eq!(shape.footprint(2), (1, 2));
        assert_eq!(shape.footprint(3), (2, 1));
    }

    #[test]
    fn offsets_rotate_as_expected() {
        let s = PieceShape { xmin: -10, xmax: 30, zmin: -5, zmax: 20, width: 1, depth: 1, layers: 1 };
        assert_eq!(s.offsets(0), (10, 20));
        assert_eq!(s.offsets(1), (20, 30));
        assert_eq!(s.offsets(2), (30, 5));
        assert_eq!(s.offsets(3), (5, 10));
    }
}
