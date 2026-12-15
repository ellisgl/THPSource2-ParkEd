//! Reads and writes a whole THPS2 `.PSX` file (version 4, the PC game's).
//!
//! [`crate::psx`] reads only what ParkEd draws. This module keeps everything:
//! the objects placing models, the models (vertices, face normals, faces),
//! the tagged chunks, the model and texture name tables, the palettes and the
//! textures. Fields whose meaning is unknown are kept as they are, so a file
//! read and written again is the same, byte for byte. That is what lets
//! ParkEd add models to the game's own `SKED<n>.PSX` libraries.
//!
//! Ported from `io_thps_scene/thps2_psx.py`, which follows THPSource2's
//! `src/assets/psx_asset.cpp`.

use crate::DataError;

pub const VERSION: u16 = 4;
pub const MARKER: u16 = 2;
/// Ends the list of tagged chunks.
pub const TAG_END: u32 = 0xffff_ffff;

/// Face flags: the face's first half-word.
pub mod face_flags {
    /// Four texture coordinates follow.
    pub const UV: u16 = 0x01;
    /// A texture index follows (in a model without [`super::MODEL_NO_TEXTURES`]).
    pub const TEXTURED: u16 = 0x02;
    /// Eight more bytes follow.
    pub const EXTRA8: u16 = 0x08;
    pub const TRIANGLE: u16 = 0x10;
    /// Four more bytes follow (in a model without [`super::MODEL_NO_TEXTURES`]).
    pub const EXTRA4: u16 = 0x20;
    pub const INVISIBLE: u16 = 0x80;
    pub const GOURAUD: u16 = 0x800;
}

/// Model flag: the faces carry no texture index.
pub const MODEL_NO_TEXTURES: u16 = 0x01;

const OBJECT_SIZE: usize = 36;
const MODEL_HEADER_SIZE: usize = 28;
const FACE_HEADER_SIZE: usize = 16;

/// A whole PSX file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PsxFile {
    pub version: u16,
    pub marker: u16,
    pub objects: Vec<Object>,
    pub models: Vec<Model>,
    /// Tagged chunks, `(type, payload)`, before the terminator.
    pub tags: Vec<(u32, Vec<u8>)>,
    /// A name checksum per model.
    pub model_names: Vec<u32>,
    /// Name checksums of the textures; a face's texture index picks one.
    pub texture_names: Vec<u32>,
    /// 16-colour palettes: `(name, colours)`.
    pub palettes4: Vec<(u32, [u16; 16])>,
    /// 256-colour palettes: `(name, colours)`.
    pub palettes8: Vec<(u32, Box<[u16; 256]>)>,
    pub textures: Vec<Texture>,
    /// The tag list ends with [`TAG_END`] (a file with nothing after the
    /// models has none).
    pub has_terminator: bool,
    /// The name tables, palettes and textures follow the tags.
    pub has_tables: bool,
    /// Unexplained bytes between the model offset table and the first model.
    pub models_gap: Vec<u8>,
    /// Unexplained bytes between the texture offset table and the first texture.
    pub textures_gap: Vec<u8>,
    /// Bytes after the tables, in a file without textures.
    pub trailing: Vec<u8>,
}

