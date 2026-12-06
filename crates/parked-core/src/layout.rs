//! Park layout: which pieces go where, including the generated floor.
//!
//! Ported from `piece_grid`, `floor_grid` and `layout` in
//! `io_thps_scene/thps2_park.py`, which themselves follow `build_floor_table`
//! in `THPSource2-Linux/src/runtime/level_gen_pieces.cpp`.

use std::collections::HashMap;

use parked_data::PieceTables;
use parked_prk::{Park, EMPTY_REF, NUM_LAYERS};

use crate::kind::{FILL_2X1_IDS, FILL_2X2_IDS, FILL_IDS, KIND_NO_FLOOR, KIND_SOLID, KIND_SUNKEN};
use crate::placement::{position_of, Placement};
use crate::shape::PieceShape;
use crate::CoreError;

/// One `(piece_id, rotation)` slot. An empty slot has `piece_id = None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LayerSlot {
    pub piece_id: Option<u8>,
    pub rotation: u8,
}

impl LayerSlot {
    pub const EMPTY: Self = Self { piece_id: None, rotation: 0 };

    pub fn filled(piece_id: u8, rotation: u8) -> Self {
        Self { piece_id: Some(piece_id), rotation }
    }

    pub fn is_empty(self) -> bool {
        self.piece_id.is_none()
    }
}

/// One cell's `NUM_LAYERS` slots.
pub type LayerStack = [LayerSlot; NUM_LAYERS];

/// `[depth][width][NUM_LAYERS]` grid of layer slots, stored row-major.
#[derive(Debug, Clone)]
pub struct Grid {
    width: u32,
    depth: u32,
    stacks: Vec<LayerStack>,
}

