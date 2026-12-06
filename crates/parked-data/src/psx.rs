//! Reads piece bounding boxes from a THPS2 `SKED<n>.PSX` library.

use crate::DataError;

const PSX_MAGIC: [u8; 4] = [0x04, 0x00, 0x02, 0x00];
const OBJECT_STRIDE: usize = 36;
const MODEL_HEADER_BBOX_OFFSET: usize = 12;

/// Model bounding box in game units: `(xmax, xmin, ymax, ymin, zmax, zmin)`.
pub type Bbox = [i16; 6];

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
            *slot = i16_at(data, ptr + MODEL_HEADER_BBOX_OFFSET + 2 * k)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a tiny PSX blob with two models whose bounding boxes we choose.
    fn synthetic_psx(bboxes: &[Bbox]) -> Vec<u8> {
        let obj_count: u32 = 0;
        let mdl_count = bboxes.len() as u32;
        // Model data lives after the pointer table. Each "model" is just a
        // 12-byte header followed by 12 bytes of bbox.
        let table_off = 12 + obj_count as usize * OBJECT_STRIDE;
        let pointers_end = table_off + 4 + 4 * bboxes.len();
        let model_block_start = pointers_end;
        let model_size = MODEL_HEADER_BBOX_OFFSET + 12;

        let mut data = Vec::with_capacity(model_block_start + model_size * bboxes.len());
        data.extend_from_slice(&PSX_MAGIC);
        data.extend_from_slice(&[0u8; 4]); // 4 skipped bytes before obj_count
        data.extend_from_slice(&obj_count.to_le_bytes());
        data.extend_from_slice(&mdl_count.to_le_bytes());
        for i in 0..bboxes.len() {
            let ptr = (model_block_start + i * model_size) as u32;
            data.extend_from_slice(&ptr.to_le_bytes());
        }
        for bbox in bboxes {
            data.extend_from_slice(&[0u8; MODEL_HEADER_BBOX_OFFSET]);
            for v in bbox {
                data.extend_from_slice(&v.to_le_bytes());
            }
        }
        data
    }

    #[test]
    fn reads_expected_bboxes() {
        let bboxes: Vec<Bbox> = vec![
            [100, -100, 50, -50, 200, -200],
            [10, -10, 20, -20, 30, -30],
        ];
        let data = synthetic_psx(&bboxes);
        let got = read_psx_model_bboxes(&data).unwrap();
        assert_eq!(got, bboxes);
    }

    #[test]
    fn rejects_bad_magic() {
        let mut data = synthetic_psx(&[[0; 6]]);
        data[0] = 0xff;
        assert!(matches!(
            read_psx_model_bboxes(&data),
            Err(DataError::NotPsx)
        ));
    }

    #[test]
    fn rejects_truncation() {
        let data = synthetic_psx(&[[0; 6]]);
        assert!(matches!(
            read_psx_model_bboxes(&data[..20]),
            Err(DataError::PsxTruncated) | Err(DataError::NotPsx)
        ));
    }
}