/// An instance of a model, placed in the level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Object {
    pub flags: u32,
    /// Game units * 4096 (fixed point).
    pub position: [i32; 3],
    pub unknown_1: u32,
    pub unknown_2: u16,
    pub model_index: u16,
    pub unknown_x: i16,
    pub unknown_y: i16,
    pub unknown_3: u32,
    pub unknown_rgbx: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Model {
    pub flags: u16,
    pub unknown_1: u32,
    /// `(xmax, xmin, ymax, ymin, zmax, zmin)` in game units.
    pub bounds: [i16; 6],
    pub unknown_2: u32,
    /// `(x, y, z, w)` in game units, y down.
    pub vertices: Vec<[i16; 4]>,
    /// `(x, y, z, w)`, 4096 = 1.0.
    pub normals: Vec<[i16; 4]>,
    pub faces: Vec<Face>,
    /// Bytes after the last face.
    pub tail: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Face {
    pub flags: u16,
    /// Four vertex indices (a triangle repeats one).
    pub vertices: [u8; 4],
    /// RGB plus a code byte, or palette indices with [`face_flags::GOURAUD`].
    pub shade: [u8; 4],
    pub normal_index: u16,
    /// Collision: vert, wallride and so on.
    pub surface_flags: u16,
    /// Into [`PsxFile::texture_names`].
    pub texture_index: Option<u32>,
    /// `(u0, v0, u1, v1, u2, v2, u3, v3)` in texels.
    pub uv: Option<[u8; 8]>,
    pub extra8: Option<[u8; 8]>,
    pub extra4: Option<[u8; 4]>,
    /// Bytes left in the face's declared length.
    pub tail: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Texture {
    pub flags: u32,
    /// 16, 256 (with a palette) or 65536 (15-bit colour).
    pub color_count: u32,
    pub palette_name: u32,
    /// Into [`PsxFile::texture_names`].
    pub name_index: u32,
    pub width: u16,
    pub height: u16,
    /// The texels, and whatever padding follows them.
    pub data: Vec<u8>,
}

impl Default for PsxFile {
    fn default() -> Self {
        Self {
            version: VERSION,
            marker: MARKER,
            objects: Vec::new(),
            models: Vec::new(),
            tags: Vec::new(),
            model_names: Vec::new(),
            texture_names: Vec::new(),
            palettes4: Vec::new(),
            palettes8: Vec::new(),
            textures: Vec::new(),
            has_terminator: true,
            has_tables: true,
            models_gap: Vec::new(),
            textures_gap: Vec::new(),
            trailing: Vec::new(),
        }
    }
}

// --- Reading -------------------------------------------------------------------

/// Bounds-checked little-endian reads.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn slice(&self, at: usize, len: usize) -> Result<&[u8], DataError> {
        at.checked_add(len)
            .and_then(|end| self.0.get(at..end))
            .ok_or(DataError::PsxTruncated)
    }
    fn array<const N: usize>(&self, at: usize) -> Result<[u8; N], DataError> {
        Ok(self.slice(at, N)?.try_into().expect("slice has N bytes"))
    }
    fn u16(&self, at: usize) -> Result<u16, DataError> {
        Ok(u16::from_le_bytes(self.array(at)?))
    }
    fn i16(&self, at: usize) -> Result<i16, DataError> {
        Ok(i16::from_le_bytes(self.array(at)?))
    }
    fn u32(&self, at: usize) -> Result<u32, DataError> {
        Ok(u32::from_le_bytes(self.array(at)?))
    }
    fn i32(&self, at: usize) -> Result<i32, DataError> {
        Ok(i32::from_le_bytes(self.array(at)?))
    }
    fn u32s(&self, at: usize, count: usize) -> Result<Vec<u32>, DataError> {
        (0..count).map(|i| self.u32(at + 4 * i)).collect()
    }
    fn i16x4(&self, at: usize) -> Result<[i16; 4], DataError> {
        Ok([self.i16(at)?, self.i16(at + 2)?, self.i16(at + 4)?, self.i16(at + 6)?])
    }
    /// A count read from the file, refused when it could not fit in what is
    /// left, so a damaged count can't ask for a huge allocation.
    fn count(&self, at: usize, item_size: usize) -> Result<usize, DataError> {
        let n = self.u32(at)? as usize;
        if n.saturating_mul(item_size) > self.0.len() {
            return Err(DataError::PsxTruncated);
        }
        Ok(n)
    }
}

