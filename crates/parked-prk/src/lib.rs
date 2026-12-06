//! THPS2 `.prk` (custom park) file format.
//!
//! Faithful port of `io_thps_scene/thps2_park.py`'s `Park` reader/writer. Layout
//! and piece-table resolution live in sibling crates (`parked-data`,
//! `parked-core`); this crate is the on-disk model only.
//!
//! The layout follows the decompiled game in `THPSource2-Linux/src/runtime/
//! level_gen_prk.cpp` and friends.

use thiserror::Error;

/// Current `.prk` magic word.
pub const PRK_MAGIC: u32 = 0x4e25;
/// Older `.prk` magic word — the game converts items when it loads one.
pub const PRK_MAGIC_OLD: u32 = 0x4e24;

pub const THEME_NAMES: [&str; 4] = ["Power Plant", "Industrial", "Outdoor", "School"];

/// One cell, in game units.
pub const CELL_SIZE: i32 = 0x154;
/// One layer, in game units.
pub const LAYER_HEIGHT: i32 = 0xaa;
pub const NUM_LAYERS: usize = 5;
pub const NUM_ITEMS: usize = 10;
pub const ITEM_BYTES: usize = 0x24;
pub const TRAILING_BYTES: usize = 0x40;
/// The game's allocator fill byte, also the unused cell byte and file padding.
pub const FILL_BYTE: u8 = 0x33;
/// Unused cell reference (position in the listed pieces).
pub const EMPTY_REF: u8 = 0xff;
/// Item marker for a free record.
pub const ITEM_FREE: u8 = 0x80;
/// Item marker for a disabled record.
pub const ITEM_DISABLED: u8 = 0x81;

const HEADER_BYTES: usize = 12;
const CELL_BYTES: usize = 8;
const FILE_PAD_ALIGN: usize = 0x80;

/// Park version -> (width, depth) in cells.
pub fn park_size(version: u32) -> Option<(u32, u32)> {
    match version {
        0 => Some((16, 16)),
        1 => Some((24, 24)),
        2 => Some((30, 30)),
        3 => Some((30, 18)),
        4 => Some((60, 6)),
        _ => None,
    }
}

#[derive(Debug, Error)]
pub enum ParkError {
    #[error("Park file is too short")]
    TooShort,
    #[error("Not a THPS2 park file (magic 0x{0:x})")]
    BadMagic(u32),
    #[error("Unknown park theme {0}")]
    UnknownTheme(u32),
    #[error("Unsupported park version {0}")]
    UnsupportedVersion(u32),
    #[error("Park file is truncated")]
    Truncated,
    #[error("Park has {got} cells, expected {expected}")]
    CellCount { got: usize, expected: usize },
}

/// One cell of a park's grid.
///
/// `refs[k]` is either [`EMPTY_REF`] or a position in the piece-table's
/// "listed pieces"; `rotations[k]` is 0..3 quarter turns; `layers` is 0..7 and
/// gives how many layers the cell's stack occupies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParkCell {
    pub refs: [u8; NUM_LAYERS],
    pub rotations: [u8; NUM_LAYERS],
    pub layers: u8,
}

impl ParkCell {
    pub const EMPTY: Self = Self {
        refs: [EMPTY_REF; NUM_LAYERS],
        rotations: [0; NUM_LAYERS],
        layers: 1,
    };
}

/// A raw item record. The format is interpreted by helpers below; the editor
/// keeps unused records untouched, so we store them as bytes.
pub type ItemRecord = [u8; ITEM_BYTES];

#[derive(Debug, Clone)]
pub struct Park {
    pub magic: u32,
    pub version: u32,
    pub theme: u32,
    /// Row-major: index = `z * width + x`.
    pub cells: Vec<ParkCell>,
    pub items: [ItemRecord; NUM_ITEMS],
    pub trailing: [u8; TRAILING_BYTES],
    /// Bytes after the content. [`Park::to_bytes`] regenerates these if empty.
    pub padding: Vec<u8>,
}

