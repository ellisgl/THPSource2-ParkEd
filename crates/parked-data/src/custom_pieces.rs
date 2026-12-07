//! A mod's `Data\CustomPieces.ini`: the new pieces it adds to the park
//! editor, read by THPSource2's native builds at boot
//! (`src/runtime/custom_pieces.hpp` there; its docs/HOOKS.md, "Custom pieces").
//!
//! ```ini
//! [category]
//! name = Custom
//! [piece]
//! id = 0x97
//! position = 0xce
//! kind = 0x00
//! name = Funbox Ramp
//! ```
//!
//! - `id` is the model's index in all four theme libraries (`SKED1.PSX` to
//!   `SKED4.PSX`). It is not any retail piece's id in any theme, and is at
//!   most [`MAX_ID`].
//! - `position` is the piece's place in the editor's list, the byte a
//!   `.prk` stores. It is an empty retail position or one after the retail
//!   list, and at most [`MAX_POSITION`].
//! - `kind` is the kind byte (see `parked_core::kind`).
//! - `name` and the category's name are 1 to 31 printable ASCII characters.
//!
//! The game leaves out a file that breaks any rule, so [`CustomPieceTable::validate`]
//! applies the same rules as the game does.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::pieces::{PieceRecord, PieceTables};

/// The file's name in a mod's `Data` folder.
pub const FILE_NAME: &str = "CustomPieces.ini";
/// The highest id: the game takes 250 models in a library.
pub const MAX_ID: u8 = 0xf9;
/// The highest position: 0xfe ends the list, 0xff is an empty position.
pub const MAX_POSITION: u8 = 0xfd;
/// The longest name (the tables hold 32 bytes with the NUL).
pub const MAX_NAME: usize = 31;
/// The category's name when the file gives none.
pub const DEFAULT_CATEGORY: &str = "Custom";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomPiece {
    pub id: u8,
    pub position: u8,
    pub kind: u8,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomPieceTable {
    pub category: String,
    pub pieces: Vec<CustomPiece>,
}

impl Default for CustomPieceTable {
    fn default() -> Self {
        Self { category: DEFAULT_CATEGORY.to_string(), pieces: Vec::new() }
    }
}

fn good_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && name.bytes().all(|b| (0x20..0x7f).contains(&b))
}

fn number(text: &str) -> Option<u32> {
    let value = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) if !hex.is_empty() && hex.len() <= 4 => u32::from_str_radix(hex, 16).ok()?,
        Some(_) => return None,
        None if !text.is_empty() && text.len() <= 6 && text.bytes().all(|b| b.is_ascii_digit()) => text.parse().ok()?,
        None => return None,
    };
    (value <= 0xffff).then_some(value)
}