impl PsxFile {
    pub fn parse(data: &[u8]) -> Result<Self, DataError> {
        let b = Bytes(data);
        if data.len() < 12 {
            return Err(DataError::NotPsx);
        }
        let mut psx = PsxFile {
            version: b.u16(0)?,
            marker: b.u16(2)?,
            ..Default::default()
        };
        if psx.version != VERSION || psx.marker != MARKER {
            return Err(DataError::NotPsx);
        }
        let tag_offset = b.u32(4)? as usize;
        let object_count = b.count(8, OBJECT_SIZE)?;
        let mut cursor = 12;
        for _ in 0..object_count {
            psx.objects.push(read_object(&b, cursor)?);
            cursor += OBJECT_SIZE;
        }
        let model_count = b.count(cursor, 4)?;
        cursor += 4;
        let offsets: Vec<usize> = b.u32s(cursor, model_count)?.into_iter().map(|o| o as usize).collect();
        cursor += 4 * model_count;
        let first = offsets.first().copied().unwrap_or(tag_offset);
        if first != cursor {
            psx.models_gap = b.slice(cursor, first.checked_sub(cursor).ok_or(DataError::PsxTruncated)?)?.to_vec();
        }
        for (i, &start) in offsets.iter().enumerate() {
            let end = offsets.get(i + 1).copied().unwrap_or(tag_offset);
            psx.models.push(read_model(&b, start, end)?);
        }

        let mut cursor = tag_offset;
        if cursor >= data.len() {
            psx.has_terminator = false;
            psx.has_tables = false;
            return Ok(psx);
        }
        loop {
            let tag = b.u32(cursor)?;
            cursor += 4;
            if tag == TAG_END {
                break;
            }
            let size = b.u32(cursor)? as usize;
            cursor += 4;
            psx.tags.push((tag, b.slice(cursor, size)?.to_vec()));
            cursor += size;
        }

        if cursor >= data.len() {
            psx.has_tables = false;
            return Ok(psx);
        }
        psx.model_names = b.u32s(cursor, model_count)?;
        cursor += 4 * model_count;
        let count = b.count(cursor, 4)?;
        psx.texture_names = b.u32s(cursor + 4, count)?;
        cursor += 4 + 4 * count;

        let count = b.count(cursor, 4 + 2 * 16)?;
        cursor += 4;
        for _ in 0..count {
            let mut colours = [0u16; 16];
            for (k, c) in colours.iter_mut().enumerate() {
                *c = b.u16(cursor + 4 + 2 * k)?;
            }
            psx.palettes4.push((b.u32(cursor)?, colours));
            cursor += 4 + 2 * 16;
        }
        let count = b.count(cursor, 4 + 2 * 256)?;
        cursor += 4;
        for _ in 0..count {
            let mut colours = Box::new([0u16; 256]);
            for (k, c) in colours.iter_mut().enumerate() {
                *c = b.u16(cursor + 4 + 2 * k)?;
            }
            psx.palettes8.push((b.u32(cursor)?, colours));
            cursor += 4 + 2 * 256;
        }

        let count = b.count(cursor, 4)?;
        cursor += 4;
        let offsets: Vec<usize> = b.u32s(cursor, count)?.into_iter().map(|o| o as usize).collect();
        cursor += 4 * count;
        if let Some(&first) = offsets.first() {
            if first != cursor {
                let len = first.checked_sub(cursor).ok_or(DataError::PsxTruncated)?;
                psx.textures_gap = b.slice(cursor, len)?.to_vec();
            }
        } else {
            psx.trailing = data[cursor.min(data.len())..].to_vec();
        }
        for (i, &start) in offsets.iter().enumerate() {
            let end = offsets.get(i + 1).copied().unwrap_or(data.len());
            let len = end.checked_sub(start + 20).ok_or(DataError::PsxTruncated)?;
            psx.textures.push(Texture {
                flags: b.u32(start)?,
                color_count: b.u32(start + 4)?,
                palette_name: b.u32(start + 8)?,
                name_index: b.u32(start + 12)?,
                width: b.u16(start + 16)?,
                height: b.u16(start + 18)?,
                data: b.slice(start + 20, len)?.to_vec(),
            });
        }
        Ok(psx)
    }

