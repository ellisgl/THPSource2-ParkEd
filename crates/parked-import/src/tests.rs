use super::*;
use base64::Engine;

/// A glTF file built in memory: accessors in one buffer, as Blender writes.
#[derive(Default)]
struct Builder {
    bin: Vec<u8>,
    views: Vec<String>,
    accessors: Vec<String>,
    meshes: Vec<String>,
    nodes: Vec<String>,
    roots: Vec<usize>,
    materials: Vec<String>,
    images: Vec<String>,
}

impl Builder {
    fn floats(&mut self, values: &[f32], kind: &str, count: usize, min_max: bool) -> usize {
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        let offset = self.bin.len();
        for v in values {
            self.bin.extend_from_slice(&v.to_le_bytes());
        }
        self.views.push(format!(
            r#"{{"buffer":0,"byteOffset":{offset},"byteLength":{}}}"#,
            values.len() * 4
        ));
        let width = values.len() / count;
        let bounds = if min_max {
            let col = |k: usize, f: fn(f32, f32) -> f32| {
                values.chunks(width).map(|c| c[k]).reduce(f).unwrap_or(0.0)
            };
            let min: Vec<String> = (0..width).map(|k| format!("{}", col(k, f32::min))).collect();
            let max: Vec<String> = (0..width).map(|k| format!("{}", col(k, f32::max))).collect();
            format!(r#","min":[{}],"max":[{}]"#, min.join(","), max.join(","))
        } else {
            String::new()
        };
        self.accessors.push(format!(
            r#"{{"bufferView":{},"componentType":5126,"count":{count},"type":"{kind}"{bounds}}}"#,
            self.views.len() - 1
        ));
        self.accessors.len() - 1
    }

    fn indices(&mut self, values: &[u16]) -> usize {
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        let offset = self.bin.len();
        for v in values {
            self.bin.extend_from_slice(&v.to_le_bytes());
        }
        self.views.push(format!(r#"{{"buffer":0,"byteOffset":{offset},"byteLength":{}}}"#, values.len() * 2));
        self.accessors.push(format!(
            r#"{{"bufferView":{},"componentType":5123,"count":{},"type":"SCALAR"}}"#,
            self.views.len() - 1,
            values.len()
        ));
        self.accessors.len() - 1
    }

    /// A mesh of one primitive. Returns the mesh index.
    fn mesh(&mut self, points: &[[f32; 3]], indices: &[u16], uvs: Option<&[[f32; 2]]>, colours: Option<&[[f32; 4]]>, material: usize) -> usize {
        let flat: Vec<f32> = points.iter().flatten().copied().collect();
        let pos = self.floats(&flat, "VEC3", points.len(), true);
        let mut attributes = format!(r#""POSITION":{pos}"#);
        if let Some(uvs) = uvs {
            let flat: Vec<f32> = uvs.iter().flatten().copied().collect();
            let a = self.floats(&flat, "VEC2", uvs.len(), false);
            attributes += &format!(r#","TEXCOORD_0":{a}"#);
        }
        if let Some(c) = colours {
            let flat: Vec<f32> = c.iter().flatten().copied().collect();
            let a = self.floats(&flat, "VEC4", c.len(), false);
            attributes += &format!(r#","COLOR_0":{a}"#);
        }
        let idx = self.indices(indices);
        self.meshes.push(format!(
            r#"{{"primitives":[{{"attributes":{{{attributes}}},"indices":{idx},"material":{material}}}]}}"#
        ));
        self.meshes.len() - 1
    }

    fn material(&mut self, name: &str, factor: [f32; 4], image: Option<usize>) -> usize {
        let texture = image.map(|i| format!(r#","baseColorTexture":{{"index":{i}}}"#)).unwrap_or_default();
        self.materials.push(format!(
            r#"{{"name":"{name}","pbrMetallicRoughness":{{"baseColorFactor":[{},{},{},{}]{texture}}}}}"#,
            factor[0], factor[1], factor[2], factor[3]
        ));
        self.materials.len() - 1
    }

    /// An embedded PNG; its texture has the same index.
    fn image(&mut self, name: &str, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> usize {
        let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(f(x, y)));
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        // In the binary buffer, as Blender's .glb has them.
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        let offset = self.bin.len();
        self.bin.extend_from_slice(&png);
        self.views.push(format!(r#"{{"buffer":0,"byteOffset":{offset},"byteLength":{}}}"#, png.len()));
        let view = self.views.len() - 1;
        self.images.push(format!(r#"{{"name":"{name}","bufferView":{view},"mimeType":"image/png"}}"#));
        self.images.len() - 1
    }

    /// A node; `extra` is more of its JSON (translation, scale, children).
    fn node(&mut self, name: &str, mesh: Option<usize>, extra: &str) -> usize {
        let mesh = mesh.map(|m| format!(r#","mesh":{m}"#)).unwrap_or_default();
        self.nodes.push(format!(r#"{{"name":"{name}"{mesh}{extra}}}"#));
        self.nodes.len() - 1
    }

    fn build(&self) -> Vec<u8> {
        let uri = base64::engine::general_purpose::STANDARD.encode(&self.bin);
        let textures: Vec<String> = (0..self.images.len()).map(|i| format!(r#"{{"source":{i}}}"#)).collect();
        let roots: Vec<String> = self.roots.iter().map(|r| r.to_string()).collect();
        let list = |v: &[String]| v.join(",");
        format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[{}]}}],"nodes":[{}],"meshes":[{}],"materials":[{}],"textures":[{}],"images":[{}],"accessors":[{}],"bufferViews":[{}],"buffers":[{{"byteLength":{},"uri":"data:application/octet-stream;base64,{uri}"}}]}}"#,
            roots.join(","),
            list(&self.nodes),
            list(&self.meshes),
            list(&self.materials),
            list(&textures),
            list(&self.images),
            list(&self.accessors),
            list(&self.views),
            self.bin.len(),
        )
        .into_bytes()
    }
}

/// A 1 m square at y = 0.5, facing up, wound counter-clockwise from above.
const SQUARE: [[f32; 3]; 4] = [[-0.5, 0.5, 0.5], [0.5, 0.5, 0.5], [0.5, 0.5, -0.5], [-0.5, 0.5, -0.5]];
const SQUARE_UVS: [[f32; 2]; 4] = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];

fn ramp_file() -> Vec<u8> {
    let mut b = Builder::default();
    let img = b.image("deck", 4, 4, |x, _| if x < 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] });
    let deck = b.material("Deck [vert]", [1.0; 4], Some(img));
    let plain = b.material("Plain", [0.5, 0.5, 0.5, 1.0], None);
    let square = b.mesh(&SQUARE, &[0, 1, 2, 0, 2, 3], Some(&SQUARE_UVS), Some(&[[1.0; 4]; 4]), deck);
    let tri = b.mesh(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]], &[0, 1, 2], None, None, plain);
    // Where the ramp stands is ignored; its scale is not.
    let ramp = b.node("Ramp", Some(square), r#","translation":[5,0,0],"scale":[2,2,2]"#);
    let child = b.node("BoxMesh", Some(tri), r#","translation":[0,1,0]"#);
    let boxed = b.node("Box", None, &format!(r#","children":[{child}],"translation":[-3,0,0]"#));
    b.roots = vec![ramp, boxed];
    b.build()
}

#[test]
fn each_top_object_is_a_piece() {
    let import = import_bytes(&ramp_file(), "test").unwrap();
    let names: Vec<&str> = import.pieces.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Ramp", "Box"]);
    assert!(import.warnings.is_empty(), "{:?}", import.warnings);
}

#[test]
fn points_are_game_units_with_y_down_from_the_objects_origin() {
    let import = import_bytes(&ramp_file(), "test").unwrap();
    let ramp = &import.pieces[0];
    assert_eq!(ramp.faces.len(), 2);
    // (-0.5, 0.5, 0.5) m, scaled by 2: (-1, 1, 1) m: (-100, -100, 100) units.
    assert_eq!(ramp.faces[0].points[0], [-100.0, -100.0, 100.0]);
    assert_eq!(ramp.faces[0].points[1], [100.0, -100.0, 100.0]);
    // The child's own place counts, the piece's object's does not.
    let tri = &import.pieces[1].faces[0];
    assert_eq!(tri.points, vec![[0.0, -100.0, 0.0], [100.0, -100.0, 0.0], [0.0, -100.0, -100.0]]);
}

#[test]
fn faces_facing_up_in_blender_face_up_in_the_game() {
    let import = import_bytes(&ramp_file(), "test").unwrap();
    let mut names = Vec::new();
    let model = parked_data::piece_build::build_model(&import.pieces[0], &mut names).unwrap();
    // y is down in the game: up is -4096.
    for n in &model.normals {
        assert_eq!(n[..3], [0, -4096, 0]);
    }
}

#[test]
fn mirrored_objects_keep_their_faces_outward() {
    let mut b = Builder::default();
    let m = b.material("Plain", [1.0; 4], None);
    let square = b.mesh(&SQUARE, &[0, 1, 2, 0, 2, 3], None, None, m);
    let node = b.node("Mirrored", Some(square), r#","scale":[-1,1,1]"#);
    b.roots = vec![node];
    let import = import_bytes(&b.build(), "test").unwrap();
    let model = parked_data::piece_build::build_model(&import.pieces[0], &mut Vec::new()).unwrap();
    assert_eq!(model.normals[0][..3], [0, -4096, 0]);
}

#[test]
fn materials_give_textures_shades_and_surfaces() {
    let import = import_bytes(&ramp_file(), "test").unwrap();
    // The deck's image, then the white one the plain material uses.
    let names: Vec<&str> = import.textures.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["test/deck", "test/white"]);
    let deck = &import.textures[0];
    assert_eq!((deck.width, deck.height), (4, 4));
    assert_eq!(deck.pixels[0], [255, 0, 0, 255]);
    assert_eq!(deck.pixels[3], [0, 0, 255, 255]);

    let face = &import.pieces[0].faces[0];
    let (checksum, texels) = face.texture.as_ref().unwrap();
    assert_eq!(*checksum, parked_data::piece_build::name_checksum("test/deck"));
    // UV (0, 1) and (1, 1) on a 4-pixel texture: the far edges are the last texel.
    assert_eq!(texels[0], [0.0, 3.0]);
    assert_eq!(texels[1], [3.0, 3.0]);
    assert_eq!(texels[2], [3.0, 0.0]);
    // White vertex colours on a textured face: 128, the texture as it is.
    assert_eq!(face.colors.as_ref().unwrap()[0], [128, 128, 128]);
    assert_eq!(face.surface, surface::VERT);
    assert!(!face.invisible);

    // The plain material: the white texture, shaded by its colour in sRGB.
    let tri = &import.pieces[1].faces[0];
    assert_eq!(tri.texture.as_ref().unwrap().0, parked_data::piece_build::name_checksum("test/white"));
    let grey = (128.0 * srgb(0.5)).round() as u8;
    assert_eq!(tri.colors.as_ref().unwrap()[0], [grey; 3]);
    assert_eq!(tri.surface, 0);
}

#[test]
fn tags_in_material_names() {
    let t = material_tags("Wall [WallRide]");
    assert_eq!((t.flags, t.wall, t.invisible), (surface::WALLRIDE, None, false));
    let t = material_tags("rail [noskate] [nocollide]");
    assert_eq!(t.flags, surface::NOT_SKATEABLE | surface::NON_COLLIDABLE);
    assert!(material_tags("blocker [invisible]").invisible);
    assert_eq!(material_tags("vertical"), Tags::default());
    let t = material_tags("QP top [vert]");
    assert_eq!((t.flags, t.wall), (surface::VERT, Some(false)));
    assert_eq!(material_tags("ledge [wall] [nowallride]").wall, Some(true));
    assert!(material_tags("ledge [wall] [nowallride]").no_wallride);
    assert_eq!(material_tags("steep bank [floor]").wall, Some(false));
}

/// Faces as the game's pieces have them: upright ones are walls, those that
/// point down are not ground, the rest (slopes too) are ground.
#[test]
fn surfaces_follow_the_faces_angle() {
    // Game points (y down), corners in a front face's order, as `collect`
    // makes them from a glTF triangle.
    let tri = |p: [[f64; 3]; 3]| p.to_vec();
    let to_game = |p: [f64; 3]| [p[0] * 100.0, -p[1] * 100.0, p[2] * 100.0];
    // glTF counter-clockwise triangles seen from outside: a floor facing up,
    // a wall facing +z, a ceiling facing down, a 45-degree slope facing up
    // and +z.
    let gl = |p: [[f64; 3]; 3]| tri(p.map(to_game));
    let floor = gl([[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]]);
    let wall = gl([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let ceiling = gl([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
    let slope = gl([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, -1.0]]);
    let none = Tags::default();
    assert_eq!(face_surface(&floor, none), 0);
    assert_eq!(face_surface(&wall, none), surface::WALL);
    assert_eq!(face_surface(&ceiling, none), surface::NOT_SKATEABLE);
    assert_eq!(face_surface(&slope, none), 0);
    // the tags win over the angle
    assert_eq!(face_surface(&wall, material_tags("[floor]")), 0);
    assert_eq!(face_surface(&wall, material_tags("[vert]")), surface::VERT);
    assert_eq!(face_surface(&floor, material_tags("[wall]")), surface::WALL);
    assert_eq!(face_surface(&wall, material_tags("[nowallride]")), surface::NOT_SKATEABLE);
    assert_eq!(face_surface(&floor, material_tags("[nocollide]")), surface::NON_COLLIDABLE);
}

#[test]
fn repeating_uvs_start_in_the_first_repeat() {
    let mut warnings = Vec::new();
    let uvs = [[2.0, -1.0], [3.0, -1.0], [3.0, 0.0]];
    let t = face_texels(&[0, 1, 2], Some(&uvs), 8, 8, &mut warnings, "p");
    assert_eq!(t, vec![[0.0, 0.0], [7.0, 0.0], [7.0, 7.0]]);
    // Two repeats across: the far edge of the second.
    let uvs = [[0.0, 0.0], [2.0, 0.0], [2.0, 1.0]];
    let t = face_texels(&[0, 1, 2], Some(&uvs), 8, 8, &mut warnings, "p");
    assert_eq!(t, vec![[0.0, 0.0], [15.0, 0.0], [15.0, 7.0]]);
    assert!(warnings.is_empty());
    // Too far: squeezed, and said.
    let uvs = [[0.0, 0.0], [40.0, 0.0], [40.0, 1.0]];
    let t = face_texels(&[0, 1, 2], Some(&uvs), 8, 8, &mut warnings, "p");
    assert_eq!(t[1][0], 255.0);
    assert_eq!(warnings.len(), 1);
}

#[test]
fn big_textures_say_how_to_fix_them() {
    let mut b = Builder::default();
    let img = b.image("huge", 512, 8, |_, _| [9, 9, 9, 255]);
    let m = b.material("Big", [1.0; 4], Some(img));
    let square = b.mesh(&SQUARE, &[0, 1, 2], Some(&SQUARE_UVS), None, m);
    let node = b.node("Big", Some(square), "");
    b.roots = vec![node];
    let err = import_bytes(&b.build(), "test").unwrap_err();
    assert!(matches!(err, ImportError::TextureTooBig(ref n, 512, 8) if n == "test/huge"), "{err}");
    assert!(err.to_string().contains("Scale it down in Blender"));
}

#[test]
fn a_file_without_faces_is_an_error() {
    let mut b = Builder::default();
    let node = b.node("Empty", None, "");
    b.roots = vec![node];
    // A buffer must exist for the JSON above; give it one byte.
    b.bin.push(0);
    assert!(matches!(import_bytes(&b.build(), "test"), Err(ImportError::NoPieces)));
}

#[test]
fn imported_pieces_build_into_a_library() {
    let import = import_bytes(&ramp_file(), "test").unwrap();
    let mut models = parked_data::PsxFile::default();
    let mut texlib = parked_data::PsxFile::default();
    parked_data::piece_build::add_textures(&mut texlib, &import.textures).unwrap();
    let ids = parked_data::piece_build::add_pieces(&mut models, &import.pieces).unwrap();
    assert_eq!(ids, vec![0, 1]);
    // Every texture a face names is in the texture library.
    for name in &models.texture_names {
        assert!(texlib.texture_names.contains(name));
    }
}
