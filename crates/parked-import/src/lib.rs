//! Turns a glTF model (Blender's `.glb` export) into new park pieces, ready
//! for [`parked_data::piece_build`].
//!
//! - **Pieces.** Each object at the top of the scene is a piece, named after
//!   it. Its children belong to it. The object's origin is the piece's
//!   origin, which sits at the bottom centre of its footprint, as the game's
//!   own pieces do. The object's rotation and scale apply; where it stands
//!   does not, so pieces can be laid out side by side in Blender.
//! - **Units and axes.** One metre is [`UNITS_PER_METRE`] game units: a grid
//!   cell (340 units) is 3.4 m and a layer (170) 1.7 m. glTF's y points up
//!   and the game's down, so a point `(x, y, z)` is `(x, -y, z) * 100`.
//!   Flipping y also turns glTF's front faces (counter-clockwise) into the
//!   game's (normals out), so the corners keep their order.
//! - **Materials.** A base colour texture becomes a game texture (at most
//!   256 pixels a side). A material without one gets a small white texture,
//!   tinted, since every face of the game's own pieces is textured. The base
//!   colour and vertex colours shade the face (the game takes one colour a
//!   face: their average).
//! - **Surfaces.** As the game's own pieces: a face steeper than 60 degrees
//!   is a wall (the skater meets it side on and can wall ride it), a face
//!   that points down is not ground, and every other face is ground, ridden
//!   at any angle. Tags in a material's name change that for its faces:
//!   `[wall]` and `[floor]` (a wall or ground whatever their angle),
//!   `[vert]` (ground the skater takes off from straight up, as the top of a
//!   quarter pipe), `[nowallride]` (walls without the wall ride),
//!   `[wallride]`, `[noskate]`, `[nocollide]` and `[invisible]` (not drawn).
//!
//! Faces are triangles: Blender's quads and polygons arrive split.

pub mod project;

use std::collections::HashMap;
use std::path::Path;

use parked_data::piece_build::{surface, NewTexture, Piece, PieceFace, MAX_TEXTURE_SIZE};

/// Game units in a metre.
pub const UNITS_PER_METRE: f64 = 100.0;
/// The name, within the file's textures, of the white texture untextured
/// materials use.
const WHITE: &str = "white";
const WHITE_SIZE: u32 = 8;

/// What a file gave.
#[derive(Debug, Clone, Default)]
pub struct Import {
    pub pieces: Vec<Piece>,
    /// The textures the pieces' faces name, each once.
    pub textures: Vec<NewTexture>,
    /// What was left out or changed, for the person importing.
    pub warnings: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("could not read the glTF file: {0}")]
    Gltf(#[from] gltf::Error),
    #[error("could not read {0}: {1}")]
    Io(String, std::io::Error),
    #[error("the file has no scene")]
    NoScene,
    #[error("the file has no pieces: no object in its scene has faces")]
    NoPieces,
    #[error(
        "texture {0:?} is {1}x{2}; game textures are at most {MAX_TEXTURE_SIZE} pixels a side. Scale it down in Blender"
    )]
    TextureTooBig(String, u32, u32),
    #[error("texture {0:?} has a pixel format the game can't use ({1})")]
    TextureFormat(String, String),
}

/// Read a `.glb`, or a `.gltf` with its files beside it. Textures are named
/// after the file, so two files' textures don't clash.
pub fn import_path(path: &Path) -> Result<Import, ImportError> {
    if !path.is_file() {
        let e = std::io::Error::new(std::io::ErrorKind::NotFound, "no such file");
        return Err(ImportError::Io(path.display().to_string(), e));
    }
    let (doc, buffers, images) = gltf::import(path)?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    import_document(&doc, &buffers, &images, &stem)
}

/// Read a `.glb` (or a `.gltf` whose data is all inside it) from its bytes.
/// `name` prefixes its texture names.
pub fn import_bytes(data: &[u8], name: &str) -> Result<Import, ImportError> {
    let (doc, buffers, images) = gltf::import_slice(data)?;
    import_document(&doc, &buffers, &images, name)
}

