//! Piece tables extracted from `THawk2.exe`.

use crate::pe::PeImage;
use crate::DataError;
use parked_prk::{EMPTY_REF, THEME_NAMES};

/// Virtual address of the piece record table in retail `THawk2.exe`.
pub const EXE_PIECE_RECORDS: u32 = 0x00528820;
/// Bytes per record in that table.
pub const EXE_RECORD_BYTES: u32 = 0x25;
/// Virtual address of the listed-pieces byte array.
pub const EXE_LISTED_PIECES: u32 = 0x0052a0c0;

/// Record for one park piece.
///
/// `ids[t]` is the piece's id in theme `t` — the model index in
/// `SKED<t+1>.PSX`. `kind` is the kind-flags byte (byte +0x24 of the record).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PieceRecord {
    /// Position in the record table.
    pub index: usize,
    /// Piece id in each of the four themes.
    pub ids: [u8; 4],
    pub name: String,
    pub kind: u8,
}

/// Interpreted sentinel for `EMPTY_REF` (0xff) packed into a u16.
pub const EMPTY: u16 = 0xffff;

#[derive(Debug, Clone)]
pub struct PieceTables {
    records: Vec<PieceRecord>,
    /// Position in the list -> theme-0 piece id (0xff: empty slot).
    listed: Vec<u8>,
}

impl PieceTables {
    /// Builds a table directly from a list of records and a list of theme-0
    /// IDs. Useful for tests and for callers that get the tables from a source
    /// other than a PE image.
    pub fn new(records: Vec<PieceRecord>, listed: Vec<u8>) -> Self {
        Self { records, listed }
    }

    pub fn records(&self) -> &[PieceRecord] {
        &self.records
    }

    pub fn listed(&self) -> &[u8] {
        &self.listed
    }

    pub fn from_pe(pe: &PeImage) -> Result<Self, DataError> {
        let mut records = Vec::new();
        let mut va = EXE_PIECE_RECORDS;
        loop {
            let raw = pe.read(va, EXE_RECORD_BYTES)?;
            if raw[0] == EMPTY_REF {
                break;
            }
            // Name is the 0x20-byte block at +4, null-terminated.
            let name_bytes = &raw[4..0x24];
            let name_end = name_bytes.iter().position(|&b| b == 0).unwrap_or(name_bytes.len());
            let name = String::from_utf8_lossy(&name_bytes[..name_end]).into_owned();
            records.push(PieceRecord {
                index: records.len(),
                ids: [raw[0], raw[1], raw[2], raw[3]],
                name,
                kind: raw[0x24],
            });
            va = va
                .checked_add(EXE_RECORD_BYTES)
                .ok_or(DataError::PieceRecordsNoEnd)?;
            if records.len() > 255 {
                return Err(DataError::PieceRecordsNoEnd);
            }
        }

        let mut listed = Vec::new();
        let mut va = EXE_LISTED_PIECES;
        loop {
            let value = pe.read_u8(va)?;
            if value == 0xfe {
                break;
            }
            listed.push(value);
            va = va.checked_add(1).ok_or(DataError::ListedPiecesNoEnd)?;
            if listed.len() > 255 {
                return Err(DataError::ListedPiecesNoEnd);
            }
        }

        if records.is_empty() || listed.is_empty() {
            return Err(DataError::EmptyPieceTables);
        }
        Ok(Self { records, listed })
    }

    pub fn from_exe(path: impl AsRef<std::path::Path>) -> Result<Self, DataError> {
        Self::from_pe(&PeImage::from_path(path)?)
    }

    /// The record whose id in `theme` is `piece_id`.
    pub fn find(&self, piece_id: u8, theme: u32) -> Option<&PieceRecord> {
        let t = theme as usize;
        self.records.iter().find(|r| (t < r.ids.len()) && r.ids[t] == piece_id)
    }

    /// Theme 0 id -> the given theme's piece id.
    pub fn theme_id(&self, theme0_id: u8, theme: u32) -> Result<u8, DataError> {
        let rec = self.find(theme0_id, 0).ok_or(DataError::NoThemeZeroId(theme0_id))?;
        let t = theme as usize;
        if t >= rec.ids.len() {
            return Err(DataError::NoPieceInTheme(theme0_id, theme));
        }
        Ok(rec.ids[t])
    }

    /// A cell's stored reference (listed-piece position) -> the theme's piece id.
    ///
    /// Returns [`EMPTY`] for 0xff or a listed slot that is itself 0xff.
    pub fn translate(&self, position: u8, theme: u32) -> Result<u16, DataError> {
        if position == EMPTY_REF {
            return Ok(EMPTY);
        }
        let idx = position as usize;
        let theme0_id = *self
            .listed
            .get(idx)
            .ok_or(DataError::ReferenceOutOfRange(position))?;
        if theme0_id == EMPTY_REF {
            return Ok(EMPTY);
        }
        Ok(self.theme_id(theme0_id, theme)? as u16)
    }

    /// The theme's piece id -> its position in the listed pieces (the value a
    /// `.prk` stores). Pass `EMPTY` for an empty slot.
    pub fn list_position(&self, piece_id: u16, theme: u32) -> Result<u8, DataError> {
        if piece_id == EMPTY {
            return Ok(EMPTY_REF);
        }
        let pid = piece_id as u8;
        let rec = self
            .find(pid, theme)
            .ok_or(DataError::NoPieceInTheme(pid, theme))?;
        let wanted = rec.ids[0];
        self.listed
            .iter()
            .position(|&v| v == wanted)
            .map(|p| p as u8)
            .ok_or_else(|| DataError::PieceNotListed(rec.name.clone()))
    }