impl Grid {
    pub fn empty(width: u32, depth: u32) -> Self {
        let stack: LayerStack = [LayerSlot::EMPTY; NUM_LAYERS];
        Self { width, depth, stacks: vec![stack; (width * depth) as usize] }
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn depth(&self) -> u32 {
        self.depth
    }

    pub fn stack(&self, x: u32, z: u32) -> &LayerStack {
        &self.stacks[(z * self.width + x) as usize]
    }

    pub fn get(&self, x: u32, z: u32, layer: u32) -> LayerSlot {
        self.stacks[(z * self.width + x) as usize][layer as usize]
    }

    pub fn set(&mut self, x: u32, z: u32, layer: u32, slot: LayerSlot) {
        self.stacks[(z * self.width + x) as usize][layer as usize] = slot;
    }

    pub fn set_id(&mut self, x: u32, z: u32, layer: u32, piece_id: Option<u8>) {
        self.stacks[(z * self.width + x) as usize][layer as usize].piece_id = piece_id;
    }

    fn id_at(&self, x: i32, z: i32, layer: i32) -> Option<u8> {
        if layer < 0
            || x < 0
            || z < 0
            || (layer as usize) >= NUM_LAYERS
            || (x as u32) >= self.width
            || (z as u32) >= self.depth
        {
            return None;
        }
        self.get(x as u32, z as u32, layer as u32).piece_id
    }
}

fn translate_slot(
    tables: &PieceTables,
    position: u8,
    rotation: u8,
    theme: u32,
) -> Result<LayerSlot, CoreError> {
    let v = tables.translate(position, theme)?;
    if v == parked_data::pieces::EMPTY {
        Ok(LayerSlot::EMPTY)
    } else {
        Ok(LayerSlot::filled(v as u8, rotation))
    }
}

/// The park's cells as theme piece IDs.
pub fn piece_grid(park: &Park, tables: &PieceTables) -> Result<Grid, CoreError> {
    let (width, depth) = park.size()?;
    let mut grid = Grid::empty(width, depth);
    for z in 0..depth {
        for x in 0..width {
            let cell = park.cell(x, z)?;
            for k in 0..NUM_LAYERS {
                if (k as u8) < cell.layers && cell.refs[k] != EMPTY_REF {
                    let slot = translate_slot(tables, cell.refs[k], cell.rotations[k], park.theme)?;
                    grid.set(x, z, k as u32, slot);
                }
            }
        }
    }
    Ok(grid)
}

/// The fill pieces under the park's stacks, merged into 2x2 and 2x1 pieces.
///
/// With `in_game = false` only the ground layer is filled, matching the
/// Blender preview mode in the Python module.
pub fn floor_grid(
    park: &Park,
    tables: &PieceTables,
    shapes: &HashMap<u8, PieceShape>,
    in_game: bool,
) -> Result<Grid, CoreError> {
    let (width, depth) = park.size()?;
    let theme = park.theme;

    let mut fill = [0u8; NUM_LAYERS];
    let mut fill_2x1 = [0u8; NUM_LAYERS];
    let mut fill_2x2 = [0u8; NUM_LAYERS];
    for i in 0..NUM_LAYERS {
        fill[i] = tables.theme_id(FILL_IDS[i], theme)?;
        fill_2x1[i] = tables.theme_id(FILL_2X1_IDS[i], theme)?;
        fill_2x2[i] = tables.theme_id(FILL_2X2_IDS[i], theme)?;
    }

    let pieces = piece_grid(park, tables)?;
    let mut floor = Grid::empty(width, depth);

    // Lay down the raw fill under every stack.
    for z in 0..depth {
        for x in 0..width {
            let layers = park.cell(x, z)?.layers as u32;
            for y in 0..NUM_LAYERS as u32 {
                if y < layers {
                    floor.set(x, z, y, LayerSlot::filled(fill[y as usize], 0));
                }
            }
        }
    }

    // Carve out where real pieces occupy the floor.
    for y in 0..NUM_LAYERS as u32 {
        for z in 0..depth {
            for x in 0..width {
                if y >= park.cell(x, z)?.layers as u32 {
                    continue;
                }
                let slot = pieces.get(x, z, y);
                let Some(piece_id) = slot.piece_id else { continue };
                let shape = shapes
                    .get(&piece_id)
                    .copied()
                    .ok_or(CoreError::MissingShape(piece_id as u16))?;
                let (w, d) = shape.footprint(slot.rotation);
                let (w, d) = (w as u32, d as u32);
                let kind = tables.kind(piece_id, theme);
                let height = shape.layers as u32;
                if z + d > depth {
                    return Err(CoreError::PieceOffGrid { x, z });
                }
                if kind & KIND_SOLID != 0 {
                    let first = if y == 0 { 1u32 } else { 0 };
                    for zz in z..z + d {
                        for xx in x..x + w {
                            for j in 0..height.saturating_sub(first) {
                                clear_floor(&mut floor, xx as i32, zz as i32, (y + first + j) as i32);
                            }
                        }
                    }
                }
                if kind & KIND_NO_FLOOR != 0 {
                    for zz in z..z + d {
                        for xx in x..x + w {
                            clear_floor(&mut floor, xx as i32, zz as i32, y as i32);
                        }
                    }
                }
                if in_game && (kind & KIND_SUNKEN) != 0 && y > 0 {
                    for zz in z..z + d {
                        for xx in x..x + w {
                            clear_floor(&mut floor, xx as i32, zz as i32, y as i32);
                        }
                    }
                }
            }
        }
    }

    // Merge 2x2 fills.
    let layer_count = if in_game { NUM_LAYERS as u32 } else { 1 };
    for a in 0..layer_count {
        let mut zi = 0u32;
        while zi + 1 < depth {
            let mut xi = 0u32;
            while xi + 1 < width {
                let cells = [(xi, zi), (xi + 1, zi), (xi, zi + 1), (xi + 1, zi + 1)];
                let all_match = cells.iter().all(|&(cx, cz)| {
                    floor.id_at(cx as i32, cz as i32, a as i32) == Some(fill[a as usize])
                });
                if all_match {
                    floor.set_id(xi, zi, a, Some(fill_2x2[a as usize]));
                    for &(cx, cz) in &cells[1..] {
                        floor.set_id(cx, cz, a, None);
                    }
                }
                xi += 2;
            }
            zi += 2;
        }
    }

    // Merge 2x1 fills — prefer east-west, then north-south.
    for a in 0..layer_count {
        for zi in 0..depth {
            for xi in 0..width {
                if floor.get(xi, zi, a).piece_id != Some(fill[a as usize]) {
                    continue;
                }
                if xi + 1 < width
                    && floor.get(xi + 1, zi, a).piece_id == Some(fill[a as usize])
                {
                    floor.set(xi, zi, a, LayerSlot::filled(fill_2x1[a as usize], 0));
                    floor.set_id(xi + 1, zi, a, None);
                } else if zi + 1 < depth
                    && floor.get(xi, zi + 1, a).piece_id == Some(fill[a as usize])
                {
                    floor.set(xi, zi, a, LayerSlot::filled(fill_2x1[a as usize], 3));
                    floor.set_id(xi, zi + 1, a, None);
                }
            }
        }
    }

    Ok(floor)
}

fn clear_floor(floor: &mut Grid, x: i32, z: i32, layer: i32) {
    // The game writes straight into the row, so a layer past 4 lands in the
    // next cell's slots. Such stacks do not occur in a valid park and are
    // ignored (matches `_clear_floor` in the Python).
    if layer < 0
        || x < 0
        || z < 0
        || (layer as usize) >= NUM_LAYERS
        || (x as u32) >= floor.width()
        || (z as u32) >= floor.depth()
    {
        return;
    }
    floor.set_id(x as u32, z as u32, layer as u32, None);
}

/// Every piece of the park and its floor, placed as `build_pieces` does.
pub fn layout(
    park: &Park,
    tables: &PieceTables,
    shapes: &HashMap<u8, PieceShape>,
    in_game: bool,
) -> Result<Vec<Placement>, CoreError> {
    let (width, depth) = park.size()?;
    let pieces = piece_grid(park, tables)?;
    let floor = floor_grid(park, tables, shapes, in_game)?;
    let mut out = Vec::new();

    for (is_floor, grid) in [(false, &pieces), (true, &floor)] {
        for z in 0..depth {
            for x in 0..width {
                for k in 0..NUM_LAYERS as u32 {
                    let slot = grid.get(x, z, k);
                    let Some(piece_id) = slot.piece_id else { continue };
                    let shape = shapes
                        .get(&piece_id)
                        .copied()
                        .ok_or(CoreError::MissingShape(piece_id as u16))?;
                    let position = position_of(x, z, k, slot.rotation, shape, (width, depth));
                    out.push(Placement {
                        piece_id: piece_id as u16,
                        x,
                        z,
                        layer: k,
                        rotation: slot.rotation,
                        is_floor,
                        position,
                    });
                }
            }
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use parked_data::{PieceRecord, PieceTables};
    use parked_prk::{park_size, Park, ParkCell, CELL_SIZE as PRK_CELL, NUM_LAYERS};

    /// Fill at every layer + 2x1/2x2 helpers, and one real piece. Theme 0 ids:
    /// - 0x15: fill layer 0, 0x24: fill 1..5 (same index twice, ok for layer 0)
    /// - 0x17: 2x1 layer 0, 0x2b: 2x1 1..5
    /// - 0x76: 2x2 layer 0, 0x2a: 2x2 1..5
    /// - 0xa0: a plain 1x1 non-solid piece (no floor-affecting flags)
    fn fill_records() -> Vec<PieceRecord> {
        let mut v = Vec::new();
        for id in [0x15u8, 0x24, 0x17, 0x2b, 0x76, 0x2a, 0xa0] {
            v.push(PieceRecord {
                index: v.len(),
                ids: [id, id, id, id],
                name: format!("p_{:02x}", id),
                kind: 0,
            });
        }
        v
    }

    fn unit_shape() -> PieceShape {
        PieceShape {
            xmin: 0,
            xmax: PRK_CELL,
            zmin: 0,
            zmax: PRK_CELL,
            width: 1,
            depth: 1,
            layers: 1,
        }
    }

    fn shape_map(ids: &[u8]) -> HashMap<u8, PieceShape> {
        ids.iter().map(|&id| (id, unit_shape())).collect()
    }

    #[test]
    fn empty_park_has_empty_piece_grid() {
        let tables = PieceTables::new(fill_records(), vec![0x15, 0x24, 0x17, 0x2b, 0x76, 0x2a, 0xa0]);
        let park = Park::new_empty(0, 0).unwrap();
        let grid = piece_grid(&park, &tables).unwrap();
        let (w, d) = park_size(0).unwrap();
        assert_eq!(grid.width(), w);
        assert_eq!(grid.depth(), d);
        for z in 0..d {
            for x in 0..w {
                for k in 0..NUM_LAYERS as u32 {
                    assert!(grid.get(x, z, k).is_empty());
                }
            }
        }
    }

    #[test]
    fn floor_merges_into_2x2_and_2x1_at_ground() {
        // Empty 16x16 park → the whole ground layer is fill → merges entirely
        // into 2x2 tiles (fill_2x2). Non-ground layers are cleared because
        // `cell.layers == 1` in an empty park.
        let tables = PieceTables::new(fill_records(), vec![0x15, 0x24, 0x17, 0x2b, 0x76, 0x2a, 0xa0]);
        let park = Park::new_empty(0, 0).unwrap();
        let shapes = shape_map(&[0x15, 0x24, 0x17, 0x2b, 0x76, 0x2a, 0xa0]);
        let floor = floor_grid(&park, &tables, &shapes, true).unwrap();
        let (w, d) = park_size(0).unwrap();

        // Every even/even cell at layer 0 holds the 2x2 fill; its neighbours
        // in the 2x2 are empty.
        for z in (0..d).step_by(2) {
            for x in (0..w).step_by(2) {
                assert_eq!(floor.get(x, z, 0).piece_id, Some(0x76));
                assert!(floor.get(x + 1, z, 0).is_empty());
                assert!(floor.get(x, z + 1, 0).is_empty());
                assert!(floor.get(x + 1, z + 1, 0).is_empty());
            }
        }
        // Higher layers remain empty in an empty park.
        for z in 0..d {
            for x in 0..w {
                for k in 1..NUM_LAYERS as u32 {
                    assert!(floor.get(x, z, k).is_empty());
                }
            }
        }
    }

    #[test]
    fn layout_placements_cover_floor() {
        let tables = PieceTables::new(fill_records(), vec![0x15, 0x24, 0x17, 0x2b, 0x76, 0x2a, 0xa0]);
        let park = Park::new_empty(0, 0).unwrap();
        let shapes = shape_map(&[0x15, 0x24, 0x17, 0x2b, 0x76, 0x2a, 0xa0]);
        let placements = layout(&park, &tables, &shapes, true).unwrap();
        // 16x16 at layer 0 merged into 8x8 2x2 fills = 64 floor placements,
        // and no real pieces in an empty park.
        assert_eq!(placements.len(), 64);
        assert!(placements.iter().all(|p| p.is_floor));
        assert!(placements.iter().all(|p| p.piece_id == 0x76));
    }

    #[test]
    fn piece_grid_translates_cell_refs() {
        // Pieces listed: 0x15, 0x24, 0x17, 0x2b, 0x76, 0x2a, 0xa0
        // So position 6 in the listed pieces → theme 0 id 0xa0.
        let tables = PieceTables::new(fill_records(), vec![0x15, 0x24, 0x17, 0x2b, 0x76, 0x2a, 0xa0]);
        let mut park = Park::new_empty(0, 0).unwrap();
        // Place piece position 6 at (x=3, z=5), layer 0, rotation 1.
        let cell = ParkCell { refs: [6, EMPTY_REF, EMPTY_REF, EMPTY_REF, EMPTY_REF], rotations: [1, 0, 0, 0, 0], layers: 1 };
        let (w, _) = park_size(0).unwrap();
        park.cells[(5 * w + 3) as usize] = cell;

        let grid = piece_grid(&park, &tables).unwrap();
        let slot = grid.get(3, 5, 0);
        assert_eq!(slot.piece_id, Some(0xa0));
        assert_eq!(slot.rotation, 1);
    }
}