fn import_document(
    doc: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    images: &[gltf::image::Data],
    name: &str,
) -> Result<Import, ImportError> {
    let scene = doc.default_scene().or_else(|| doc.scenes().next()).ok_or(ImportError::NoScene)?;
    let mut out = Import::default();
    let mut textures = Textures { file: name.to_string(), images, by_image: HashMap::new(), white: None };
    for (k, root) in scene.nodes().enumerate() {
        let piece_name = root.name().map(str::to_string).unwrap_or_else(|| format!("{name} {}", k + 1));
        // The object's rotation and scale, not its place.
        let mut base = root.transform().matrix();
        base[3] = [0.0, 0.0, 0.0, 1.0];
        let mut faces = Vec::new();
        collect(&root, base, buffers, &mut textures, &mut faces, &mut out.warnings, &piece_name)?;
        if faces.is_empty() {
            out.warnings.push(format!("{piece_name}: no faces, left out"));
            continue;
        }
        out.pieces.push(Piece { name: piece_name, faces });
    }
    if out.pieces.is_empty() {
        return Err(ImportError::NoPieces);
    }
    let mut made: Vec<(usize, NewTexture)> = textures.by_image.into_values().collect();
    made.sort_by_key(|(i, _)| *i);
    out.textures = made.into_iter().map(|(_, t)| t).collect();
    out.textures.extend(textures.white);
    Ok(out)
}

/// The game textures made so far, by glTF image.
struct Textures<'a> {
    file: String,
    images: &'a [gltf::image::Data],
    by_image: HashMap<usize, (usize, NewTexture)>,
    white: Option<NewTexture>,
}

impl Textures<'_> {
    /// The texture for a glTF image: `(name checksum, width, height)`.
    fn image(&mut self, index: usize, label: Option<&str>) -> Result<(u32, u32, u32), ImportError> {
        if let Some((_, t)) = self.by_image.get(&index) {
            return Ok((parked_data::piece_build::name_checksum(&t.name), t.width, t.height));
        }
        let data = &self.images[index];
        let name = format!("{}/{}", self.file, label.map(str::to_string).unwrap_or_else(|| format!("image{index}")));
        if data.width > MAX_TEXTURE_SIZE || data.height > MAX_TEXTURE_SIZE {
            return Err(ImportError::TextureTooBig(name, data.width, data.height));
        }
        let pixels = rgba(data).ok_or_else(|| ImportError::TextureFormat(name.clone(), format!("{:?}", data.format)))?;
        let t = NewTexture { name, width: data.width, height: data.height, pixels, tiled: true };
        let found = (parked_data::piece_build::name_checksum(&t.name), t.width, t.height);
        self.by_image.insert(index, (index, t));
        Ok(found)
    }

    fn white(&mut self) -> (u32, u32, u32) {
        let t = self.white.get_or_insert_with(|| NewTexture {
            name: format!("{}/{WHITE}", self.file),
            width: WHITE_SIZE,
            height: WHITE_SIZE,
            pixels: vec![[255, 255, 255, 255]; (WHITE_SIZE * WHITE_SIZE) as usize],
            tiled: true,
        });
        (parked_data::piece_build::name_checksum(&t.name), t.width, t.height)
    }
}

/// An image's pixels as RGBA, 8 bits a channel.
fn rgba(data: &gltf::image::Data) -> Option<Vec<[u8; 4]>> {
    use gltf::image::Format;
    let p = &data.pixels;
    Some(match data.format {
        Format::R8G8B8A8 => p.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect(),
        Format::R8G8B8 => p.chunks_exact(3).map(|c| [c[0], c[1], c[2], 255]).collect(),
        Format::R8G8 => p.chunks_exact(2).map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        Format::R8 => p.iter().map(|&v| [v, v, v, 255]).collect(),
        _ => return None,
    })
}

type Mat4 = [[f32; 4]; 4];

/// Column-major product `a * b`.
fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [[0.0; 4]; 4];
    for (c, col) in out.iter_mut().enumerate() {
        for (r, v) in col.iter_mut().enumerate() {
            *v = (0..4).map(|k| a[k][r] * b[c][k]).sum();
        }
    }
    out
}

fn apply(m: &Mat4, p: [f32; 3]) -> [f64; 3] {
    let v = |r: usize| (m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r]) as f64;
    [v(0), v(1), v(2)]
}

