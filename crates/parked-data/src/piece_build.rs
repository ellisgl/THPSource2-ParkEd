//! Builds new park pieces into a theme's libraries: models into
//! `SKED<n>.PSX` and their textures into `SKED<n>_L.PSX`.
//!
//! Faces come in game units (y down), relative to the piece's origin, in
//! perimeter order. Each piece becomes one model, placed by its own object
//! after the game's, so its id is the model's index. Textures are quantised to
//! 16 or 256 colours of 15 bits, as the game's are.
//!
//! Ported from `io_thps_scene/thps2_level.py` (`LevelBuilder._model`,
//! `LevelBuilder._face`, `TextureLibrary`), with what the game's own piece
//! libraries show: every model has flags 0x8, a normal per face, its bounds
//! and its radius; objects point at the library's `RGBs` chunk.
//!
//! Faces are flat shaded (one colour each). Smooth-shaded faces index the
//! library's `RGBs` table, which the pieces' libraries share and whose layout
//! is not understood well enough yet to add to.

use std::collections::{BTreeSet, HashMap};

use crate::psx_file::{face_flags, Face, Model, Object, PsxFile, Texture};

/// Most vertices in a model: faces name them with a byte.
pub const MAX_VERTICES: usize = 255;
/// Furthest a vertex may be from the piece's origin, in game units
/// (coordinates are 16-bit).
pub const MAX_EXTENT: f64 = 16000.0;
/// Most models (and objects) the game loads from a piece library.
pub const MAX_MODELS: usize = 250;
/// Longest side of a texture: texture coordinates are bytes.
pub const MAX_TEXTURE_SIZE: u32 = 256;

/// Model flags of every piece in the game's libraries.
const MODEL_FLAGS: u16 = 0x8;
/// The last word of every piece model's header.
const MODEL_UNKNOWN_2: u32 = 0xffff_7fff;
/// The face flags the add-on's level exporter writes, as the game's own.
const FLAGS_TEXTURED: u16 = 0x1023;
const FLAGS_PLAIN: u16 = 0x1000;
/// The last byte of a face's shade, by kind (the PlayStation's draw codes).
const CODE_TRI_TEXTURED: u8 = 0x24;
const CODE_QUAD_TEXTURED: u8 = 0x2c;
const CODE_TRI: u8 = 0x20;
const CODE_QUAD: u8 = 0x28;
/// "RGBs": the chunk the objects of a piece library point into.
const TAG_RGBS: u32 = 0x7342_4752;
/// Texture flag: the texture repeats.
const TEXTURE_TILED: u32 = 0x1;
/// The 15-bit colour the game does not draw, and the black it does.
const TRANSPARENT: u16 = 0x0000;
const OPAQUE_BLACK: u16 = 0x0421;
/// Space between new pieces' objects in the library's showroom, in game units.
const SHOWROOM_SPACING: i32 = 2048;

/// Surface flags of a face: what the skater does with it. The game copies
/// them from the piece's faces into the park's (the generator only swaps the
/// terrain class, bits 9-12, for the theme's) and its collision reads them
/// (THPSource2: `collision_reference.hpp` `decode_face_flags`, and the
/// take-off's vert test in `skater_ollie.cpp`).
///
/// The retail pieces give their upright faces `NOT_SKATEABLE | WALLRIDE`
/// (0x0110) and their ground, slopes and ramps none of these: a face
/// without `NOT_SKATEABLE` is ground the skater rides on, at any angle.
pub mod surface {
    /// No collision (the retail pieces' invisible helper faces).
    pub const NON_COLLIDABLE: u16 = 0x0001;
    pub const TRIGGER: u16 = 0x0002;
    /// A wall ride can start on it.
    pub const WALLRIDE: u16 = 0x0010;
    /// Vert: the skater takes off from it straight up and comes back down
    /// onto it (the steep top of the retail quarter pipes' curves).
    pub const VERT: u16 = 0x0020;
    /// Not ground: the skater meets it as a wall.
    pub const NOT_SKATEABLE: u16 = 0x0100;
    /// What the retail pieces give their upright faces.
    pub const WALL: u16 = NOT_SKATEABLE | WALLRIDE;
}