    pub fn from_path(path: impl AsRef<std::path::Path>) -> Result<Self, DataError> {
        Self::parse(&std::fs::read(path)?)
    }
}

fn read_object(b: &Bytes, at: usize) -> Result<Object, DataError> {
    Ok(Object {
        flags: b.u32(at)?,
        position: [b.i32(at + 4)?, b.i32(at + 8)?, b.i32(at + 12)?],
        unknown_1: b.u32(at + 16)?,
        unknown_2: b.u16(at + 20)?,
        model_index: b.u16(at + 22)?,
        unknown_x: b.i16(at + 24)?,
        unknown_y: b.i16(at + 26)?,
        unknown_3: b.u32(at + 28)?,
        unknown_rgbx: b.u32(at + 32)?,
    })
}

fn read_model(b: &Bytes, start: usize, end: usize) -> Result<Model, DataError> {
    let flags = b.u16(start)?;
    let vertex_count = b.u16(start + 2)? as usize;
    let normal_count = b.u16(start + 4)? as usize;
    let face_count = b.u16(start + 6)? as usize;
    let mut bounds = [0i16; 6];
    for (k, v) in bounds.iter_mut().enumerate() {
        *v = b.i16(start + 12 + 2 * k)?;
    }
    let mut model = Model {
        flags,
        unknown_1: b.u32(start + 8)?,
        bounds,
        unknown_2: b.u32(start + 24)?,
        ..Default::default()
    };
    let mut cursor = start + MODEL_HEADER_SIZE;
    for _ in 0..vertex_count {
        model.vertices.push(b.i16x4(cursor)?);
        cursor += 8;
    }
    for _ in 0..normal_count {
        model.normals.push(b.i16x4(cursor)?);
        cursor += 8;
    }
    let textured = flags & MODEL_NO_TEXTURES == 0;
    for _ in 0..face_count {
        let face_start = cursor;
        let face_flags = b.u16(cursor)?;
        let length = b.u16(cursor + 2)? as usize;
        let mut face = Face {
            flags: face_flags,
            vertices: b.array(cursor + 4)?,
            shade: b.array(cursor + 8)?,
            normal_index: b.u16(cursor + 12)?,
            surface_flags: b.u16(cursor + 14)?,
            ..Default::default()
        };
        cursor += FACE_HEADER_SIZE;
        if textured && face_flags & face_flags::TEXTURED != 0 {
            face.texture_index = Some(b.u32(cursor)?);
            cursor += 4;
        }
        if face_flags & face_flags::UV != 0 {
            face.uv = Some(b.array(cursor)?);
            cursor += 8;
        }
        if face_flags & face_flags::EXTRA8 != 0 {
            face.extra8 = Some(b.array(cursor)?);
            cursor += 8;
        }
        if textured && face_flags & face_flags::EXTRA4 != 0 {
            face.extra4 = Some(b.array(cursor)?);
            cursor += 4;
        }
        let face_end = face_start + length;
        // A face longer than its declared length is damaged.
        let rest = face_end.checked_sub(cursor).ok_or(DataError::PsxTruncated)?;
        face.tail = b.slice(cursor, rest)?.to_vec();
        cursor = face_end;
        model.faces.push(face);
    }
    let rest = end.checked_sub(cursor).ok_or(DataError::PsxTruncated)?;
    model.tail = b.slice(cursor, rest)?.to_vec();
    Ok(model)
}