/// Whether `m` mirrors (its 3x3 part has a negative determinant).
fn mirrors(m: &Mat4) -> bool {
    let d = m[0][0] * (m[1][1] * m[2][2] - m[2][1] * m[1][2]) - m[1][0] * (m[0][1] * m[2][2] - m[2][1] * m[0][2])
        + m[2][0] * (m[0][1] * m[1][2] - m[1][1] * m[0][2]);
    d < 0.0
}

/// A glTF point (metres, y up) in game units (y down).
fn to_game(p: [f64; 3]) -> [f64; 3] {
    [p[0] * UNITS_PER_METRE, -p[1] * UNITS_PER_METRE, p[2] * UNITS_PER_METRE]
}

/// Linear (glTF) to sRGB (the game's colours), 0..1.
fn srgb(v: f32) -> f64 {
    let v = v.clamp(0.0, 1.0) as f64;
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// What a material's name asks of its faces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Tags {
    /// Flags added to every face.
    flags: u16,
    invisible: bool,
    /// `Some(true)`: walls, `Some(false)`: ground, `None`: by their angle.
    wall: Option<bool>,
    no_wallride: bool,
}

/// The tags in a material's name.
fn material_tags(name: &str) -> Tags {
    let name = name.to_lowercase();
    let tag = |t: &str| name.contains(&format!("[{t}]"));
    let mut tags = Tags { invisible: tag("invisible"), no_wallride: tag("nowallride"), ..Default::default() };
    if tag("vert") {
        tags.flags |= surface::VERT;
        tags.wall = Some(false);
    }
    if tag("floor") {
        tags.wall = Some(false);
    }
    if tag("wall") {
        tags.wall = Some(true);
    }
    if tag("wallride") {
        tags.flags |= surface::WALLRIDE;
    }
    if tag("noskate") {
        tags.flags |= surface::NOT_SKATEABLE;
    }
    if tag("nocollide") {
        tags.flags |= surface::NON_COLLIDABLE;
    }
    tags
}

/// A face is a wall when its normal is within 30 degrees of level (steeper
/// than 60 degrees), as the retail pieces' upright faces.
const WALL_NORMAL_Y: f64 = 0.5;

/// The surface flags of a face (game points: y down, front faces' corners
/// in the game's order) with the material's tags.
fn face_surface(points: &[[f64; 3]], tags: Tags) -> u16 {
    let a = [points[1][0] - points[0][0], points[1][1] - points[0][1], points[1][2] - points[0][2]];
    let b = [points[2][0] - points[0][0], points[2][1] - points[0][1], points[2][2] - points[0][2]];
    let n = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    // y is down, and the corners of a front face turn so that this normal
    // points into the piece: its y is negative on a face that points down.
    let up = if length > 0.0 { n[1] / length } else { 0.0 }; // 1: the face points straight up
    let mut flags = tags.flags;
    match tags.wall {
        Some(true) => flags |= surface::NOT_SKATEABLE | if tags.no_wallride { 0 } else { surface::WALLRIDE },
        Some(false) => {}
        None if up.abs() < WALL_NORMAL_Y => flags |= surface::NOT_SKATEABLE | if tags.no_wallride { 0 } else { surface::WALLRIDE },
        None if up < 0.0 => flags |= surface::NOT_SKATEABLE,
        None => {}
    }
    flags
}

