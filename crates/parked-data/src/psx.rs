//! Reads piece geometry from a THPS2 `SKED<n>.PSX` library.
//!
//! Ported from `read_meshes_thps2` in `io_thps_scene/import_thps2.py`. The
//! reader keeps vertices in raw game units (y points down); the renderer is
//! responsible for the axis flip.

use crate::DataError;

const PSX_MAGIC: [u8; 4] = [0x04, 0x00, 0x02, 0x00];
const OBJECT_STRIDE: usize = 36;
const MESH_HEADER_BBOX_OFFSET: usize = 12;
const MESH_HEADER_SIZE: usize = 28;
const VERTEX_SIZE: usize = 8;
const PLANE_SIZE: usize = 8;

// Face-flag bits (from `io_thps_scene/constants.py`).
const FACEFLAGS_TEXTURED: u16 = 0x0001;
const FACEFLAGS_TEXTURED_BAD: u16 = 0x0002;
const FACEFLAGS_TEXTURED_ANY: u16 = FACEFLAGS_TEXTURED | FACEFLAGS_TEXTURED_BAD;
const FACEFLAGS_TRIANGLE: u16 = 0x0010;
const FACEFLAGS_INVISIBLE: u16 = 0x0080;
const FACEFLAGS_GOURAUD: u16 = 0x0800;

/// Model bounding box in game units: `(xmax, xmin, ymax, ymin, zmax, zmin)`.
pub type Bbox = [i16; 6];