/// One face of a new piece.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PieceFace {
    /// Three or four corners, `(x, y, z)` in game units with y down, in
    /// perimeter order, wound so the face's normal (see `face_normal`)
    /// points the way it is seen: the game draws and collides with it so.
    pub points: Vec<[f64; 3]>,
    /// The texture's name checksum, with each corner's texel `(u, v)`.
    pub texture: Option<(u32, Vec<[f64; 2]>)>,
    /// Each corner's colour; 128 leaves the texture as it is. The face is
    /// drawn with their average.
    pub colors: Option<Vec<[u8; 3]>>,
    /// [`surface`] flags.
    pub surface: u16,
    /// Not drawn (still collides unless [`surface::NON_COLLIDABLE`]).
    pub invisible: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Piece {
    /// Names the model: its checksum is the model's name in the library.
    pub name: String,
    pub faces: Vec<PieceFace>,
}

/// A texture to add: `pixels` are RGBA rows from the top.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewTexture {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 4]>,
    pub tiled: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("piece {0:?}: a face has {1} corners; faces have 3 or 4")]
    Corners(String, usize),
    #[error("piece {0:?} has {1} vertices; a piece can have at most {MAX_VERTICES}")]
    TooManyVertices(String, usize),
    #[error("piece {0:?} reaches {1:.0} game units from its origin; the most is {MAX_EXTENT}")]
    TooBig(String, f64),
    #[error("piece {0:?} has no faces")]
    Empty(String),
    #[error("piece {0:?}: a face's texture has {1} corners for {2} points")]
    TextureCorners(String, usize, usize),
    #[error("piece {0:?}: a face's colours have {1} corners for {2} points")]
    ColorCorners(String, usize, usize),
    #[error("the library would have {0} models; the game loads at most {MAX_MODELS}")]
    TooManyModels(usize),
    #[error("texture {0:?} is {1}x{2}; textures are at most {MAX_TEXTURE_SIZE} on a side")]
    TextureTooBig(String, u32, u32),
    #[error("texture {0:?} has {1} pixels for {2}x{3}")]
    TexturePixels(String, usize, u32, u32),
    #[error("a model named {0:?} is already in the library")]
    NameTaken(String),
    #[error(transparent)]
    Data(#[from] crate::DataError),
}

/// A 32-bit name for a model, texture or palette: CRC-32 of the name in
/// lower case. The game only compares them.
pub fn name_checksum(name: &str) -> u32 {
    crc32(name.to_lowercase().as_bytes())
}

/// CRC-32 (IEEE, as zlib's).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

// --- Models -----------------------------------------------------------------------

/// Add `pieces` to a theme's piece library, after its own models. Returns the
/// model index (the piece id) of each. On an error the library is unchanged.
pub fn add_pieces(library: &mut PsxFile, pieces: &[Piece]) -> Result<Vec<u16>, BuildError> {
    let mut work = library.clone();
    let ids = add_pieces_to(&mut work, pieces)?;
    *library = work;
    Ok(ids)
}

fn add_pieces_to(library: &mut PsxFile, pieces: &[Piece]) -> Result<Vec<u16>, BuildError> {
    let total = library.models.len() + pieces.len();
    if total > MAX_MODELS || library.objects.len() + pieces.len() > MAX_MODELS {
        return Err(BuildError::TooManyModels(total));
    }
    let mut names: BTreeSet<u32> = library.model_names.iter().copied().collect();
    let rgbs_before = rgbs_offset(library)?;
    let showroom = showroom_row(library);
    let mut ids = Vec::with_capacity(pieces.len());
    for (k, piece) in pieces.iter().enumerate() {
        let name = name_checksum(&piece.name);
        if !names.insert(name) {
            return Err(BuildError::NameTaken(piece.name.clone()));
        }
        let model = build_model(piece, &mut library.texture_names)?;
        let index = library.models.len();
        let x = showroom.0 + k as i32 * SHOWROOM_SPACING;
        library.objects.push(Object {
            position: [x * 4096, 0, showroom.1 * 4096],
            model_index: index as u16,
            unknown_rgbx: rgbs_before.unwrap_or(0),
            ..Default::default()
        });
        library.models.push(model);
        // Names line up with the models: pad any the library lacks.
        library.model_names.resize(index, 0);
        library.model_names.push(name);
        ids.push(index as u16);
    }
    // The objects point at the RGBs chunk, which moved past the new models.
    if let (Some(before), Some(after)) = (rgbs_before, rgbs_offset(library)?) {
        for o in &mut library.objects {
            if o.unknown_rgbx == before {
                o.unknown_rgbx = after;
            }
        }
    }
    Ok(ids)
}

