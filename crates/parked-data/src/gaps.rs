//! The gap types and point values the park editor offers, read from
//! `THawk2.exe` (the tables behind the editor's gap menus; see
//! `THPSource2-Linux/src/runtime/level_editor_object.cpp`).

use crate::pe::PeImage;
use crate::DataError;

/// The four gap type numbers (the marker a used gap record carries).
pub const EXE_GAP_TYPES: u32 = 0x005286fc;
/// Pointers to the four type names ("Air gap", ...).
pub const EXE_GAP_TYPE_NAMES: u32 = 0x0052e8a0;
/// The 16 point values a gap can be worth; a gap stores the index.
pub const EXE_GAP_POINTS: u32 = 0x005286bc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapTables {
    /// `(type number, name)` of each gap type, in menu order.
    pub types: Vec<(u8, String)>,
    pub points: Vec<u32>,
}

fn u32_at(pe: &PeImage, va: u32) -> Result<u32, DataError> {
    let b = pe.read(va, 4)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn cstring_at(pe: &PeImage, va: u32) -> Result<String, DataError> {
    let mut bytes = Vec::new();
    for k in 0..64 {
        let b = pe.read_u8(va + k)?;
        if b == 0 {
            break;
        }
        bytes.push(b);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

impl GapTables {
    pub fn from_pe(pe: &PeImage) -> Result<Self, DataError> {
        let mut types = Vec::with_capacity(4);
        for k in 0..4 {
            let number = u32_at(pe, EXE_GAP_TYPES + 4 * k)? as u8;
            let name = cstring_at(pe, u32_at(pe, EXE_GAP_TYPE_NAMES + 4 * k)?)?;
            types.push((number, name));
        }
        let points = (0..16).map(|k| u32_at(pe, EXE_GAP_POINTS + 4 * k)).collect::<Result<_, _>>()?;
        Ok(Self { types, points })
    }

    pub fn from_exe(path: impl AsRef<std::path::Path>) -> Result<Self, DataError> {
        Self::from_pe(&PeImage::from_path(path)?)
    }

    /// The name of a gap type number, if it is one of the four.
    pub fn type_name(&self, number: u8) -> Option<&str> {
        self.types.iter().find(|t| t.0 == number).map(|t| t.1.as_str())
    }
}
