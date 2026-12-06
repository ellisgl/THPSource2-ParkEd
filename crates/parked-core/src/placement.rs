//! Where a piece sits in game units, and the inverse.

use crate::shape::PieceShape;
use parked_prk::{CELL_SIZE, LAYER_HEIGHT};

/// A placed piece in a park's scene.
///
/// `position` is in game units; the game's y points down, matching the Python.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub piece_id: u16,
    pub x: u32,
    pub z: u32,
    pub layer: u32,
    pub rotation: u8,
    pub is_floor: bool,
    pub position: (i32, i32, i32),
}

/// Where `build_pieces` puts a piece: `(x, y, z)` in game units (y down).
pub fn position_of(
    x: u32,
    z: u32,
    layer: u32,
    rotation: u8,
    shape: PieceShape,
    size: (u32, u32),
) -> (i32, i32, i32) {
    let (width, depth) = (size.0 as i32, size.1 as i32);
    let (a, b) = shape.offsets(rotation);
    let gx = (x as i32 - width / 2) * CELL_SIZE + a;
    let gy = -LAYER_HEIGHT * layer as i32;
    let gz = (depth / 2 - z as i32) * CELL_SIZE - b;
    (gx, gy, gz)
}

/// The cell `(x, z)` and layer a point in game units falls in.
pub fn cell_at(position: (i32, i32, i32), size: (u32, u32)) -> (i32, i32, i32) {
    let (width, depth) = (size.0 as i32, size.1 as i32);
    let (px, py, pz) = position;
    let x = px.div_euclid(CELL_SIZE) + width / 2;
    let z = depth / 2 - 1 - pz.div_euclid(CELL_SIZE);
    let layer = (-(py as f32) / LAYER_HEIGHT as f32).round() as i32;
    (x, z, layer)
}

/// Inverse of [`position_of`]: a piece's position in game units →
/// `(x, z, layer, offset)` where `offset` is how far the position is from
/// that cell's exact spot (game units — the max of the three axis errors).
pub fn cell_from_position(
    position: (i32, i32, i32),
    rotation: u8,
    shape: PieceShape,
    size: (u32, u32),
) -> (i32, i32, i32, f32) {
    let (width, depth) = (size.0 as f32, size.1 as f32);
    let (a, b) = shape.offsets(rotation);
    let (px, py, pz) = position;
    let fx = (px - a) as f32 / CELL_SIZE as f32 + width / 2.0;
    let fz = depth / 2.0 - (pz + b) as f32 / CELL_SIZE as f32;
    let fk = -(py as f32) / LAYER_HEIGHT as f32;
    let x = fx.round() as i32;
    let z = fz.round() as i32;
    let k = fk.round() as i32;
    let off = ((fx - x as f32).abs() * CELL_SIZE as f32)
        .max((fz - z as f32).abs() * CELL_SIZE as f32)
        .max((fk - k as f32).abs() * LAYER_HEIGHT as f32);
    (x, z, k, off)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_shape() -> PieceShape {
        PieceShape {
            xmin: 0,
            xmax: CELL_SIZE,
            zmin: 0,
            zmax: CELL_SIZE,
            width: 1,
            depth: 1,
            layers: 1,
        }
    }

    #[test]
    fn position_of_is_inverted_by_cell_from_position() {
        let shape = unit_shape();
        let size = (16, 16);
        for x in 0..5u32 {
            for z in 0..5u32 {
                for rot in 0..4u8 {
                    let pos = position_of(x, z, 2, rot, shape, size);
                    let (rx, rz, rk, off) = cell_from_position(pos, rot, shape, size);
                    assert_eq!((rx as u32, rz as u32, rk as u32), (x, z, 2));
                    assert!(off <= 0.001, "off too high: {off}");
                }
            }
        }
    }
}