/// Where the `RGBs` chunk's payload sits in the file as it would be written.
fn rgbs_offset(psx: &PsxFile) -> Result<Option<u32>, crate::DataError> {
    let Some(i) = psx.tags.iter().position(|(t, _)| *t == TAG_RGBS) else { return Ok(None) };
    let bytes = psx.to_bytes()?;
    let mut at = u32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes")) as usize;
    for (_, payload) in &psx.tags[..i] {
        at += 8 + payload.len();
    }
    Ok(Some((at + 8) as u32))
}

/// Where new objects go: a row in front of the game's pieces, `(x, z)` in
/// game units.
fn showroom_row(psx: &PsxFile) -> (i32, i32) {
    let z = psx.objects.iter().map(|o| o.position[2] >> 12).max().unwrap_or(0);
    let x = psx.objects.iter().map(|o| o.position[0] >> 12).min().unwrap_or(0);
    (x, z + 2 * SHOWROOM_SPACING)
}

/// One piece as a model. Texture checksums the library's name table lacks
/// are added to it.
pub fn build_model(piece: &Piece, texture_names: &mut Vec<u32>) -> Result<Model, BuildError> {
    let name = || piece.name.clone();
    if piece.faces.is_empty() {
        return Err(BuildError::Empty(name()));
    }
    let mut model = Model { flags: MODEL_FLAGS, unknown_2: MODEL_UNKNOWN_2, ..Default::default() };
    let mut index: HashMap<[i16; 3], u8> = HashMap::new();
    for face in &piece.faces {
        let n = face.points.len();
        if n != 3 && n != 4 {
            return Err(BuildError::Corners(name(), n));
        }
        if let Some((_, uvs)) = &face.texture {
            if uvs.len() != n {
                return Err(BuildError::TextureCorners(name(), uvs.len(), n));
            }
        }
        if let Some(colors) = &face.colors {
            if colors.len() != n {
                return Err(BuildError::ColorCorners(name(), colors.len(), n));
            }
        }
        let mut ids = Vec::with_capacity(4);
        for p in stored_order(&face.points) {
            let far = p.iter().fold(0.0f64, |m, c| m.max(c.abs()));
            if far > MAX_EXTENT {
                return Err(BuildError::TooBig(name(), far));
            }
            let local = [p[0].round() as i16, p[1].round() as i16, p[2].round() as i16];
            let next = index.len();
            let id = *index.entry(local).or_insert_with(|| {
                model.vertices.push([local[0], local[1], local[2], 0]);
                next.min(255) as u8
            });
            if model.vertices.len() > MAX_VERTICES {
                return Err(BuildError::TooManyVertices(name(), model.vertices.len()));
            }
            ids.push(id);
        }
        let corners: Vec<[i16; 4]> = ids[..3].iter().map(|&i| model.vertices[i as usize]).collect();
        let normal = face_normal(&corners);
        model.normals.push([normal[0], normal[1], normal[2], 0]);
        model.faces.push(build_face(face, &ids, model.normals.len() - 1, texture_names));
    }
    model.compute_bounds();
    let radius = model
        .vertices
        .iter()
        .map(|v| ((v[0] as f64).powi(2) + (v[1] as f64).powi(2) + (v[2] as f64).powi(2)).sqrt())
        .fold(0.0, f64::max);
    model.unknown_1 = (radius * 4096.0).round() as u32;
    Ok(model)
}

fn build_face(face: &PieceFace, ids: &[u8], normal: usize, texture_names: &mut Vec<u32>) -> Face {
    let tri = ids.len() == 3;
    let textured = face.texture.is_some() && !face.invisible;
    let mut flags = if face.invisible {
        face_flags::INVISIBLE
    } else if textured {
        FLAGS_TEXTURED
    } else {
        FLAGS_PLAIN
    };
    if tri {
        flags |= face_flags::TRIANGLE;
    }
    let mut vertices = [0u8; 4];
    vertices[..ids.len()].copy_from_slice(ids);
    let [r, g, b] = average_color(face.colors.as_deref());
    let code = match (textured, tri) {
        (true, true) => CODE_TRI_TEXTURED,
        (true, false) => CODE_QUAD_TEXTURED,
        (false, true) => CODE_TRI,
        (false, false) => CODE_QUAD,
    };
    let mut out = Face {
        flags,
        vertices,
        shade: [r, g, b, code],
        normal_index: normal as u16,
        surface_flags: face.surface,
        ..Default::default()
    };
    if let (true, Some((checksum, uvs))) = (textured, &face.texture) {
        let at = texture_names.iter().position(|n| n == checksum).unwrap_or_else(|| {
            texture_names.push(*checksum);
            texture_names.len() - 1
        });
        out.texture_index = Some(at as u32);
        let mut uv = [0u8; 8];
        for (k, [u, v]) in stored_order(uvs).into_iter().enumerate() {
            uv[2 * k] = byte(u);
            uv[2 * k + 1] = byte(v);
        }
        out.uv = Some(uv);
        // FLAGS_TEXTURED has EXTRA4: four zero bytes, as the game's own faces.
        out.extra4 = Some([0; 4]);
    }
    out
}

