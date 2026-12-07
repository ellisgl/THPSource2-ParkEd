//! A real Blender export (`tests/data/sample_pieces.glb`, from Blender 5.3
//! with its default glTF settings): a block one cell wide and one layer tall,
//! with a packed checker texture, and a kicker whose slope is tagged `[vert]`,
//! placed 6 m to the side.

use std::path::Path;

use parked_data::piece_build::{build_model, name_checksum, surface};
use parked_data::psx_file::Model;
use parked_import::import_path;

fn sample() -> parked_import::Import {
    import_path(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/sample_pieces.glb")).unwrap()
}

/// Every face of a convex model faces away from the average of its
/// vertices (inside it; a kicker's slope runs through its bounds' middle).
fn all_faces_outward(m: &Model) -> bool {
    let count = m.vertices.len() as f64;
    let mut middle = [0.0; 3];
    for v in &m.vertices {
        for (k, c) in middle.iter_mut().enumerate() {
            *c += v[k] as f64 / count;
        }
    }
    m.faces.iter().all(|f| {
        let n = if f.flags & parked_data::psx_file::face_flags::TRIANGLE != 0 { 3 } else { 4 };
        let mut centre = [0.0; 3];
        for &i in &f.vertices[..n] {
            for (k, c) in centre.iter_mut().enumerate() {
                *c += m.vertices[i as usize][k] as f64 / n as f64;
            }
        }
        let normal = m.normals[f.normal_index as usize];
        (0..3).map(|k| (centre[k] - middle[k]) * normal[k] as f64).sum::<f64>() > 0.0
    })
}

#[test]
fn blenders_objects_are_the_pieces() {
    let import = sample();
    let names: Vec<&str> = import.pieces.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Block", "Kicker"]);
    assert!(import.warnings.is_empty(), "{:?}", import.warnings);
}

#[test]
fn the_block_fills_one_cell_and_one_layer() {
    let import = sample();
    let model = build_model(&import.pieces[0], &mut Vec::new()).unwrap();
    // x and z: a 340-unit cell about the origin; y: from the floor (0) up
    // one 170-unit layer (y is down).
    assert_eq!(model.bounds, [170, -170, 0, -170, 170, -170]);
    assert_eq!(model.vertices.len(), 8);
    assert!(all_faces_outward(&model), "faces point into the block");
    // The top's normal points up.
    assert!(model.normals.iter().any(|n| n[..3] == [0, -4096, 0]));
}

#[test]
fn the_kicker_stays_at_its_own_origin_and_its_slope_is_vert() {
    let import = sample();
    let kicker = &import.pieces[1];
    let model = build_model(kicker, &mut Vec::new()).unwrap();
    // It stands 6 m to the side in Blender; as a piece it is centred.
    assert_eq!(model.bounds, [170, -170, 0, -170, 170, -170]);
    assert!(all_faces_outward(&model), "faces point into the kicker");
    assert!(kicker.faces.iter().all(|f| f.surface == surface::VERT));
}

#[test]
fn the_packed_texture_comes_along() {
    let import = sample();
    let checker = import
        .textures
        .iter()
        .find(|t| t.name == "sample_pieces/parked_checker")
        .expect("the block's texture");
    assert_eq!((checker.width, checker.height), (32, 32));
    let block_tex = import.pieces[0].faces[0].texture.as_ref().unwrap().0;
    assert_eq!(block_tex, name_checksum("sample_pieces/parked_checker"));
    // The untextured kicker uses the white texture, tinted blue.
    let kick = &import.pieces[1].faces[0];
    assert_eq!(kick.texture.as_ref().unwrap().0, name_checksum("sample_pieces/white"));
    let [r, g, b] = kick.colors.as_ref().unwrap()[0];
    assert!(b > g && g > r, "blue: {r} {g} {b}");
}