#[allow(clippy::too_many_arguments)]
fn collect(
    node: &gltf::Node,
    transform: Mat4,
    buffers: &[gltf::buffer::Data],
    textures: &mut Textures,
    faces: &mut Vec<PieceFace>,
    warnings: &mut Vec<String>,
    piece: &str,
) -> Result<(), ImportError> {
    if let Some(mesh) = node.mesh() {
        let flip = mirrors(&transform);
        for primitive in mesh.primitives() {
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                warnings.push(format!("{piece}: lines or points left out (only faces are used)"));
                continue;
            }
            let reader = primitive.reader(|b| buffers.get(b.index()).map(|d| &d.0[..]));
            let Some(positions) = reader.read_positions() else { continue };
            let positions: Vec<[f64; 3]> = positions.map(|p| to_game(apply(&transform, p))).collect();
            let indices: Vec<u32> = match reader.read_indices() {
                Some(i) => i.into_u32().collect(),
                None => (0..positions.len() as u32).collect(),
            };
            let colours: Option<Vec<[f32; 4]>> = reader.read_colors(0).map(|c| c.into_rgba_f32().collect());

            let material = primitive.material();
            let tags = material_tags(material.name().unwrap_or(""));
            let pbr = material.pbr_metallic_roughness();
            let factor = pbr.base_color_factor();
            let (texture, uvs) = match pbr.base_color_texture() {
                Some(info) => {
                    if info.tex_coord() != 0 {
                        warnings.push(format!("{piece}: a texture uses UV map {}; only the first is read", info.tex_coord()));
                    }
                    let image = info.texture().source();
                    let found = textures.image(image.index(), image.name())?;
                    let uvs: Option<Vec<[f32; 2]>> = reader.read_tex_coords(0).map(|t| t.into_f32().collect());
                    if uvs.is_none() {
                        warnings.push(format!("{piece}: a textured material has no UV map; its faces use the corner texel"));
                    }
                    (found, uvs)
                }
                None => (textures.white(), None),
            };

            for tri in indices.chunks_exact(3) {
                let mut corners = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
                if flip {
                    corners.swap(1, 2);
                }
                if corners.iter().any(|&c| c >= positions.len()) {
                    continue;
                }
                let points: Vec<[f64; 3]> = corners.iter().map(|&c| positions[c]).collect();
                if is_degenerate(&points) {
                    continue;
                }
                let surface = face_surface(&points, tags);
                let (checksum, w, h) = texture;
                let texels = face_texels(&corners, uvs.as_deref(), w, h, warnings, piece);
                // The game shades a textured face by colour/128: white is 128.
                let shade: Vec<[u8; 3]> = corners
                    .iter()
                    .map(|&c| {
                        let vc = colours.as_ref().and_then(|cs| cs.get(c)).copied().unwrap_or([1.0; 4]);
                        let channel = |k: usize| (128.0 * srgb(vc[k] * factor[k])).round() as u8;
                        [channel(0), channel(1), channel(2)]
                    })
                    .collect();
                faces.push(PieceFace {
                    points,
                    texture: Some((checksum, texels)),
                    colors: Some(shade),
                    surface,
                    invisible: tags.invisible,
                });
            }
        }
    }
    for child in node.children() {
        let m = mul(&transform, &child.transform().matrix());
        collect(&child, m, buffers, textures, faces, warnings, piece)?;
    }
    Ok(())
}

fn is_degenerate(p: &[[f64; 3]]) -> bool {
    let a = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
    let b = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
    let c = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    // Under a square game unit: it would round to a line.
    (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt() < 1.0
}

/// A face's texel coordinates: UVs times the texture's size, moved by whole
/// repeats so they start in the first, with corners on a repeat's far edge
/// pulled in to its last texel. Texel coordinates are bytes, so a face spans
/// at most 256 texels.
fn face_texels(
    corners: &[usize],
    uvs: Option<&[[f32; 2]]>,
    w: u32,
    h: u32,
    warnings: &mut Vec<String>,
    piece: &str,
) -> Vec<[f64; 2]> {
    let Some(uvs) = uvs else { return vec![[0.0, 0.0]; corners.len()] };
    let size = [w as f64, h as f64];
    let raw: Vec<[f64; 2]> = corners
        .iter()
        .map(|&c| {
            let uv = uvs.get(c).copied().unwrap_or([0.0, 0.0]);
            [uv[0] as f64 * size[0], uv[1] as f64 * size[1]]
        })
        .collect();
    let mut out = raw.clone();
    for k in 0..2 {
        let lo = raw.iter().map(|t| t[k]).fold(f64::INFINITY, f64::min);
        let shift = (lo / size[k]).floor() * size[k];
        for (o, r) in out.iter_mut().zip(&raw) {
            let mut t = r[k] - shift;
            // On a repeat's far edge (and not the face's near one): its last texel.
            let edge = (t / size[k]).round() * size[k];
            if t > lo - shift + 0.5 && (t - edge).abs() < 1e-3 && edge > 0.0 {
                t -= 1.0;
            }
            o[k] = t;
        }
        if out.iter().any(|t| t[k] > 255.5) {
            warnings.push(format!("{piece}: a face's texture repeats past 256 texels; it was squeezed"));
            for o in out.iter_mut() {
                o[k] = o[k].min(255.0);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