/// Perimeter order to the order a face stores: a quad as 0, 1, 3, 2 (the
/// game draws it as the triangles 0-1-2 and 1-2-3).
fn stored_order<T: Copy>(values: &[T]) -> Vec<T> {
    match values {
        [a, b, c, d] => vec![*a, *b, *d, *c],
        _ => values.to_vec(),
    }
}

/// The face's normal from its first three stored corners, 4096 = 1. It
/// points out of the piece, the way the face is seen: the game's own
/// normals all agree with this, and its pieces' tops all point up.
fn face_normal(v: &[[i16; 4]]) -> [i16; 3] {
    let d = |i: usize, k: usize| v[i][k] as f64 - v[0][k] as f64;
    let (a, b) = ([d(1, 0), d(1, 1), d(1, 2)], [d(2, 0), d(2, 1), d(2, 2)]);
    let c = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let length = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
    if length == 0.0 {
        return [0, -4096, 0];
    }
    c.map(|x| (-x * 4096.0 / length).round() as i16)
}

fn average_color(colors: Option<&[[u8; 3]]>) -> [u8; 3] {
    match colors {
        Some(cs) if !cs.is_empty() => {
            let mut sum = [0u32; 3];
            for c in cs {
                for k in 0..3 {
                    sum[k] += c[k] as u32;
                }
            }
            sum.map(|s| ((s as f64 / cs.len() as f64).round()) as u8)
        }
        _ => [128, 128, 128],
    }
}

fn byte(v: f64) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

// --- Textures ---------------------------------------------------------------------

/// Add `textures` to a theme's texture library. One already there (by name)
/// is left as it is. Returns each texture's name checksum.
pub fn add_textures(library: &mut PsxFile, textures: &[NewTexture]) -> Result<Vec<u32>, BuildError> {
    let mut out = Vec::with_capacity(textures.len());
    for t in textures {
        let checksum = name_checksum(&t.name);
        out.push(checksum);
        if library.texture_names.contains(&checksum) {
            continue;
        }
        let (palette, indices) = quantise(t)?;
        let count = if palette.len() <= 16 { 16 } else { 256 };
        let palette_name = name_checksum(&format!("palette_{checksum:08x}"));
        let mut colours = palette.clone();
        colours.resize(count, TRANSPARENT);
        if count == 16 {
            library.palettes4.push((palette_name, colours.try_into().expect("16 colours")));
        } else {
            library.palettes8.push((palette_name, Box::new(colours.try_into().expect("256 colours"))));
        }
        // Rows are padded to 4 texels (16 colours) or 2 (256), the data to 4 bytes.
        let (w, h) = (t.width as usize, t.height as usize);
        let row = if count == 16 { (w + 3) & !3 } else { (w + 1) & !1 };
        let mut data = Vec::new();
        for y in 0..h {
            let mut line: Vec<u8> = indices[y * w..(y + 1) * w].to_vec();
            line.resize(row, 0);
            if count == 16 {
                data.extend(line.chunks(2).map(|p| p[0] | (p[1] << 4)));
            } else {
                data.extend(line);
            }
        }
        data.resize(data.len().div_ceil(4) * 4, 0);
        library.texture_names.push(checksum);
        library.textures.push(Texture {
            flags: if t.tiled { TEXTURE_TILED } else { 0 },
            color_count: count as u32,
            palette_name,
            name_index: (library.texture_names.len() - 1) as u32,
            width: t.width as u16,
            height: t.height as u16,
            data,
        });
    }
    Ok(out)
}