    /// Kind flags for a piece. Pieces absent from the record table get the
    /// same `3` fallback the Python code returns.
    pub fn kind(&self, piece_id: u8, theme: u32) -> u8 {
        self.find(piece_id, theme).map(|r| r.kind).unwrap_or(3)
    }

    pub fn name(&self, piece_id: u8, theme: u32) -> String {
        self.find(piece_id, theme)
            .map(|r| r.name.clone())
            .unwrap_or_else(|| format!("piece_{piece_id}"))
    }
}

/// Theme name by index (0..4).
pub fn theme_name(theme: u32) -> Option<&'static str> {
    THEME_NAMES.get(theme as usize).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pe::test_support::PeBuilder;

    /// Build a synthetic `THawk2.exe` section containing both tables.
    fn synthetic_exe(records: &[PieceRecord], listed: &[u8]) -> PeImage {
        const BASE: u32 = 0x00400000;
        const SECTION_VA: u32 = 0x00500000;

        // The two tables live at different VAs; back a section wide enough to
        // cover from EXE_PIECE_RECORDS through the end of EXE_LISTED_PIECES.
        let section_start = SECTION_VA;
        let section_end = EXE_LISTED_PIECES + listed.len() as u32 + 1;
        let size = (section_end - section_start) as usize;
        let mut section = vec![0u8; size];

        // Records block.
        let rec_off = (EXE_PIECE_RECORDS - section_start) as usize;
        for (i, r) in records.iter().enumerate() {
            let base = rec_off + i * EXE_RECORD_BYTES as usize;
            section[base..base + 4].copy_from_slice(&r.ids);
            let name_bytes = r.name.as_bytes();
            let name_slot = &mut section[base + 4..base + 0x24];
            let n = name_bytes.len().min(name_slot.len() - 1);
            name_slot[..n].copy_from_slice(&name_bytes[..n]);
            section[base + 0x24] = r.kind;
        }
        // End marker: first byte 0xff
        section[rec_off + records.len() * EXE_RECORD_BYTES as usize] = EMPTY_REF;

        // Listed pieces.
        let list_off = (EXE_LISTED_PIECES - section_start) as usize;
        section[list_off..list_off + listed.len()].copy_from_slice(listed);
        section[list_off + listed.len()] = 0xfe;

        // Make the section span from the records VA so the PE loader can map it.
        let bytes = PeBuilder {
            image_base: BASE,
            section_va: section_start,
            section,
        }
        .build();
        PeImage::from_bytes(bytes).unwrap()
    }

    fn sample_records() -> Vec<PieceRecord> {
        vec![
            PieceRecord { index: 0, ids: [0x10, 0x20, 0x30, 0x40], name: "flat".into(), kind: 0x10 },
            PieceRecord { index: 1, ids: [0x11, 0x21, 0x31, 0x41], name: "rail".into(), kind: 0x02 },
            PieceRecord { index: 2, ids: [0x15, 0x25, 0x35, 0x45], name: "fill0".into(), kind: 0x10 },
        ]
    }

    #[test]
    fn parses_records_and_listed() {
        let records = sample_records();
        let listed = vec![0x10u8, 0x11, 0x15, EMPTY_REF];
        let pe = synthetic_exe(&records, &listed);
        let tables = PieceTables::from_pe(&pe).unwrap();
        assert_eq!(tables.records().len(), records.len());
        assert_eq!(tables.records()[1].name, "rail");
        assert_eq!(tables.records()[0].kind, 0x10);
        assert_eq!(tables.listed(), listed.as_slice());
    }

    #[test]
    fn translate_and_list_position_are_inverses() {
        let records = sample_records();
        let listed = vec![0x10u8, 0x11, 0x15];
        let pe = synthetic_exe(&records, &listed);
        let tables = PieceTables::from_pe(&pe).unwrap();

        // theme 2's piece id for list position 1 should be records[1].ids[2] = 0x31.
        assert_eq!(tables.translate(1, 2).unwrap(), 0x31);
        assert_eq!(tables.list_position(0x31, 2).unwrap(), 1);

        // EMPTY round-trips.
        assert_eq!(tables.translate(EMPTY_REF, 0).unwrap(), EMPTY);
        assert_eq!(tables.list_position(EMPTY, 0).unwrap(), EMPTY_REF);
    }

    #[test]
    fn translate_rejects_out_of_range() {
        let pe = synthetic_exe(&sample_records(), &[0x10]);
        let tables = PieceTables::from_pe(&pe).unwrap();
        assert!(matches!(
            tables.translate(5, 0),
            Err(DataError::ReferenceOutOfRange(5))
        ));
    }

    #[test]
    fn empty_listed_slot_is_empty() {
        let records = sample_records();
        let listed = vec![EMPTY_REF, 0x10];
        let pe = synthetic_exe(&records, &listed);
        let tables = PieceTables::from_pe(&pe).unwrap();
        assert_eq!(tables.translate(0, 0).unwrap(), EMPTY);
        assert_eq!(tables.translate(1, 0).unwrap(), 0x10);
    }

    #[test]
    fn kind_falls_back_to_three() {
        let pe = synthetic_exe(&sample_records(), &[0x10]);
        let tables = PieceTables::from_pe(&pe).unwrap();
        // 0xab is not in any theme; should yield the 3 fallback.
        assert_eq!(tables.kind(0xab, 0), 3);
    }
}