impl CustomPieceTable {
    /// Reads a file. Every mistake is returned, each with its line number.
    pub fn parse(text: &str) -> Result<Self, Vec<String>> {
        #[derive(PartialEq)]
        enum Section {
            None,
            Category,
            Piece,
        }
        let mut table = Self::default();
        let mut errors = Vec::new();
        let mut section = Section::None;
        // what each [piece] gave: id, position, name, its line; raw numbers
        // are kept wide so a value past 0xff is a mistake, not a wrap
        let mut seen: Vec<(Option<u32>, Option<u32>, bool, usize)> = Vec::new();
        let mut kinds: Vec<u32> = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let number_of_line = index + 1;
            let mut error = |what: String| errors.push(format!("line {number_of_line}: {what}"));
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix('[') {
                let Some(name) = rest.strip_suffix(']') else {
                    error("a section's name ends with ]".into());
                    continue;
                };
                match name.trim().to_ascii_lowercase().as_str() {
                    "piece" => {
                        section = Section::Piece;
                        table.pieces.push(CustomPiece { id: 0, position: 0, kind: 0, name: String::new() });
                        seen.push((None, None, false, number_of_line));
                        kinds.push(0);
                    }
                    "category" => section = Section::Category,
                    other => {
                        error(format!("unknown section [{other}]"));
                        section = Section::None;
                    }
                }
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                error("expected key = value".into());
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            match section {
                Section::Category if key == "name" => {
                    if good_name(value) {
                        table.category = value.to_string();
                    } else {
                        error("the category's name must be 1 to 31 printable ASCII characters".into());
                    }
                }
                Section::Category => error(format!("unknown key '{key}' in [category]")),
                Section::None => error(format!("'{key}' outside a [piece] or [category] section")),
                Section::Piece => {
                    let piece = table.pieces.last_mut().expect("a [piece] was opened");
                    let got = seen.last_mut().expect("a [piece] was opened");
                    match key.as_str() {
                        "name" => {
                            if !good_name(value) {
                                error("a piece's name must be 1 to 31 printable ASCII characters".into());
                            }
                            piece.name = value.to_string();
                            got.2 = true;
                        }
                        "id" | "position" | "kind" => match number(value) {
                            None => error(format!("{key} must be a number (decimal or 0x hex)")),
                            Some(n) => match key.as_str() {
                                "id" => got.0 = Some(n),
                                "position" => got.1 = Some(n),
                                _ => {
                                    if n > 0xff {
                                        error("kind must be at most 0xff".into());
                                    }
                                    *kinds.last_mut().expect("a [piece] was opened") = n;
                                }
                            },
                        },
                        _ => error(format!("unknown key '{key}' in [piece]")),
                    }
                }
            }
        }
        for (i, (id, position, name, line)) in seen.iter().enumerate() {
            let piece = &mut table.pieces[i];
            match id {
                None => errors.push(format!("line {line}: the [piece] has no id")),
                Some(n) if *n > MAX_ID as u32 => errors.push(format!("line {line}: id 0x{n:02x} is past 0x{MAX_ID:02x} (the game takes 250 models)")),
                Some(n) => piece.id = *n as u8,
            }
            match position {
                None => errors.push(format!("line {line}: the [piece] has no position")),
                Some(n) if *n > MAX_POSITION as u32 => errors.push(format!("line {line}: position 0x{n:02x} is past 0x{MAX_POSITION:02x}")),
                Some(n) => piece.position = *n as u8,
            }
            if !name {
                errors.push(format!("line {line}: the [piece] has no name"));
            }
            piece.kind = kinds[i].min(0xff) as u8;
        }
        if errors.is_empty() {
            Ok(table)
        } else {
            Err(errors)
        }
    }

    /// The file, as the game reads it.
    pub fn to_ini(&self) -> String {
        let mut out = String::from("; Custom park editor pieces, written by ParkEd.\n; Each id is the index of the piece's model in SKED1.PSX to SKED4.PSX.\n");
        let _ = writeln!(out, "\n[category]\nname = {}", self.category);
        for piece in &self.pieces {
            let _ = writeln!(
                out,
                "\n[piece]\nid = 0x{:02x}\nposition = 0x{:02x}\nkind = 0x{:02x}\nname = {}",
                piece.id, piece.position, piece.kind, piece.name
            );
        }
        out
    }

    /// The mistakes the game would find against the retail tables (empty: the
    /// game takes the file).
    pub fn validate(&self, retail: &PieceTables) -> Vec<String> {
        let mut errors = Vec::new();
        if self.pieces.is_empty() {
            errors.push("the file names no [piece]".to_string());
        }
        if !good_name(&self.category) {
            errors.push("the category's name must be 1 to 31 printable ASCII characters".to_string());
        }
        let retail_ids: BTreeSet<u8> = retail.records().iter().flat_map(|r| r.ids).collect();
        let listed = retail.listed();
        let mut ids = BTreeSet::new();
        let mut positions = BTreeSet::new();
        for (i, piece) in self.pieces.iter().enumerate() {
            let who = if piece.name.is_empty() { format!("piece {}", i + 1) } else { format!("piece {} ({})", i + 1, piece.name) };
            if piece.id > MAX_ID {
                errors.push(format!("{who}: id 0x{:02x} is past 0x{MAX_ID:02x} (the game takes 250 models)", piece.id));
            } else if retail_ids.contains(&piece.id) {
                errors.push(format!("{who}: id 0x{:02x} is a retail piece's", piece.id));
            } else if !ids.insert(piece.id) {
                errors.push(format!("{who}: id 0x{:02x} is used twice", piece.id));
            }
            let at = piece.position as usize;
            if piece.position > MAX_POSITION {
                errors.push(format!("{who}: position 0x{:02x} is past 0x{MAX_POSITION:02x}", piece.position));
            } else if at < listed.len() && listed[at] != parked_prk::EMPTY_REF {
                errors.push(format!("{who}: position 0x{:02x} is a retail piece's", piece.position));
            } else if !positions.insert(piece.position) {
                errors.push(format!("{who}: position 0x{:02x} is used twice", piece.position));
            }
            if !good_name(&piece.name) {
                errors.push(format!("{who}: the name must be 1 to 31 printable ASCII characters"));
            }
        }
        errors
    }