/// The texture's palette (15-bit colours) and each pixel's index in it.
fn quantise(t: &NewTexture) -> Result<(Vec<u16>, Vec<u8>), BuildError> {
    if t.width == 0 || t.height == 0 || t.width > MAX_TEXTURE_SIZE || t.height > MAX_TEXTURE_SIZE {
        return Err(BuildError::TextureTooBig(t.name.clone(), t.width, t.height));
    }
    if t.pixels.len() != (t.width * t.height) as usize {
        return Err(BuildError::TexturePixels(t.name.clone(), t.pixels.len(), t.width, t.height));
    }
    let colours: Vec<u16> = t
        .pixels
        .iter()
        .map(|&[r, g, b, a]| if a < 128 { TRANSPARENT } else { to_15bit(r, g, b) })
        .collect();
    let unique: BTreeSet<u16> = colours.iter().copied().collect();
    if unique.len() <= 16 {
        let palette: Vec<u16> = unique.into_iter().collect();
        let lookup: HashMap<u16, u8> = palette.iter().enumerate().map(|(i, &c)| (c, i as u8)).collect();
        return Ok((palette, colours.iter().map(|c| lookup[c]).collect()));
    }
    // More than 16: cut to 256, keeping see-through as entry 0.
    let see_through = unique.contains(&TRANSPARENT);
    let rgb: Vec<[u8; 3]> = unique
        .iter()
        .filter(|&&c| c != TRANSPARENT)
        .map(|&c| [(c & 31) as u8, ((c >> 5) & 31) as u8, ((c >> 10) & 31) as u8])
        .collect();
    let (reduced, boxes) = median_cut(&rgb, if see_through { 255 } else { 256 });
    let offset = see_through as usize;
    let mut palette: Vec<u16> = if see_through { vec![TRANSPARENT] } else { vec![] };
    palette.extend(reduced.iter().map(|&[r, g, b]| match pack(r, g, b) {
        TRANSPARENT => OPAQUE_BLACK,
        c => c,
    }));
    let mut lookup: HashMap<u16, u8> = HashMap::new();
    if see_through {
        lookup.insert(TRANSPARENT, 0);
    }
    for (c, &bx) in rgb.iter().zip(&boxes) {
        lookup.insert(pack(c[0], c[1], c[2]), (bx + offset) as u8);
    }
    Ok((palette, colours.iter().map(|c| lookup[c]).collect()))
}

fn pack(r: u8, g: u8, b: u8) -> u16 {
    r as u16 | (g as u16) << 5 | (b as u16) << 10
}

fn to_15bit(r: u8, g: u8, b: u8) -> u16 {
    match pack(r >> 3, g >> 3, b >> 3) {
        TRANSPARENT => OPAQUE_BLACK,
        c => c,
    }
}