// --- Writing -------------------------------------------------------------------

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn set_u32(out: &mut [u8], at: usize, v: u32) {
    out[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_i16s(out: &mut Vec<u8>, vs: &[i16]) {
    for v in vs {
        out.extend_from_slice(&v.to_le_bytes());
    }
}
/// An offset or count as the file's 32 bits.
fn word(v: usize) -> Result<u32, DataError> {
    u32::try_from(v).map_err(|_| DataError::PsxTooBig)
}

impl PsxFile {
    pub fn to_bytes(&self) -> Result<Vec<u8>, DataError> {
        let mut out = Vec::new();
        put_u16(&mut out, self.version);
        put_u16(&mut out, self.marker);
        put_u32(&mut out, 0); // the tag offset, filled in below
        put_u32(&mut out, word(self.objects.len())?);
        for o in &self.objects {
            put_u32(&mut out, o.flags);
            for p in o.position {
                out.extend_from_slice(&p.to_le_bytes());
            }
            put_u32(&mut out, o.unknown_1);
            put_u16(&mut out, o.unknown_2);
            put_u16(&mut out, o.model_index);
            put_i16s(&mut out, &[o.unknown_x, o.unknown_y]);
            put_u32(&mut out, o.unknown_3);
            put_u32(&mut out, o.unknown_rgbx);
        }
        put_u32(&mut out, word(self.models.len())?);
        let table = out.len();
        out.resize(table + 4 * self.models.len(), 0);
        out.extend_from_slice(&self.models_gap);
        for (i, model) in self.models.iter().enumerate() {
            let at = word(out.len())?;
            set_u32(&mut out, table + 4 * i, at);
            write_model(&mut out, model)?;
        }
        let tags_at = word(out.len())?;
        set_u32(&mut out, 4, tags_at);
        for (tag, payload) in &self.tags {
            put_u32(&mut out, *tag);
            put_u32(&mut out, word(payload.len())?);
            out.extend_from_slice(payload);
        }
        if self.has_terminator {
            put_u32(&mut out, TAG_END);
        }
        if !self.has_tables {
            return Ok(out);
        }
        // A name per model: missing ones are zero, extra ones dropped.
        for i in 0..self.models.len() {
            put_u32(&mut out, self.model_names.get(i).copied().unwrap_or(0));
        }
        put_u32(&mut out, word(self.texture_names.len())?);
        for &n in &self.texture_names {
            put_u32(&mut out, n);
        }
        put_u32(&mut out, word(self.palettes4.len())?);
        for (name, colours) in &self.palettes4 {
            put_u32(&mut out, *name);
            colours.iter().for_each(|&c| put_u16(&mut out, c));
        }
        put_u32(&mut out, word(self.palettes8.len())?);
        for (name, colours) in &self.palettes8 {
            put_u32(&mut out, *name);
            colours.iter().for_each(|&c| put_u16(&mut out, c));
        }
        put_u32(&mut out, word(self.textures.len())?);
        let table = out.len();
        out.resize(table + 4 * self.textures.len(), 0);
        out.extend_from_slice(&self.textures_gap);
        for (i, t) in self.textures.iter().enumerate() {
            let at = word(out.len())?;
            set_u32(&mut out, table + 4 * i, at);
            put_u32(&mut out, t.flags);
            put_u32(&mut out, t.color_count);
            put_u32(&mut out, t.palette_name);
            put_u32(&mut out, t.name_index);
            put_u16(&mut out, t.width);
            put_u16(&mut out, t.height);
            out.extend_from_slice(&t.data);
        }
        out.extend_from_slice(&self.trailing);
        Ok(out)
    }

    pub fn save(&self, path: impl AsRef<std::path::Path>) -> Result<(), DataError> {
        std::fs::write(path, self.to_bytes()?)?;
        Ok(())
    }
}

fn write_model(out: &mut Vec<u8>, m: &Model) -> Result<(), DataError> {
    let count = |n: usize| u16::try_from(n).map_err(|_| DataError::PsxTooBig);
    put_u16(out, m.flags);
    put_u16(out, count(m.vertices.len())?);
    put_u16(out, count(m.normals.len())?);
    put_u16(out, count(m.faces.len())?);
    put_u32(out, m.unknown_1);
    put_i16s(out, &m.bounds);
    put_u32(out, m.unknown_2);
    for v in &m.vertices {
        put_i16s(out, v);
    }
    for n in &m.normals {
        put_i16s(out, n);
    }
    let textured = m.flags & MODEL_NO_TEXTURES == 0;
    for f in &m.faces {
        let start = out.len();
        put_u16(out, f.flags);
        put_u16(out, 0); // the face's length, filled in below
        out.extend_from_slice(&f.vertices);
        out.extend_from_slice(&f.shade);
        put_u16(out, f.normal_index);
        put_u16(out, f.surface_flags);
        if textured && f.flags & face_flags::TEXTURED != 0 {
            put_u32(out, f.texture_index.unwrap_or(0));
        }
        if f.flags & face_flags::UV != 0 {
            out.extend_from_slice(&f.uv.unwrap_or_default());
        }
        if f.flags & face_flags::EXTRA8 != 0 {
            out.extend_from_slice(&f.extra8.unwrap_or_default());
        }
        if textured && f.flags & face_flags::EXTRA4 != 0 {
            out.extend_from_slice(&f.extra4.unwrap_or_default());
        }
        out.extend_from_slice(&f.tail);
        let len = u16::try_from(out.len() - start).map_err(|_| DataError::PsxTooBig)?;
        out[start + 2..start + 4].copy_from_slice(&len.to_le_bytes());
    }
    out.extend_from_slice(&m.tail);
    Ok(())
}

impl Model {
    /// Set [`Model::bounds`] from the vertices.
    pub fn compute_bounds(&mut self) {
        let Some(first) = self.vertices.first() else {
            self.bounds = [0; 6];
            return;
        };
        let (mut lo, mut hi) = (*first, *first);
        for v in &self.vertices {
            for k in 0..3 {
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
        self.bounds = [hi[0], lo[0], hi[1], lo[1], hi[2], lo[2]];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PsxFile {
        let mut model = Model {
            flags: 0,
            vertices: vec![[0, 0, 0, 0], [100, 0, 0, 0], [0, -50, 20, 0], [100, -50, 20, 0]],
            normals: vec![[0, -4096, 0, 0]],
            faces: vec![
                Face {
                    flags: face_flags::UV | face_flags::TEXTURED,
                    vertices: [0, 1, 2, 3],
                    shade: [128, 128, 128, 0x2c],
                    texture_index: Some(1),
                    uv: Some([0, 0, 31, 0, 0, 31, 31, 31]),
                    ..Default::default()
                },
                Face {
                    flags: face_flags::TRIANGLE | face_flags::EXTRA8,
                    vertices: [0, 1, 2, 2],
                    shade: [10, 20, 30, 0x20],
                    surface_flags: 0x40,
                    extra8: Some([1, 2, 3, 4, 5, 6, 7, 8]),
                    tail: vec![9, 9],
                    ..Default::default()
                },
            ],
            tail: vec![0xaa, 0xbb],
            ..Default::default()
        };
        model.compute_bounds();
        PsxFile {
            objects: vec![Object { model_index: 0, position: [4096, -8192, 0], ..Default::default() }],
            models: vec![model.clone(), model],
            tags: vec![(u32::from_le_bytes(*b"RGBs"), vec![1, 2, 3, 4])],
            model_names: vec![0x1234, 0x5678],
            texture_names: vec![0xdead_beef, 0xfeed_f00d],
            palettes4: vec![(7, [0x7fff; 16])],
            palettes8: vec![(8, Box::new([0x1f; 256]))],
            textures: vec![Texture {
                color_count: 16,
                palette_name: 7,
                name_index: 1,
                width: 4,
                height: 2,
                data: vec![0x12; 4],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn writes_what_it_reads() {
        let psx = sample();
        let bytes = psx.to_bytes().unwrap();
        let again = PsxFile::parse(&bytes).unwrap();
        assert_eq!(again, psx);
        assert_eq!(again.to_bytes().unwrap(), bytes);
    }

    #[test]
    fn bounds_follow_the_vertices() {
        let m = &sample().models[0];
        assert_eq!(m.bounds, [100, 0, 0, -50, 20, 0]);
    }

    #[test]
    fn face_lengths_are_written() {
        let bytes = sample().to_bytes().unwrap();
        let again = PsxFile::parse(&bytes).unwrap();
        // 16 header + 4 texture index + 8 uv; 16 header + 8 extra + 2 tail.
        assert_eq!(again.models[0].faces[0].tail, Vec::<u8>::new());
        assert_eq!(again.models[0].faces[1].tail, vec![9, 9]);
    }

    #[test]
    fn a_file_of_only_models_has_no_tables() {
        let mut psx = sample();
        psx.tags.clear();
        psx.has_terminator = false;
        psx.has_tables = false;
        let bytes = psx.to_bytes().unwrap();
        let again = PsxFile::parse(&bytes).unwrap();
        assert!(!again.has_terminator && !again.has_tables);
        assert_eq!(again.to_bytes().unwrap(), bytes);
    }

    #[test]
    fn damage_is_an_error_not_a_panic() {
        let bytes = sample().to_bytes().unwrap();
        for cut in [3, 12, 40, 60, bytes.len() / 2, bytes.len() - 3] {
            let _ = PsxFile::parse(&bytes[..cut]);
        }
        let mut huge = bytes.clone();
        huge[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(PsxFile::parse(&huge).is_err());
    }

    /// Every PSX file of a real install, read and written again, is the
    /// same. Runs when `PARKED_DATA_DIR` names the game's unpacked data folder
    /// (the one with `SKED1.PSX`).
    #[test]
    fn game_files_round_trip() {
        let Some(dir) = std::env::var_os("PARKED_DATA_DIR") else { return };
        let mut checked = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let is_psx = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("psx"));
            if !is_psx {
                continue;
            }
            let data = std::fs::read(&path).unwrap();
            let psx = PsxFile::parse(&data).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let out = psx.to_bytes().unwrap();
            assert!(out == data, "{} changed when written again", path.display());
            checked += 1;
        }
        assert!(checked > 0, "no .PSX files in PARKED_DATA_DIR");
        eprintln!("{checked} PSX files round-tripped");
    }

    /// A model added to a theme's piece library reads back after the game's
    /// own, which are unchanged. Runs with `PARKED_DATA_DIR`, like the above.
    #[test]
    fn a_model_added_to_a_piece_library_reads_back() {
        let Some(dir) = std::env::var_os("PARKED_DATA_DIR") else { return };
        let path = std::path::Path::new(&dir).join("SKED1.PSX");
        let data = std::fs::read(&path).unwrap();
        let before = crate::psx::PsxLibrary::parse(&data).unwrap();

        let mut psx = PsxFile::parse(&data).unwrap();
        let mut extra = sample().models.remove(0);
        // Untextured, so it needs no texture of the library.
        extra.faces.retain(|f| f.flags & face_flags::TEXTURED == 0);
        psx.models.push(extra);
        psx.model_names.push(0x0bad_cafe);
        let after = crate::psx::PsxLibrary::parse(&psx.to_bytes().unwrap()).unwrap();

        assert_eq!(after.models.len(), before.models.len() + 1);
        for (a, b) in after.models.iter().zip(&before.models) {
            assert_eq!((a.bbox, &a.vertices, &a.triangles), (b.bbox, &b.vertices, &b.triangles));
        }
        let added = after.models.last().unwrap();
        assert_eq!(added.bbox, [100, 0, 0, -50, 20, 0]);
        assert_eq!(added.vertices.len(), 4);
        assert_eq!(after.texture_names, before.texture_names);
    }
}