/// One piece's geometry.
///
/// Vertices are raw game units with y pointing down. Triangles are indices
/// into `vertices`. Face winding follows the Python's triangulation of the
/// original quads and tris.
#[derive(Debug, Clone)]
pub struct PsxModel {
    pub bbox: Bbox,
    pub vertices: Vec<[i16; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// The visible faces, with their texturing and shading.
    pub faces: Vec<PsxFace>,
    /// The faces flagged invisible: not drawn in play, but some pieces are
    /// made only of them (the start points), and the park editor shows them.
    pub hidden_faces: Vec<PsxFace>,
}

/// One visible face, triangulated the same way as [`PsxModel::triangles`].
#[derive(Debug, Clone)]
pub struct PsxFace {
    /// Triangles as corner numbers (0..4) of the face.
    pub triangles: Vec<[usize; 3]>,
    /// Vertex index of each corner (the fourth is unused on a triangle face).
    pub vertices: [u32; 4],
    /// Texture of the face: an index into [`PsxLibrary::texture_names`], and
    /// each corner's texel coordinates. `None` for an untextured face.
    pub texture: Option<(u32, [[u8; 2]; 4])>,
    /// Each corner's colour, RGB, where 128 leaves the texture unchanged.
    pub colors: [[u8; 3]; 4],
}

#[derive(Debug, Clone)]
pub struct PsxLibrary {
    pub models: Vec<PsxModel>,
    /// Name checksums of the textures the faces use; a face's texture index
    /// picks one. Look the checksum up in a [`crate::texlib::TextureLibrary`].
    pub texture_names: Vec<u32>,
}

/// What follows the tagged chunks of a PSX file.
pub(crate) struct PsxTail {
    /// RGBA entries of the `RGBs` chunk (Gouraud face colours), if any.
    pub palette: Vec<[u8; 4]>,
    pub texture_names: Vec<u32>,
    /// Offset just after the texture names.
    pub end: usize,
}

/// Walk the tagged chunks at `ptr_meta`, skip the mesh names and read the
/// texture-name list. Shared by model and texture-library files.
pub(crate) fn read_tail(data: &[u8]) -> Result<PsxTail, DataError> {
    if data.len() < 12 || data[..4] != PSX_MAGIC {
        return Err(DataError::NotPsx);
    }
    let ptr_meta = u32_at(data, 4)? as usize;
    let obj_count = u32_at(data, 8)? as usize;
    let mesh_count = u32_at(data, 12 + obj_count * OBJECT_STRIDE)? as usize;

    let mut palette = Vec::new();
    let mut cursor = ptr_meta;
    for _ in 0..=16 {
        let magic = data.get(cursor..cursor + 4).ok_or(DataError::PsxTruncated)?;
        if magic == [0xff; 4] {
            cursor += 4;
            break;
        }
        let len = u32_at(data, cursor + 4)? as usize;
        let body = data.get(cursor + 8..cursor + 8 + len).ok_or(DataError::PsxTruncated)?;
        if magic == b"RGBs" {
            palette = body.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
        }
        cursor += 8 + len;
    }
    cursor += 4 * mesh_count;
    let tex_count = u32_at(data, cursor)? as usize;
    cursor += 4;
    let mut texture_names = Vec::with_capacity(tex_count);
    for i in 0..tex_count {
        texture_names.push(u32_at(data, cursor + 4 * i)?);
    }
    cursor += 4 * tex_count;
    Ok(PsxTail { palette, texture_names, end: cursor })
}

fn u16_at(data: &[u8], off: usize) -> Result<u16, DataError> {
    data.get(off..off + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or(DataError::PsxTruncated)
}

fn u32_at(data: &[u8], off: usize) -> Result<u32, DataError> {
    data.get(off..off + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or(DataError::PsxTruncated)
}

fn i16_at(data: &[u8], off: usize) -> Result<i16, DataError> {
    data.get(off..off + 2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .ok_or(DataError::PsxTruncated)
}

/// The bounding box of every model in a `.PSX` file, in model (= piece id) order.
pub fn read_psx_model_bboxes(data: &[u8]) -> Result<Vec<Bbox>, DataError> {
    if data.len() < 12 || data[..4] != PSX_MAGIC {
        return Err(DataError::NotPsx);
    }
    let obj_count = u32_at(data, 8)? as usize;
    let offset = 12 + obj_count * OBJECT_STRIDE;
    let mdl_count = u32_at(data, offset)? as usize;
    let mut out = Vec::with_capacity(mdl_count);
    for i in 0..mdl_count {
        let ptr = u32_at(data, offset + 4 + 4 * i)? as usize;
        let mut bbox = [0i16; 6];
        for (k, slot) in bbox.iter_mut().enumerate() {
            *slot = i16_at(data, ptr + MESH_HEADER_BBOX_OFFSET + 2 * k)?;
        }
        out.push(bbox);
    }
    Ok(out)
}

pub fn read_psx_model_bboxes_from_path(
    path: impl AsRef<std::path::Path>,
) -> Result<Vec<Bbox>, DataError> {
    let data = std::fs::read(path)?;
    read_psx_model_bboxes(&data)
}

impl PsxLibrary {
    pub fn parse(data: &[u8]) -> Result<Self, DataError> {
        if data.len() < 12 || data[..4] != PSX_MAGIC {
            return Err(DataError::NotPsx);
        }
        let obj_count = u32_at(data, 8)? as usize;
        let table_off = 12 + obj_count * OBJECT_STRIDE;
        let mdl_count = u32_at(data, table_off)? as usize;
        // Older or hand-made files may lack the tail; textures are optional.
        let tail = read_tail(data).ok();
        let palette = tail.as_ref().map(|t| t.palette.as_slice()).unwrap_or(&[]);
        let mut models = Vec::with_capacity(mdl_count);
        for i in 0..mdl_count {
            let ptr = u32_at(data, table_off + 4 + 4 * i)? as usize;
            models.push(parse_model(data, ptr, palette)?);
        }
        let texture_names = tail.map(|t| t.texture_names).unwrap_or_default();
        Ok(Self { models, texture_names })
    }

    pub fn from_path(path: impl AsRef<std::path::Path>) -> Result<Self, DataError> {
        Self::parse(&std::fs::read(path)?)
    }
}

fn parse_model(data: &[u8], ptr: usize, palette: &[[u8; 4]]) -> Result<PsxModel, DataError> {
    if data.len() < ptr + MESH_HEADER_SIZE {
        return Err(DataError::PsxTruncated);
    }
    let vertex_count = u16_at(data, ptr + 2)? as usize;
    let plane_count = u16_at(data, ptr + 4)? as usize;
    let face_count = u16_at(data, ptr + 6)? as usize;
    let mut bbox = [0i16; 6];
    for (k, slot) in bbox.iter_mut().enumerate() {
        *slot = i16_at(data, ptr + MESH_HEADER_BBOX_OFFSET + 2 * k)?;
    }

    let vertices_off = ptr + MESH_HEADER_SIZE;
    let planes_off = vertices_off + vertex_count * VERTEX_SIZE;
    let faces_off = planes_off + plane_count * PLANE_SIZE;

    let mut vertices = Vec::with_capacity(vertex_count);
    for i in 0..vertex_count {
        let base = vertices_off + i * VERTEX_SIZE;
        vertices.push([i16_at(data, base)?, i16_at(data, base + 2)?, i16_at(data, base + 4)?]);
    }

    let mut triangles = Vec::new();
    let mut faces = Vec::new();
    let mut hidden_faces = Vec::new();
    let mut cursor = faces_off;
    for _ in 0..face_count {
        if data.len() < cursor + 4 {
            return Err(DataError::PsxTruncated);
        }
        let face_flags = u16_at(data, cursor)?;
        let face_length = u16_at(data, cursor + 2)? as usize;
        let face_start = cursor;

        // Four vertex indices (bytes in THPS2), then four shade bytes, u16
        // plane index, u16 collision flags.
        let v0 = *data.get(cursor + 4).ok_or(DataError::PsxTruncated)? as usize;
        let v1 = *data.get(cursor + 5).ok_or(DataError::PsxTruncated)? as usize;
        let v2 = *data.get(cursor + 6).ok_or(DataError::PsxTruncated)? as usize;
        let v3 = *data.get(cursor + 7).ok_or(DataError::PsxTruncated)? as usize;
        let mut used = 16; // header 4 + indices 4 + shade 4 + plane 2 + flags 2
        let shade = data.get(cursor + 8..cursor + 12).ok_or(DataError::PsxTruncated)?;

        let mut texture = None;
        if face_flags & FACEFLAGS_TEXTURED_ANY != 0 {
            used += 4 + 8; // tex_index u32 + 4 pairs of u8 uvs
            let tex_index = u32_at(data, cursor + 16)?;
            let uv = data.get(cursor + 20..cursor + 28).ok_or(DataError::PsxTruncated)?;
            texture = Some((
                tex_index,
                [[uv[0], uv[1]], [uv[2], uv[3]], [uv[4], uv[5]], [uv[6], uv[7]]],
            ));
        }

        // Gouraud faces pick a palette colour per corner; flat faces carry
        // one RGB colour in the shade bytes.
        let colors: [[u8; 3]; 4] = if face_flags & FACEFLAGS_GOURAUD != 0 && !palette.is_empty() {
            std::array::from_fn(|c| {
                let p = palette.get(shade[c] as usize).copied().unwrap_or([128, 128, 128, 0]);
                [p[0], p[1], p[2]]
            })
        } else {
            [[shade[0], shade[1], shade[2]]; 4]
        };

        let visible = face_flags & FACEFLAGS_INVISIBLE == 0;
        let is_quad = face_flags & FACEFLAGS_TRIANGLE == 0;
        if v0 < vertex_count
            && v1 < vertex_count
            && v2 < vertex_count
            && (!is_quad || v3 < vertex_count)
        {
            // Match the Python's winding: quad corners (2, 3, 1, 0), triangle
            // corners (2, 1, 0). As a polygon the quad becomes two triangles
            // (2, 3, 1) and (2, 1, 0).
            let corners: Vec<[usize; 3]> =
                if is_quad { vec![[2, 3, 1], [2, 1, 0]] } else { vec![[2, 1, 0]] };
            let vertices = [v0 as u32, v1 as u32, v2 as u32, v3 as u32];
            if visible {
                for t in &corners {
                    triangles.push([vertices[t[0]], vertices[t[1]], vertices[t[2]]]);
                }
                faces.push(PsxFace { triangles: corners, vertices, texture, colors });
            } else {
                hidden_faces.push(PsxFace { triangles: corners, vertices, texture, colors });
            }
        }

        // Advance by the stored face length; if the file reports less than
        // the required minimum, step by at least `used` to avoid infinite
        // loops on malformed input.
        let advance = face_length.max(used);
        cursor = face_start.checked_add(advance).ok_or(DataError::PsxTruncated)?;
        if cursor > data.len() {
            return Err(DataError::PsxTruncated);
        }
    }

    // Planes-array existence confirms the mesh is well-formed; we don't need
    // the normals themselves yet.
    let _ = plane_count;

    Ok(PsxModel { bbox, vertices, triangles, faces, hidden_faces })
}

#[cfg(test)]
mod tests {
    use super::*;

    type ModelSpec = (Bbox, Vec<[i16; 3]>, Vec<(u16, [u8; 4])>);

    /// Build a tiny PSX blob: `obj_count = 0`, then a model table whose entries
    /// point at the trailing model block.
    fn synthetic_psx(bboxes_and_meshes: &[ModelSpec]) -> Vec<u8> {
        let obj_count: u32 = 0;
        let mdl_count = bboxes_and_meshes.len() as u32;
        let table_off = 12 + obj_count as usize * OBJECT_STRIDE;
        let pointers_end = table_off + 4 + 4 * bboxes_and_meshes.len();
        let model_block_start = pointers_end;

        // Pre-compute model sizes (no faces at first — we'll add them).
        let mut model_sizes = Vec::new();
        for (_, verts, faces) in bboxes_and_meshes {
            let mut size = MESH_HEADER_SIZE + verts.len() * VERTEX_SIZE;
            // No planes (plane_count = 0) → skip that block.
            size += faces.len() * 16; // minimum face size (untextured)
            model_sizes.push(size);
        }

        let mut data = Vec::new();
        data.extend_from_slice(&PSX_MAGIC);
        data.extend_from_slice(&[0u8; 4]); // ptr_meta (unused by reader)
        data.extend_from_slice(&obj_count.to_le_bytes());
        data.extend_from_slice(&mdl_count.to_le_bytes());
        // Pointers.
        let mut offset = model_block_start;
        for size in &model_sizes {
            data.extend_from_slice(&(offset as u32).to_le_bytes());
            offset += size;
        }
        // Models.
        for ((bbox, verts, faces), _size) in bboxes_and_meshes.iter().zip(&model_sizes) {
            // Header.
            data.extend_from_slice(&0u16.to_le_bytes()); // unk1
            data.extend_from_slice(&(verts.len() as u16).to_le_bytes()); // vertex_count
            data.extend_from_slice(&0u16.to_le_bytes()); // plane_count
            data.extend_from_slice(&(faces.len() as u16).to_le_bytes()); // face_count
            data.extend_from_slice(&0u32.to_le_bytes()); // gunkl1
            for v in bbox {
                data.extend_from_slice(&v.to_le_bytes());
            }
            data.extend_from_slice(&0u32.to_le_bytes()); // gunkl2
            // Vertices (3× i16 position + 1× i16 padding = 8 bytes).
            for v in verts {
                for c in v {
                    data.extend_from_slice(&c.to_le_bytes());
                }
                data.extend_from_slice(&0u16.to_le_bytes());
            }
            // Faces: untextured minimum-length records.
            for (flags, indices) in faces {
                data.extend_from_slice(&flags.to_le_bytes()); // face_flags
                data.extend_from_slice(&16u16.to_le_bytes()); // face_length
                data.extend_from_slice(indices); // 4 vertex indices
                data.extend_from_slice(&[0, 0, 0, 0]); // shade
                data.extend_from_slice(&0u16.to_le_bytes()); // plane_index
                data.extend_from_slice(&0u16.to_le_bytes()); // col_flags
            }
        }
        data
    }

    #[test]
    fn parses_one_quad_as_two_triangles() {
        let verts = vec![[0, 0, 0], [10, 0, 0], [10, 0, 10], [0, 0, 10]];
        let faces = vec![(0u16, [0, 1, 2, 3])]; // flags = 0 -> quad
        let bbox = [10, 0, 0, 0, 10, 0];
        let data = synthetic_psx(&[(bbox, verts, faces)]);
        let lib = PsxLibrary::parse(&data).unwrap();
        assert_eq!(lib.models.len(), 1);
        let m = &lib.models[0];
        assert_eq!(m.vertices.len(), 4);
        assert_eq!(m.triangles.len(), 2);
        assert_eq!(m.bbox, bbox);
    }

    #[test]
    fn triangle_face_emits_single_triangle() {
        let verts = vec![[0, 0, 0], [10, 0, 0], [10, 0, 10], [0, 0, 10]];
        let faces = vec![(FACEFLAGS_TRIANGLE, [0, 1, 2, 0])];
        let data = synthetic_psx(&[([0; 6], verts, faces)]);
        let lib = PsxLibrary::parse(&data).unwrap();
        assert_eq!(lib.models[0].triangles.len(), 1);
    }

    #[test]
    fn invisible_face_is_kept_apart() {
        let verts = vec![[0, 0, 0], [10, 0, 0], [10, 0, 10], [0, 0, 10]];
        let faces = vec![(FACEFLAGS_INVISIBLE, [0, 1, 2, 3])]; // quad + invisible
        let data = synthetic_psx(&[([0; 6], verts, faces)]);
        let lib = PsxLibrary::parse(&data).unwrap();
        let model = &lib.models[0];
        // Not drawn in play, nor collided with...
        assert!(model.triangles.is_empty());
        assert!(model.faces.is_empty());
        // ...but kept for the editor, as a quad.
        assert_eq!(model.hidden_faces.len(), 1);
        assert_eq!(model.hidden_faces[0].triangles.len(), 2);
    }

    #[test]
    fn bbox_reader_still_works() {
        let data = synthetic_psx(&[([10, -10, 20, -20, 30, -30], vec![], vec![])]);
        let got = read_psx_model_bboxes(&data).unwrap();
        assert_eq!(got, vec![[10, -10, 20, -20, 30, -30]]);
    }
}