/// `colors` (unique) cut into at most `count` boxes: each box's average, and
/// the box each colour fell in (in `colors` order).
fn median_cut(colors: &[[u8; 3]], count: usize) -> (Vec<[u8; 3]>, Vec<usize>) {
    if colors.len() <= count {
        return (colors.to_vec(), (0..colors.len()).collect());
    }
    // Boxes hold indices into `colors`.
    let mut boxes: Vec<Vec<usize>> = vec![(0..colors.len()).collect()];
    let span = |b: &[usize]| -> (i32, usize) {
        if b.len() < 2 {
            return (-1, 0);
        }
        let ext = |k: usize| {
            let (lo, hi) = b.iter().fold((u8::MAX, 0u8), |(lo, hi), &i| (lo.min(colors[i][k]), hi.max(colors[i][k])));
            hi as i32 - lo as i32
        };
        let e = [ext(0), ext(1), ext(2)];
        let axis = (0..3).max_by_key(|&k| (e[k], std::cmp::Reverse(k))).expect("three axes");
        (e[axis], axis)
    };
    let mut spans: Vec<(i32, usize)> = vec![span(&boxes[0])];
    while boxes.len() < count {
        // The first of the widest, as Python's max().
        let widest = (0..boxes.len())
            .max_by_key(|&i| (spans[i].0, std::cmp::Reverse(i)))
            .expect("at least one box");
        let (extent, axis) = spans[widest];
        if extent <= 0 {
            break;
        }
        let mut b = boxes.remove(widest);
        spans.remove(widest);
        b.sort_by_key(|&i| colors[i][axis]);
        let back = b.split_off(b.len() / 2);
        for part in [b, back] {
            spans.push(span(&part));
            boxes.push(part);
        }
    }
    let mut which = vec![0; colors.len()];
    let palette = boxes
        .iter()
        .enumerate()
        .map(|(bi, b)| {
            let mut sum = [0u32; 3];
            for &i in b {
                which[i] = bi;
                for k in 0..3 {
                    sum[k] += colors[i][k] as u32;
                }
            }
            sum.map(|s| (s as f64 / b.len() as f64).round() as u8)
        })
        .collect();
    (palette, which)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A level square facing up.
    fn quad(y: f64) -> Vec<[f64; 3]> {
        vec![[-170.0, y, 170.0], [170.0, y, 170.0], [170.0, y, -170.0], [-170.0, y, -170.0]]
    }

    fn box_piece(name: &str) -> Piece {
        // A 340-wide block, 170 tall: its top and four sides.
        let top = -170.0;
        let side = |a: [f64; 2], b: [f64; 2]| PieceFace {
            points: vec![[a[0], 0.0, a[1]], [b[0], 0.0, b[1]], [b[0], top, b[1]], [a[0], top, a[1]]],
            colors: Some(vec![[200, 100, 50]; 4]),
            surface: surface::WALL,
            ..Default::default()
        };
        Piece {
            name: name.into(),
            faces: vec![
                PieceFace {
                    points: quad(top),
                    texture: Some((name_checksum("top"), vec![[0.0, 0.0], [63.0, 0.0], [63.0, 63.0], [0.0, 63.0]])),
                    ..Default::default()
                },
                side([-170.0, -170.0], [170.0, -170.0]),
                side([170.0, -170.0], [170.0, 170.0]),
                side([170.0, 170.0], [-170.0, 170.0]),
                side([-170.0, 170.0], [-170.0, -170.0]),
            ],
        }
    }

    /// The normal of each face of the game's own pieces, computed from its
    /// corners, agrees with the one stored. Runs with `PARKED_DATA_DIR`.
    #[test]
    fn normals_agree_with_the_games() {
        let Some(dir) = std::env::var_os("PARKED_DATA_DIR") else { return };
        let lib = PsxFile::from_path(std::path::Path::new(&dir).join("SKED1.PSX")).unwrap();
        let (mut agree, mut total) = (0, 0);
        for m in &lib.models {
            for f in &m.faces {
                let corners: Vec<[i16; 4]> = f.vertices[..3].iter().map(|&i| m.vertices[i as usize]).collect();
                let ours = face_normal(&corners);
                let theirs = m.normals[f.normal_index as usize];
                let dot: f64 = (0..3).map(|k| ours[k] as f64 * theirs[k] as f64).sum::<f64>() / (4096.0 * 4096.0);
                total += 1;
                if dot > 0.99 {
                    agree += 1;
                }
            }
        }
        // Flat faces at a piece's top (y is down, so its least y): their
        // normals say which way the game's winding faces.
        let (mut up, mut down) = (0, 0);
        for m in &lib.models {
            let top = m.vertices.iter().map(|v| v[1]).min().unwrap_or(0);
            for f in &m.faces {
                let n = if f.flags & face_flags::TRIANGLE != 0 { 3 } else { 4 };
                if f.vertices[..n].iter().all(|&i| m.vertices[i as usize][1] == top) && f.flags & face_flags::INVISIBLE == 0 {
                    let ny = m.normals[f.normal_index as usize][1];
                    if ny < 0 { up += 1 } else if ny > 0 { down += 1 }
                }
            }
        }
        eprintln!("top faces: {up} normals up, {down} down");
        assert!(up > 0 && down == 0, "normals point out of the piece");
        eprintln!("{agree} of {total} normals agree");
        assert!(agree * 100 >= total * 95, "{agree} of {total}");
    }

    #[test]
    fn checksums_are_zlib_crc32_of_the_lower_case_name() {
        // zlib.crc32(b"hello") and of "" in Python.
        assert_eq!(name_checksum("HeLLo"), 0x3610_a686);
        assert_eq!(name_checksum(""), 0);
    }

    #[test]
    fn a_box_becomes_a_model_like_the_games() {
        let mut names = vec![name_checksum("other")];
        let m = build_model(&box_piece("block"), &mut names).unwrap();
        assert_eq!(m.flags, 0x8);
        assert_eq!(m.unknown_2, 0xffff_7fff);
        assert_eq!(m.vertices.len(), 8, "shared corners are one vertex");
        assert_eq!((m.normals.len(), m.faces.len()), (5, 5));
        assert_eq!(m.bounds, [170, -170, 0, -170, 170, -170]);
        // sqrt(170^2 * 3) = 294.45 units, in 4096ths.
        assert_eq!(m.unknown_1, ((3.0f64 * 170.0 * 170.0).sqrt() * 4096.0).round() as u32);
        // The top: textured, a quad stored 0-1-3-2, the new texture named.
        let top = &m.faces[0];
        assert_eq!(top.flags, 0x1023);
        assert_eq!(top.shade, [128, 128, 128, 0x2c]);
        assert_eq!(top.texture_index, Some(1));
        assert_eq!(names, vec![name_checksum("other"), name_checksum("top")]);
        assert_eq!(top.uv, Some([0, 0, 63, 0, 0, 63, 63, 63]));
        assert_eq!(top.extra4, Some([0; 4]));
        // Its normal points up (y is down): 0, -4096, 0.
        assert_eq!(m.normals[0], [0, -4096, 0, 0]);
        // A side: plain, its colour, wallride.
        let side = &m.faces[1];
        assert_eq!(side.flags, 0x1000);
        assert_eq!(side.shade, [200, 100, 50, 0x28]);
        assert_eq!(side.surface_flags, surface::WALL);
    }

    #[test]
    fn a_triangle_repeats_no_vertex_and_says_so() {
        let piece = Piece {
            name: "tri".into(),
            faces: vec![PieceFace { points: quad(0.0)[..3].to_vec(), ..Default::default() }],
        };
        let m = build_model(&piece, &mut vec![]).unwrap();
        assert_eq!(m.faces[0].flags, 0x1010);
        assert_eq!(m.faces[0].shade[3], 0x20);
        assert_eq!(m.faces[0].vertices, [0, 1, 2, 0]);
    }

    #[test]
    fn limits_are_errors() {
        let mut far = box_piece("far");
        far.faces[0].points[0][0] = 20000.0;
        assert!(matches!(build_model(&far, &mut vec![]), Err(BuildError::TooBig(..))));
        let mut five = box_piece("five");
        five.faces[0].points.push([0.0, 0.0, 0.0]);
        assert!(matches!(build_model(&five, &mut vec![]), Err(BuildError::Corners(_, 5))));
        let many = Piece {
            name: "many".into(),
            faces: (0..100)
                .map(|i| PieceFace { points: quad(i as f64 * 3.0), ..Default::default() })
                .collect(),
        };
        assert!(matches!(build_model(&many, &mut vec![]), Err(BuildError::TooManyVertices(..))));
        let empty = Piece { name: "empty".into(), faces: vec![] };
        assert!(matches!(build_model(&empty, &mut vec![]), Err(BuildError::Empty(_))));
    }

    #[test]
    fn pieces_go_after_the_librarys_models_with_objects_and_names() {
        let mut lib = PsxFile {
            objects: vec![Object { model_index: 0, position: [-4096 * 1000, 0, 4096 * 500], unknown_rgbx: 0, ..Default::default() }],
            models: vec![build_model(&box_piece("game"), &mut vec![]).unwrap()],
            model_names: vec![name_checksum("game")],
            tags: vec![(TAG_RGBS, vec![0; 68]), (7, vec![1; 16])],
            ..Default::default()
        };
        // The game's objects point at the RGBs payload.
        let rgbs = rgbs_offset(&lib).unwrap().unwrap();
        lib.objects[0].unknown_rgbx = rgbs;

        let ids = add_pieces(&mut lib, &[box_piece("one"), box_piece("two")]).unwrap();
        assert_eq!(ids, vec![1, 2]);
        assert_eq!(lib.model_names[1..], [name_checksum("one"), name_checksum("two")]);
        assert_eq!(lib.objects.len(), 3);
        assert_eq!(lib.objects[2].model_index, 2);
        // In a row in front of the game's piece, apart.
        assert_eq!(lib.objects[1].position[2], (500 + 2 * SHOWROOM_SPACING) * 4096);
        assert_eq!(lib.objects[2].position[0] - lib.objects[1].position[0], SHOWROOM_SPACING * 4096);

        // Every object follows the RGBs chunk to where it now is.
        let bytes = lib.to_bytes().unwrap();
        let tags_at = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        for o in &lib.objects {
            assert_eq!(o.unknown_rgbx, tags_at + 8);
        }
        assert_eq!(&bytes[tags_at as usize..tags_at as usize + 4], b"RGBs");
        assert_eq!(PsxFile::parse(&bytes).unwrap(), lib);

        let before = lib.clone();
        assert!(matches!(add_pieces(&mut lib, &[box_piece("one")]), Err(BuildError::NameTaken(n)) if n == "one"));
        assert_eq!(lib, before, "a failed add changes nothing");
    }

    #[test]
    fn the_library_has_room_for_250() {
        let mut lib = PsxFile::default();
        let pieces: Vec<Piece> = (0..251).map(|i| box_piece(&format!("p{i}"))).collect();
        assert!(matches!(add_pieces(&mut lib, &pieces), Err(BuildError::TooManyModels(251))));
        assert_eq!(add_pieces(&mut lib, &pieces[..250]).unwrap().len(), 250);
    }

    fn texture(name: &str, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> NewTexture {
        let pixels = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect();
        NewTexture { name: name.into(), width: w, height: h, pixels, tiled: true }
    }

    #[test]
    fn a_few_colours_make_a_16_colour_texture() {
        let mut lib = PsxFile::default();
        let t = texture("checks", 6, 2, |x, y| if (x + y) % 2 == 0 { [255, 0, 0, 255] } else { [0, 0, 0, 0] });
        let names = add_textures(&mut lib, std::slice::from_ref(&t)).unwrap();
        assert_eq!(names, vec![name_checksum("checks")]);
        let tex = &lib.textures[0];
        assert_eq!((tex.color_count, tex.width, tex.height, tex.flags), (16, 6, 2, TEXTURE_TILED));
        assert_eq!(lib.texture_names[tex.name_index as usize], name_checksum("checks"));
        let (pal_name, pal) = &lib.palettes4[0];
        assert_eq!(*pal_name, tex.palette_name);
        // See-through is 0x0000, red is 31.
        assert_eq!(pal[..2], [TRANSPARENT, 31]);
        // Rows of 8 texels (padded to 4), 2 to a byte: 4 bytes a row.
        assert_eq!(tex.data, vec![0x01, 0x01, 0x01, 0x00, 0x10, 0x10, 0x10, 0x00]);
        // Added again: nothing changes.
        add_textures(&mut lib, &[t]).unwrap();
        assert_eq!(lib.textures.len(), 1);
        let bytes = lib.to_bytes().unwrap();
        assert_eq!(PsxFile::parse(&bytes).unwrap(), lib);
    }

    #[test]
    fn many_colours_are_cut_to_256() {
        let mut lib = PsxFile::default();
        let t = texture("ramp", 64, 64, |x, y| [(x * 4) as u8, (y * 4) as u8, 128, if x == 0 { 0 } else { 255 }]);
        add_textures(&mut lib, &[t]).unwrap();
        let tex = &lib.textures[0];
        assert_eq!(tex.color_count, 256);
        assert_eq!(tex.data.len(), 64 * 64);
        let pal = &lib.palettes8[0].1;
        assert_eq!(pal[0], TRANSPARENT);
        // The see-through column is index 0; nothing else is.
        assert!(tex.data.chunks(64).all(|row| row[0] == 0 && row[1..].iter().all(|&i| i != 0)));
        assert!(pal[1..].iter().all(|&c| c != TRANSPARENT));
    }

    #[test]
    fn black_stays_drawn() {
        assert_eq!(to_15bit(0, 0, 0), OPAQUE_BLACK);
        assert_eq!(to_15bit(255, 255, 255), 0x7fff);
    }

    #[test]
    fn too_big_textures_are_errors() {
        let mut lib = PsxFile::default();
        let t = texture("big", 512, 4, |_, _| [0, 0, 0, 255]);
        assert!(matches!(add_textures(&mut lib, &[t]), Err(BuildError::TextureTooBig(..))));
    }

    /// The box added to the real SKED1.PSX and its texture to SKED1_L.PSX
    /// read back through ParkEd's own readers. Runs with `PARKED_DATA_DIR`.
    #[test]
    fn a_piece_in_the_real_libraries_reads_back() {
        let Some(dir) = std::env::var_os("PARKED_DATA_DIR") else { return };
        let dir = std::path::Path::new(&dir);
        let mut lib = PsxFile::from_path(dir.join("SKED1.PSX")).unwrap();
        let mut texlib = PsxFile::from_path(dir.join("SKED1_L.PSX")).unwrap();
        let games = lib.models.len();

        let tex = texture("top", 64, 64, |x, y| [(x * 4) as u8, (y * 4) as u8, 50, 255]);
        add_textures(&mut texlib, &[tex]).unwrap();
        let ids = add_pieces(&mut lib, &[box_piece("parked test block")]).unwrap();
        assert_eq!(ids, vec![games as u16]);

        let models = crate::psx::PsxLibrary::parse(&lib.to_bytes().unwrap()).unwrap();
        let textures = crate::TextureLibrary::parse(&texlib.to_bytes().unwrap()).unwrap();
        let added = &models.models[games];
        assert_eq!(added.vertices.len(), 8);
        assert_eq!(added.faces.len(), 5);
        let (tex_index, _) = added.faces[0].texture.expect("the top is textured");
        let name = models.texture_names[tex_index as usize];
        let found = textures.index_of(name).expect("the texture library has the top");
        assert_eq!(textures.textures()[found].width, 64);
    }
}