    /// The tables as the game has them with these pieces added: the records
    /// after the retail ones (one id for every theme), the list with each
    /// piece at its position. ParkEd reads and writes parks with these.
    pub fn apply(&self, retail: &PieceTables) -> PieceTables {
        let mut records = retail.records().to_vec();
        for piece in &self.pieces {
            records.push(PieceRecord { index: records.len(), ids: [piece.id; 4], name: piece.name.clone(), kind: piece.kind });
        }
        let mut listed = retail.listed().to_vec();
        for piece in &self.pieces {
            let at = piece.position as usize;
            if at >= listed.len() {
                listed.resize(at + 1, parked_prk::EMPTY_REF);
            }
            listed[at] = piece.id;
        }
        PieceTables::new(records, listed)
    }
}

/// The ids no retail piece and none of `taken` uses, lowest first.
pub fn free_ids<'a>(retail: &PieceTables, taken: impl IntoIterator<Item = &'a CustomPiece>) -> Vec<u8> {
    let mut used: BTreeSet<u8> = retail.records().iter().flat_map(|r| r.ids).collect();
    used.extend(taken.into_iter().map(|p| p.id));
    (0..=MAX_ID).filter(|id| !used.contains(id)).collect()
}

/// The positions no retail piece and none of `taken` uses: those after the
/// retail list first (so the retail list's holes stay free for other mods),
/// then the holes.
pub fn free_positions<'a>(retail: &PieceTables, taken: impl IntoIterator<Item = &'a CustomPiece>) -> Vec<u8> {
    let used: BTreeSet<u8> = taken.into_iter().map(|p| p.position).collect();
    let listed = retail.listed();
    let after = (listed.len()..=MAX_POSITION as usize).map(|p| p as u8);
    let holes = listed.iter().enumerate().filter(|&(_, &id)| id == parked_prk::EMPTY_REF).map(|(p, _)| p as u8);
    after.chain(holes).filter(|p| !used.contains(p)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pieces 0..4 (theme t adds t * 0x10), listed at 0, 1, 3, 4, 5 with a
    /// hole at 2.
    fn retail() -> PieceTables {
        let records = (0..5u8)
            .map(|i| PieceRecord { index: i as usize, ids: [i, i + 0x10, i + 0x20, i + 0x30], name: format!("Piece {i}"), kind: 0 })
            .collect();
        PieceTables::new(records, vec![0, 1, 0xff, 2, 3, 4])
    }

    fn table() -> CustomPieceTable {
        CustomPieceTable {
            category: "My Pieces".into(),
            pieces: vec![
                CustomPiece { id: 0x97, position: 2, kind: 0, name: "Fun Ramp".into() },
                CustomPiece { id: 0x98, position: 9, kind: 0x10, name: "Big Block".into() },
            ],
        }
    }

    #[test]
    fn the_file_reads_back() {
        let t = table();
        assert_eq!(CustomPieceTable::parse(&t.to_ini()), Ok(t));
    }

    /// The same file as THPSource2's custom_pieces_test.cpp.
    #[test]
    fn reads_the_games_test_file() {
        let text = "; two pieces\n[category]\nname = My Pieces\n\n[piece]\nid = 0x97\nposition = 2\nname = Fun Ramp\n# a comment\n\
                    [Piece]\r\nID = 152\r\nposition = 0x09\r\nkind = 0x10\r\nname =  Big Block  \r\n";
        assert_eq!(CustomPieceTable::parse(text), Ok(table()));
    }

    #[test]
    fn mistakes_have_their_lines() {
        let errors = CustomPieceTable::parse("id = 1\n[piece]\nid = zz\nposition = 3\ncolour = red\n[other]\n[piece\n").unwrap_err();
        assert_eq!(errors.len(), 7, "{errors:?}");
        assert!(errors[0].starts_with("line 1:"));
        assert!(CustomPieceTable::parse("[piece]\nid = 0xfa\nposition = 2\nname = a\n").is_err());
        assert!(CustomPieceTable::parse("[piece]\nid = 1\nposition = 0xfe\nname = a\n").is_err());
        assert!(CustomPieceTable::parse(&format!("[piece]\nid = 1\nposition = 2\nname = {}\n", "x".repeat(32))).is_err());
        assert!(CustomPieceTable::parse(&format!("[piece]\nid = 1\nposition = 2\nname = {}\n", "x".repeat(31))).is_ok());
    }

    #[test]
    fn checks_against_the_retail_tables() {
        let retail = retail();
        let with = |id: u8, position: u8| {
            let mut t = CustomPieceTable::default();
            t.pieces.push(CustomPiece { id: 0x97, position: 9, kind: 0, name: "A".into() });
            t.pieces.push(CustomPiece { id, position, kind: 0, name: "B".into() });
            t.validate(&retail).len()
        };
        assert_eq!(with(0x98, 10), 0);
        assert_eq!(with(0x12, 10), 1); // a retail id (piece 2 in theme 1)
        assert_eq!(with(0x97, 10), 1); // used twice
        assert_eq!(with(0xfa, 10), 1); // past 0xf9
        assert_eq!(with(0x98, 1), 1); // a retail position
        assert_eq!(with(0x98, 9), 1); // used twice
        assert_eq!(with(0x98, 0xfe), 1); // past 0xfd
        assert_eq!(with(0x98, 0xfd), 0);
        assert_eq!(CustomPieceTable::default().validate(&retail).len(), 1);
    }

    #[test]
    fn applied_tables_translate_the_new_positions() {
        let tables = table().apply(&retail());
        for theme in 0..4 {
            assert_eq!(tables.translate(2, theme).unwrap(), 0x97);
            assert_eq!(tables.translate(9, theme).unwrap(), 0x98);
            assert_eq!(tables.translate(3, theme).unwrap(), 2 + theme as u16 * 0x10);
            assert_eq!(tables.list_position(0x98, theme).unwrap(), 9);
        }
        assert_eq!(tables.translate(7, 0).unwrap(), crate::pieces::EMPTY);
        assert_eq!(tables.kind(0x98, 2), 0x10);
        assert_eq!(tables.name(0x97, 1), "Fun Ramp");
    }

    #[test]
    fn free_ids_and_positions() {
        let retail = retail();
        let t = table();
        let ids = free_ids(&retail, &t.pieces);
        assert_eq!(ids[0], 0x04 + 1); // 0x05..0x0f are free; 0x10.. are theme 1's
        assert!(!ids.contains(&0x12) && !ids.contains(&0x97) && ids.contains(&0x99));
        assert_eq!(*ids.last().unwrap(), MAX_ID);
        let positions = free_positions(&retail, &t.pieces);
        assert_eq!(&positions[..3], &[6, 7, 8]);
        assert!(!positions.contains(&9) && !positions.contains(&2));
        assert_eq!(*positions.last().unwrap(), MAX_POSITION);
    }

    /// The retail game's free ids start after its 151 pieces (0x97), and its
    /// free positions after its 206-entry list (0xce), with 60 holes. Runs
    /// when `PARKED_EXE` names the retail `THawk2.exe`.
    #[test]
    fn the_retail_games_free_ids_and_positions() {
        let Some(exe) = std::env::var_os("PARKED_EXE") else { return };
        let retail = PieceTables::from_exe(exe).unwrap();
        let ids = free_ids(&retail, &[]);
        assert_eq!((ids[0], ids.len()), (0x97, 99));
        let positions = free_positions(&retail, &[]);
        assert_eq!(positions[0], 0xce);
        assert_eq!(positions.len(), (0xfd - 0xce + 1) + 60);
        let t = CustomPieceTable {
            category: DEFAULT_CATEGORY.into(),
            pieces: vec![CustomPiece { id: ids[0], position: positions[0], kind: 0, name: "New".into() }],
        };
        assert!(t.validate(&retail).is_empty());
    }
}