impl Park {
    pub fn size(&self) -> Result<(u32, u32), ParkError> {
        park_size(self.version).ok_or(ParkError::UnsupportedVersion(self.version))
    }

    pub fn cell(&self, x: u32, z: u32) -> Result<&ParkCell, ParkError> {
        let (w, _) = self.size()?;
        Ok(&self.cells[(z * w + x) as usize])
    }

    /// An empty park, as the park editor starts one.
    pub fn new_empty(version: u32, theme: u32) -> Result<Self, ParkError> {
        if theme as usize >= THEME_NAMES.len() {
            return Err(ParkError::UnknownTheme(theme));
        }
        let (w, d) = park_size(version).ok_or(ParkError::UnsupportedVersion(version))?;
        let cells = vec![ParkCell::EMPTY; (w * d) as usize];
        let items = core::array::from_fn(blank_item);
        let mut trailing = [0u8; TRAILING_BYTES];
        // The reference writes `b"AAA" + b"\0" * 5` repeated across the table.
        for chunk in trailing.chunks_mut(8) {
            if chunk.len() >= 3 {
                chunk[..3].copy_from_slice(b"AAA");
            }
        }
        Ok(Self {
            magic: PRK_MAGIC,
            version,
            theme,
            cells,
            items,
            trailing,
            padding: Vec::new(),
        })
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self, ParkError> {
        if data.len() < HEADER_BYTES {
            return Err(ParkError::TooShort);
        }
        let magic = u32::from_le_bytes(data[0..4].try_into().unwrap());
        let version = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let theme = u32::from_le_bytes(data[8..12].try_into().unwrap());
        if magic != PRK_MAGIC && magic != PRK_MAGIC_OLD {
            return Err(ParkError::BadMagic(magic));
        }
        if theme as usize >= THEME_NAMES.len() {
            return Err(ParkError::UnknownTheme(theme));
        }
        let (w, d) = park_size(version).ok_or(ParkError::UnsupportedVersion(version))?;
        let cell_count = (w * d) as usize;
        let body_bytes = cell_count * CELL_BYTES + NUM_ITEMS * ITEM_BYTES + TRAILING_BYTES;
        let end = HEADER_BYTES + body_bytes;
        if data.len() < end {
            return Err(ParkError::Truncated);
        }

        let mut offset = HEADER_BYTES;
        let mut cells = Vec::with_capacity(cell_count);
        for _ in 0..cell_count {
            let refs: [u8; NUM_LAYERS] = data[offset..offset + NUM_LAYERS].try_into().unwrap();
            // byte +5 is FILL_BYTE, ignored on read
            let packed = u16::from_le_bytes([data[offset + 6], data[offset + 7]]);
            let layers = (packed & 0b111) as u8;
            let mut rot_bits = packed >> 3;
            let mut rotations = [0u8; NUM_LAYERS];
            for slot in &mut rotations {
                *slot = (rot_bits & 0b11) as u8;
                rot_bits >>= 2;
            }
            cells.push(ParkCell { refs, rotations, layers });
            offset += CELL_BYTES;
        }

        let mut items = [[0u8; ITEM_BYTES]; NUM_ITEMS];
        for item in &mut items {
            item.copy_from_slice(&data[offset..offset + ITEM_BYTES]);
            offset += ITEM_BYTES;
        }

        let mut trailing = [0u8; TRAILING_BYTES];
        trailing.copy_from_slice(&data[offset..offset + TRAILING_BYTES]);
        offset += TRAILING_BYTES;

        let padding = data[offset..].to_vec();
        Ok(Self { magic, version, theme, cells, items, trailing, padding })
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, ParkError> {
        let (w, d) = self.size()?;
        let expected = (w * d) as usize;
        if self.cells.len() != expected {
            return Err(ParkError::CellCount { got: self.cells.len(), expected });
        }

        let mut out = Vec::with_capacity(
            HEADER_BYTES
                + expected * CELL_BYTES
                + NUM_ITEMS * ITEM_BYTES
                + TRAILING_BYTES
                + FILE_PAD_ALIGN,
        );
        out.extend_from_slice(&self.magic.to_le_bytes());
        out.extend_from_slice(&self.version.to_le_bytes());
        out.extend_from_slice(&self.theme.to_le_bytes());

        for cell in &self.cells {
            let mut rot_bits: u16 = 0;
            for (k, rotation) in cell.rotations.iter().enumerate().take(NUM_LAYERS) {
                rot_bits |= ((rotation & 0b11) as u16) << (2 * k);
            }
            let packed = (rot_bits << 3) | ((cell.layers & 0b111) as u16);
            out.extend_from_slice(&cell.refs);
            out.push(FILL_BYTE);
            out.extend_from_slice(&packed.to_le_bytes());
        }
        for item in &self.items {
            out.extend_from_slice(item);
        }
        out.extend_from_slice(&self.trailing);

        let content = out.len();
        if !self.padding.is_empty() {
            out.extend_from_slice(&self.padding);
        } else {
            let aligned = (content + FILE_PAD_ALIGN - 1) & !(FILE_PAD_ALIGN - 1);
            out.resize(aligned, FILL_BYTE);
        }
        Ok(out)
    }

    /// Converts an older-magic (0x4e24) park's item records to the current
    /// layout, as the game does when it loads one and saves it again.
    pub fn upgrade(&mut self) {
        if self.magic == PRK_MAGIC {
            return;
        }
        for item in &mut self.items {
            let old = *item;
            let mut new = [0u8; ITEM_BYTES];
            // bytes 0..8 unchanged
            new[..8].copy_from_slice(&old[..8]);
            // old[8] becomes a little-endian u16 at bytes 8..10
            new[8] = old[8];
            new[9] = 0;
            new[10] = old[9];
            // old[10..ITEM_BYTES-1] shifts up one byte to new[11..ITEM_BYTES]
            new[11..ITEM_BYTES].copy_from_slice(&old[10..ITEM_BYTES - 1]);
            *item = new;
        }
        self.magic = PRK_MAGIC;
    }
}

// --- Item (gap) record helpers -----------------------------------------------
// bytes 0-1: x of each end; 2-3: layer; 4-5: z; 6-7: nibble word (edges);
// 8-9: word with each end's turn (2 bits) and the marker (high byte);
// 10: score; 11..: ASCII name.

/// A free record as a new park has it: `Gap <n>` with the free marker.
pub fn blank_item(index: usize) -> ItemRecord {
    let mut item = [FILL_BYTE; ITEM_BYTES];
    // marker in high byte of word at +8
    let packed: u16 = ((ITEM_FREE as u16) << 4) | 0xf;
    item[8..10].copy_from_slice(&packed.to_le_bytes());
    item[10] = 0;
    let name = format!("Gap {}", index + 1);
    let bytes = name.as_bytes();
    let end = (11 + bytes.len()).min(ITEM_BYTES - 1);
    item[11..11 + bytes.len().min(ITEM_BYTES - 12)]
        .copy_from_slice(&bytes[..bytes.len().min(ITEM_BYTES - 12)]);
    if end < ITEM_BYTES {
        item[end] = 0;
    }
    item
}

/// The marker in the high byte of the item's word at +8.
pub fn item_marker(item: &ItemRecord) -> u16 {
    u16::from_le_bytes([item[8], item[9]]) >> 4
}

pub fn item_is_used(item: &ItemRecord) -> bool {
    let m = item_marker(item) as u8;
    m != ITEM_FREE && m != ITEM_DISABLED
}

/// Returns `(x, layer, z)` of one end of a record. `end` is 0 or 1.
pub fn item_end(item: &ItemRecord, end: usize) -> (u8, u8, u8) {
    (item[end], item[2 + end], item[4 + end])
}

pub fn item_with_end(item: &ItemRecord, end: usize, x: u8, layer: u8, z: u8) -> ItemRecord {
    let mut out = *item;
    out[end] = x;
    out[2 + end] = layer;
    out[4 + end] = z;
    out
}

pub fn item_freed(item: &ItemRecord) -> ItemRecord {
    let mut out = *item;
    let packed = u16::from_le_bytes([out[8], out[9]]);
    let fresh = (packed & 0xf) | ((ITEM_FREE as u16) << 4);
    out[8..10].copy_from_slice(&fresh.to_le_bytes());
    out
}

/// One end of a gap, decoded from its record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GapEnd {
    /// Cell and layer of the piece the end sits on.
    pub x: u8,
    pub layer: u8,
    pub z: u8,
    /// Which side of the piece the end faces, 0..3 (see the game's
    /// `gap_compute_edges`).
    pub turn: u8,
    /// How many cells the end reaches past the piece on each side, 0..3.
    pub before: u8,
    pub after: u8,
}

/// The ends of a gap record. On disk the word at +6 holds four nibbles
/// (`before` of end 0, of end 1, then `after` of end 0, of end 1) and the
/// word at +8 the two ends' turns in its low four bits.
pub fn item_gap_end(item: &ItemRecord, end: usize) -> GapEnd {
    let (x, layer, z) = item_end(item, end);
    let reach = u16::from_le_bytes([item[6], item[7]]);
    let turns = u16::from_le_bytes([item[8], item[9]]);
    GapEnd {
        x,
        layer,
        z,
        turn: ((turns >> (2 * end)) & 3) as u8,
        before: ((reach >> (4 * end)) & 0xf) as u8,
        after: ((reach >> (4 * (2 + end))) & 0xf) as u8,
    }
}

/// The gap's type number (the marker): one of the game's four gap types.
pub fn item_gap_type(item: &ItemRecord) -> u8 {
    item_marker(item) as u8
}

/// Index into the game's 16 point values.
pub fn item_points_index(item: &ItemRecord) -> u8 {
    item[10]
}

/// Room for a gap's name: the record's last 25 bytes, with its terminator.
pub const GAP_NAME_MAX: usize = ITEM_BYTES - 12;

/// Set one end's turn and reach (`before`/`after` are kept to 0..15).
pub fn set_gap_end_shape(item: &mut ItemRecord, end: usize, turn: u8, before: u8, after: u8) {
    let mut reach = u16::from_le_bytes([item[6], item[7]]);
    for (slot, value) in [(end, before), (2 + end, after)] {
        reach = (reach & !(0xf << (4 * slot))) | (((value & 0xf) as u16) << (4 * slot));
    }
    item[6..8].copy_from_slice(&reach.to_le_bytes());
    let mut turns = u16::from_le_bytes([item[8], item[9]]);
    turns = (turns & !(3 << (2 * end))) | (((turn & 3) as u16) << (2 * end));
    item[8..10].copy_from_slice(&turns.to_le_bytes());
}

/// Set the gap's type number (its marker), keeping the turns.
pub fn set_gap_type(item: &mut ItemRecord, number: u8) {
    let word = u16::from_le_bytes([item[8], item[9]]);
    let word = (word & 0xf) | ((number as u16) << 4);
    item[8..10].copy_from_slice(&word.to_le_bytes());
}

pub fn set_points_index(item: &mut ItemRecord, index: u8) {
    item[10] = index;
}

/// Set the name: printable ASCII only, cut to [`GAP_NAME_MAX`] characters.
pub fn set_item_name(item: &mut ItemRecord, name: &str) {
    let bytes: Vec<u8> = name
        .bytes()
        .filter(|b| (0x20..0x7f).contains(b))
        .take(GAP_NAME_MAX)
        .collect();
    item[11..].fill(0);
    item[11..11 + bytes.len()].copy_from_slice(&bytes);
}

pub fn item_name(item: &ItemRecord) -> String {
    let tail = &item[11..];
    let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
    String::from_utf8_lossy(&tail[..end]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_gap_record() {
        // A record from a park saved by the game: an Air gap (0x17) worth
        // point value 13, end 0 at (11, 4, 6) turned 1, end 1 at (5, 0, 3).
        let mut item = [0u8; ITEM_BYTES];
        item[..6].copy_from_slice(&[11, 5, 4, 0, 6, 3]);
        item[6..8].copy_from_slice(&0x3003u16.to_le_bytes());
        item[8..10].copy_from_slice(&0x171u16.to_le_bytes());
        item[10] = 13;
        assert!(item_is_used(&item));
        assert_eq!(item_gap_type(&item), 0x17);
        assert_eq!(item_points_index(&item), 13);
        let e0 = item_gap_end(&item, 0);
        assert_eq!((e0.x, e0.layer, e0.z, e0.turn, e0.before, e0.after), (11, 4, 6, 1, 3, 0));
        let e1 = item_gap_end(&item, 1);
        assert_eq!((e1.x, e1.layer, e1.z, e1.turn, e1.before, e1.after), (5, 0, 3, 0, 0, 3));
    }

    #[test]
    fn gap_setters_round_trip() {
        let mut item = blank_item(0);
        set_gap_type(&mut item, 0x1d);
        set_points_index(&mut item, 15);
        set_item_name(&mut item, "BIG \u{e9}AIR OVER THE WHOLE PARK AND MORE");
        set_gap_end_shape(&mut item, 0, 2, 3, 1);
        set_gap_end_shape(&mut item, 1, 1, 0, 2);
        assert_eq!(item_gap_type(&item), 0x1d);
        assert!(item_is_used(&item));
        assert_eq!(item_points_index(&item), 15);
        assert_eq!(item_name(&item), "BIG AIR OVER THE WHOLE P");
        let e0 = item_gap_end(&item, 0);
        assert_eq!((e0.turn, e0.before, e0.after), (2, 3, 1));
        let e1 = item_gap_end(&item, 1);
        assert_eq!((e1.turn, e1.before, e1.after), (1, 0, 2));
    }

    #[test]
    fn empty_park_round_trips() {
        for version in 0..=4 {
            for theme in 0..4 {
                let park = Park::new_empty(version, theme).unwrap();
                let bytes = park.to_bytes().unwrap();
                assert_eq!(bytes.len() % FILE_PAD_ALIGN, 0, "padded to 0x80");
                let read = Park::from_bytes(&bytes).unwrap();
                assert_eq!(read.magic, PRK_MAGIC);
                assert_eq!(read.version, version);
                assert_eq!(read.theme, theme);
                let (w, d) = park_size(version).unwrap();
                assert_eq!(read.cells.len(), (w * d) as usize);
                let re = read.to_bytes().unwrap();
                assert_eq!(bytes, re, "bytes round-trip");
            }
        }
    }

    #[test]
    fn cell_packing_round_trips() {
        let mut park = Park::new_empty(0, 0).unwrap();
        // Craft a cell whose fields exercise every bit.
        park.cells[0] = ParkCell {
            refs: [0x01, 0x02, 0x03, 0xff, 0x05],
            rotations: [0, 1, 2, 3, 1],
            layers: 5,
        };
        park.cells[1] = ParkCell {
            refs: [0xff; NUM_LAYERS],
            rotations: [3, 3, 3, 3, 3],
            layers: 0,
        };
        let bytes = park.to_bytes().unwrap();
        let read = Park::from_bytes(&bytes).unwrap();
        assert_eq!(read.cells[0], park.cells[0]);
        assert_eq!(read.cells[1], park.cells[1]);
    }

    #[test]
    fn rejects_unknown_theme_and_version() {
        assert!(matches!(Park::new_empty(0, 4), Err(ParkError::UnknownTheme(4))));
        assert!(matches!(Park::new_empty(5, 0), Err(ParkError::UnsupportedVersion(5))));
    }

    #[test]
    fn rejects_bad_magic_and_short_data() {
        assert!(matches!(Park::from_bytes(&[0; 4]), Err(ParkError::TooShort)));
        let mut data = vec![0u8; 12];
        data[0] = 0xaa;
        assert!(matches!(Park::from_bytes(&data), Err(ParkError::BadMagic(_))));
    }

    #[test]
    fn rejects_truncation() {
        let park = Park::new_empty(0, 0).unwrap();
        let bytes = park.to_bytes().unwrap();
        assert!(matches!(
            Park::from_bytes(&bytes[..HEADER_BYTES + 4]),
            Err(ParkError::Truncated)
        ));
    }

    #[test]
    fn blank_item_is_free_and_named() {
        let item = blank_item(2);
        assert!(!item_is_used(&item));
        assert_eq!(item_marker(&item) as u8, ITEM_FREE);
        assert_eq!(item_name(&item), "Gap 3");
    }

    #[test]
    fn item_end_round_trip() {
        let item = blank_item(0);
        let moved = item_with_end(&item, 1, 7, 2, 11);
        assert_eq!(item_end(&moved, 1), (7, 2, 11));
        assert_eq!(item_end(&moved, 0), item_end(&item, 0));
    }

    #[test]
    fn item_freed_resets_marker_preserving_nibble() {
        let mut item = blank_item(0);
        // Fake a used record: marker 0 and nibble 0x5
        item[8..10].copy_from_slice(&0x5u16.to_le_bytes());
        assert!(item_is_used(&item));
        let freed = item_freed(&item);
        assert!(!item_is_used(&freed));
        assert_eq!(u16::from_le_bytes([freed[8], freed[9]]) & 0xf, 0x5);
    }

    #[test]
    fn upgrade_shifts_item_bytes() {
        // Build an old-format park with one crafted item.
        let mut park = Park::new_empty(0, 0).unwrap();
        park.magic = PRK_MAGIC_OLD;
        let mut old = [0u8; ITEM_BYTES];
        for (i, slot) in old.iter_mut().enumerate() {
            *slot = i as u8;
        }
        park.items[0] = old;
        park.upgrade();
        assert_eq!(park.magic, PRK_MAGIC);
        let got = park.items[0];
        assert_eq!(&got[..8], &old[..8]);
        assert_eq!(got[8], old[8]);
        assert_eq!(got[9], 0);
        assert_eq!(got[10], old[9]);
        assert_eq!(&got[11..ITEM_BYTES], &old[10..ITEM_BYTES - 1]);
    }

    #[test]
    fn header_layout_matches_python() {
        // The first 12 bytes are magic/version/theme as little-endian u32s.
        let park = Park::new_empty(3, 2).unwrap();
        let bytes = park.to_bytes().unwrap();
        assert_eq!(&bytes[0..4], &PRK_MAGIC.to_le_bytes());
        assert_eq!(&bytes[4..8], &3u32.to_le_bytes());
        assert_eq!(&bytes[8..12], &2u32.to_le_bytes());
    }

    #[test]
    fn empty_cell_bytes_match_expected() {
        let park = Park::new_empty(0, 0).unwrap();
        let bytes = park.to_bytes().unwrap();
        // First cell: 5x 0xff refs, FILL_BYTE, packed word = 0b000...001 = 1
        let off = HEADER_BYTES;
        assert_eq!(&bytes[off..off + NUM_LAYERS], &[EMPTY_REF; NUM_LAYERS]);
        assert_eq!(bytes[off + 5], FILL_BYTE);
        let packed = u16::from_le_bytes([bytes[off + 6], bytes[off + 7]]);
        assert_eq!(packed, 1);
    }
}
