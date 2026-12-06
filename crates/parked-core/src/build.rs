//! Editor-side: produce a `Park` from a list of placed pieces, validating
//! every rule the park editor enforces.
//!
//! Port of `ParkPiece`, `build_park`, `_rebuild_gaps` and `gaps_by_piece` from
//! `io_thps_scene/thps2_park.py`. Each check mirrors what
//! `level_editor_cursor.cpp`'s `cursor_place` allows.

use std::collections::HashMap;

use parked_data::PieceTables;
use parked_prk::{
    item_end, item_freed, item_is_used, item_name, item_with_end, Park, ParkCell, EMPTY_REF,
    NUM_LAYERS, THEME_NAMES,
};

use crate::kind::{KIND_SOLID, MAX_HORSE_STARTS, START_HORSE_ID, START_P1_ID, START_P2_ID};
use crate::shape::PieceShape;
use crate::CoreError;

/// A piece as the editor sees it — before it is baked back into a `Park`.
#[derive(Debug, Clone)]
pub struct ParkPiece {
    /// Theme piece ID (model index). This is a byte value.
    pub piece_id: u8,
    pub x: i32,
    pub z: i32,
    pub layer: i32,
    pub rotation: u8,
    pub label: String,
    /// `(item_index, end_index)` pairs of the gaps that end on this piece.
    pub gap_ends: Vec<(u8, u8)>,
    /// `(x, z, layer, rotation)` of the piece when it was first read, if it
    /// came from a park. Used by the gap rebuild to warn about rotation
    /// changes.
    pub original: Option<(i32, i32, i32, u8)>,
}

impl ParkPiece {
    pub fn new(piece_id: u8, x: i32, z: i32, layer: i32, rotation: u8) -> Self {
        Self {
            piece_id,
            x,
            z,
            layer,
            rotation: rotation & 3,
            label: format!("piece {piece_id}"),
            gap_ends: Vec::new(),
            original: None,
        }
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    pub fn with_gap_ends(mut self, gap_ends: Vec<(u8, u8)>) -> Self {
        self.gap_ends = gap_ends;
        self
    }

    pub fn with_original(mut self, original: (i32, i32, i32, u8)) -> Self {
        self.original = Some(original);
        self
    }
}

/// Result of a build: the park, plus the errors and warnings the rules
/// produced. With any errors the park must not be written.
#[derive(Debug, Clone)]
pub struct BuildReport {
    pub park: Park,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// For every used gap in `park`, the `(item_index, end_index)` pairs keyed by
/// the `(x, z, layer)` of their end.
pub fn gaps_by_piece(park: &Park) -> HashMap<(u8, u8, u8), Vec<(u8, u8)>> {
    let mut out: HashMap<(u8, u8, u8), Vec<(u8, u8)>> = HashMap::new();
    for (i, item) in park.items.iter().enumerate() {
        if !item_is_used(item) {
            continue;
        }
        for end in 0..2u8 {
            let (x, layer, z) = item_end(item, end as usize);
            out.entry((x, z, layer)).or_default().push((i as u8, end));
        }
    }
    out
}

/// Builds a park from `base`'s header, gaps and trailing table plus the given
/// pieces. See [`BuildReport`] — with any errors the park must not be
/// written.
pub fn build_park(
    base: &Park,
    pieces: &[ParkPiece],
    tables: &PieceTables,
    shapes: &HashMap<u8, PieceShape>,
) -> Result<BuildReport, CoreError> {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    let mut park = base.clone();
    park.upgrade();
    let (width, depth) = park.size()?;
    let (width_i, depth_i) = (width as i32, depth as i32);
    let same_grid = base.cells.len() == (width * depth) as usize;
    if !same_grid {
        park.padding = Vec::new();
    }
    let theme = park.theme;

    struct Accepted<'a> {
        piece: &'a ParkPiece,
        w: i32,
        d: i32,
    }

    let mut slots: HashMap<(i32, i32, i32), &ParkPiece> = HashMap::new();
    let mut occupied: HashMap<(i32, i32, i32), &ParkPiece> = HashMap::new();
    let mut heights = vec![1i32; (width * depth) as usize];
    let mut accepted: Vec<Accepted> = Vec::new();

    for piece in pieces {
        let shape = match shapes.get(&piece.piece_id).copied() {
            Some(s) if tables.find(piece.piece_id, theme).is_some() => s,
            _ => {
                errors.push(format!(
                    "{}: piece {} is not a {} park piece",
                    piece.label,
                    piece.piece_id,
                    THEME_NAMES[theme as usize],
                ));
                continue;
            }
        };
        if let Err(e) = tables.list_position(piece.piece_id as u16, theme) {
            errors.push(format!("{}: {}", piece.label, e));
            continue;
        }

        let (w, d) = shape.footprint(piece.rotation);
        let solid = tables.kind(piece.piece_id, theme) & KIND_SOLID != 0;
        let height = if solid { shape.layers } else { 1 };

        if piece.x < 0 || piece.z < 0 || piece.x + w > width_i || piece.z + d > depth_i {
            errors.push(format!(
                "{}: cell ({}, {}) with its {}x{} footprint is outside the {}x{} park",
                piece.label, piece.x, piece.z, w, d, width, depth,
            ));
            continue;
        }
        if piece.layer < 0 || piece.layer + height > NUM_LAYERS as i32 {
            errors.push(format!(
                "{}: layer {} is out of range (pieces stack up to {} layers)",
                piece.label, piece.layer, NUM_LAYERS,
            ));
            continue;
        }

        let key = (piece.x, piece.z, piece.layer);
        if let Some(prior) = slots.get(&key) {
            errors.push(format!(
                "{} and {} are both at cell ({}, {}), layer {}",
                prior.label, piece.label, key.0, key.1, key.2,
            ));
            continue;
        }
        slots.insert(key, piece);

        let mut clash: Option<&ParkPiece> = None;
        for zz in piece.z..piece.z + d {
            for xx in piece.x..piece.x + w {
                for k in piece.layer..piece.layer + height {
                    if let Some(other) = occupied.get(&(xx, zz, k)).copied() {
                        if clash.is_none() {
                            clash = Some(other);
                        }
                    }
                    occupied.insert((xx, zz, k), piece);
                }
                if solid {
                    let idx = (zz * width_i + xx) as usize;
                    heights[idx] = heights[idx].max(piece.layer + height + 1);
                }
            }
        }
        let own_idx = (piece.z * width_i + piece.x) as usize;
        heights[own_idx] = heights[own_idx].max(piece.layer + 1);

        if let Some(other) = clash {
            errors.push(format!("{} overlaps {}", piece.label, other.label));
        }
        let _ = (solid, height); // read only during this iteration
        accepted.push(Accepted { piece, w, d });
    }

    // Each piece should rest on level ground made of solid pieces below.
    for a in &accepted {
        let mut grounds: std::collections::HashSet<i32> = std::collections::HashSet::new();
        for zz in a.piece.z..a.piece.z + a.d {
            for xx in a.piece.x..a.piece.x + a.w {
                let mut ground = 0i32;
                for k in 0..a.piece.layer {
                    if let Some(below) = occupied.get(&(xx, zz, k)) {
                        if tables.kind(below.piece_id, theme) & KIND_SOLID != 0 {
                            ground = k + 1;
                        }
                    }
                }
                grounds.insert(ground);
            }
        }
        let expected: std::collections::HashSet<i32> = std::iter::once(a.piece.layer).collect();
        if grounds != expected {
            warnings.push(format!(
                "{} at cell ({}, {}), layer {} does not rest on level ground",
                a.piece.label, a.piece.x, a.piece.z, a.piece.layer,
            ));
        }
    }

    // Count start points (by theme-0 id of the piece's record).
    let mut starts: HashMap<u8, usize> = HashMap::new();
    for a in &accepted {
        let rec = tables.find(a.piece.piece_id, theme).unwrap();
        *starts.entry(rec.ids[0]).or_insert(0) += 1;
    }
    if let Some(&horse) = starts.get(&START_HORSE_ID) {
        if horse > MAX_HORSE_STARTS {
            errors.push(format!(
                "The park has {horse} Horse start points; the park editor takes up to {MAX_HORSE_STARTS}",
            ));
        }
    }
    for (start_id, who) in [(START_P1_ID, "Player 1"), (START_P2_ID, "Player 2")] {
        if let Some(&n) = starts.get(&start_id) {
            if n > 1 {
                warnings.push(format!(
                    "The park has {n} {who} start points; the park editor keeps one",
                ));
            }
        }
    }

    // Rebuild cells.
    let mut cells = Vec::with_capacity((width * depth) as usize);
    for z in 0..depth {
        for x in 0..width {
            let old = if same_grid {
                Some(base.cells[(z * width + x) as usize])
            } else {
                None
            };
            let mut refs = [EMPTY_REF; NUM_LAYERS];
            let mut rotations = old.map(|c| c.rotations).unwrap_or([0; NUM_LAYERS]);
            for k in 0..NUM_LAYERS {
                if let Some(piece) = slots.get(&(x as i32, z as i32, k as i32)) {
                    // list_position succeeded during validation, unwrap is safe.
                    refs[k] = tables
                        .list_position(piece.piece_id as u16, theme)
                        .expect("validated earlier");
                    rotations[k] = piece.rotation;
                }
            }
            let height = heights[(z * width + x) as usize];
            cells.push(ParkCell {
                refs,
                rotations,
                layers: height.clamp(0, 7) as u8,
            });
        }
    }
    park.cells = cells;

    let accepted_pieces: Vec<&ParkPiece> = accepted.iter().map(|a| a.piece).collect();
    rebuild_gaps(&mut park, &accepted_pieces, &mut warnings);

    Ok(BuildReport { park, errors, warnings })
}

fn rebuild_gaps(park: &mut Park, pieces: &[&ParkPiece], warnings: &mut Vec<String>) {
    // Collect every piece that claims a given (item, end).
    let mut claims: HashMap<(u8, u8), Vec<&ParkPiece>> = HashMap::new();
    for piece in pieces {
        for &pair in &piece.gap_ends {
            claims.entry(pair).or_default().push(*piece);
        }
    }

    for i in 0..park.items.len() {
        if !item_is_used(&park.items[i]) {
            continue;
        }
        let item = park.items[i];
        let name = item_name(&item);
        let mut moved: [Option<(i32, i32, i32)>; 2] = [None, None];
        let mut new_item = Some(item);

        for end in 0..2u8 {
            let Some(current) = new_item else { break };
            let was = item_end(&current, end as usize);
            let was_signed = (was.0 as i32, was.1 as i32, was.2 as i32);
            let owners = claims.get(&(i as u8, end)).cloned().unwrap_or_default();
            if owners.is_empty() {
                new_item = None;
                break;
            }
            let owner = if owners.len() > 1 {
                // A duplicated piece copies its gap ends: prefer the one that
                // did not move from the recorded end.
                let stay: Vec<&ParkPiece> = owners
                    .iter()
                    .copied()
                    .filter(|p| (p.x, p.layer, p.z) == was_signed)
                    .collect();
                let chosen = *stay.first().unwrap_or(&owners[0]);
                warnings.push(format!(
                    "Gap '{}': {} pieces claim one end; kept {}",
                    name,
                    owners.len(),
                    chosen.label,
                ));
                chosen
            } else {
                owners[0]
            };
            if let Some(orig) = owner.original {
                if orig.3 != owner.rotation {
                    warnings.push(format!(
                        "Gap '{}': {} was turned; check the gap in the park editor",
                        name, owner.label,
                    ));
                }
            }
            moved[end as usize] = Some((
                owner.x - was_signed.0,
                owner.layer - was_signed.1,
                owner.z - was_signed.2,
            ));
            new_item = Some(item_with_end(
                &current,
                end as usize,
                owner.x.clamp(0, u8::MAX as i32) as u8,
                owner.layer.clamp(0, u8::MAX as i32) as u8,
                owner.z.clamp(0, u8::MAX as i32) as u8,
            ));
        }

        match new_item {
            None => {
                park.items[i] = item_freed(&item);
                warnings.push(format!(
                    "Gap '{name}' was removed: a piece it ends on is gone",
                ));
            }
            Some(final_item) => {
                if moved[0] != moved[1] {
                    warnings.push(format!(
                        "Gap '{name}': its ends moved apart; check the gap in the park editor",
                    ));
                }
                park.items[i] = final_item;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parked_data::{PieceRecord, PieceTables};
    use parked_prk::{park_size, Park, CELL_SIZE as PRK_CELL};

    fn tables_with(ids: &[u8]) -> PieceTables {
        let records: Vec<PieceRecord> = ids
            .iter()
            .map(|&id| PieceRecord {
                index: 0, // overwritten by caller index below
                ids: [id, id, id, id],
                name: format!("p_{id:02x}"),
                kind: KIND_SOLID,
            })
            .enumerate()
            .map(|(i, mut r)| {
                r.index = i;
                r
            })
            .collect();
        PieceTables::new(records, ids.to_vec())
    }

    fn unit_shape() -> PieceShape {
        PieceShape {
            xmin: 0,
            xmax: PRK_CELL,
            zmin: 0,
            zmax: PRK_CELL,
            width: 1,
            depth: 1,
            layers: 1,
        }
    }

    fn shape_map(ids: &[u8]) -> HashMap<u8, PieceShape> {
        ids.iter().map(|&id| (id, unit_shape())).collect()
    }

    #[test]
    fn builds_empty_park_with_no_errors() {
        let base = Park::new_empty(0, 0).unwrap();
        let tables = tables_with(&[0x10]);
        let shapes = shape_map(&[0x10]);
        let report = build_park(&base, &[], &tables, &shapes).unwrap();
        assert!(report.errors.is_empty());
        assert!(report.warnings.is_empty());
        let (w, d) = park_size(0).unwrap();
        assert_eq!(report.park.cells.len(), (w * d) as usize);
    }

    #[test]
    fn rejects_piece_off_grid() {
        let base = Park::new_empty(0, 0).unwrap();
        let tables = tables_with(&[0x10]);
        let shapes = shape_map(&[0x10]);
        let piece = ParkPiece::new(0x10, 20, 0, 0, 0).with_label("A");
        let report = build_park(&base, &[piece], &tables, &shapes).unwrap();
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors[0].contains("outside the 16x16 park"));
    }

    #[test]
    fn rejects_unknown_piece() {
        let base = Park::new_empty(0, 0).unwrap();
        let tables = tables_with(&[0x10]);
        let shapes = shape_map(&[0x10]);
        let piece = ParkPiece::new(0xaa, 0, 0, 0, 0).with_label("X");
        let report = build_park(&base, &[piece], &tables, &shapes).unwrap();
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors[0].contains("not a Power Plant park piece"));
    }

    #[test]
    fn detects_same_slot_duplicate() {
        let base = Park::new_empty(0, 0).unwrap();
        let tables = tables_with(&[0x10]);
        let shapes = shape_map(&[0x10]);
        let a = ParkPiece::new(0x10, 2, 3, 0, 0).with_label("A");
        let b = ParkPiece::new(0x10, 2, 3, 0, 0).with_label("B");
        let report = build_park(&base, &[a, b], &tables, &shapes).unwrap();
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors[0].contains("A and B are both"));
    }

    #[test]
    fn warns_on_too_many_player_starts() {
        // Give the tables a record whose theme-0 id matches START_P1_ID.
        let records = vec![PieceRecord {
            index: 0,
            ids: [START_P1_ID, START_P1_ID, START_P1_ID, START_P1_ID],
            name: "P1".into(),
            kind: 0,
        }];
        let tables = PieceTables::new(records, vec![START_P1_ID]);
        let shapes = shape_map(&[START_P1_ID]);
        let base = Park::new_empty(0, 0).unwrap();
        let a = ParkPiece::new(START_P1_ID, 0, 0, 0, 0).with_label("start1");
        let b = ParkPiece::new(START_P1_ID, 1, 0, 0, 0).with_label("start2");
        let report = build_park(&base, &[a, b], &tables, &shapes).unwrap();
        assert!(
            report.warnings.iter().any(|w| w.contains("Player 1 start")),
            "warnings: {:?}", report.warnings,
        );
    }

    #[test]
    fn frees_gap_when_piece_is_gone() {
        // Build a base with a used gap item whose ends reference (5, 0, 5).
        let mut base = Park::new_empty(0, 0).unwrap();
        // Craft a used item (marker 0): set bytes.
        let mut item = [0u8; parked_prk::ITEM_BYTES];
        item[0] = 5; item[2] = 0; item[4] = 5; // end 0
        item[1] = 5; item[3] = 0; item[5] = 5; // end 1
        // marker = 0 (used) + nibble = 0xf
        item[8..10].copy_from_slice(&0xfu16.to_le_bytes());
        item[11..13].copy_from_slice(b"Gp");
        base.items[0] = item;

        let tables = tables_with(&[0x10]);
        let shapes = shape_map(&[0x10]);
        // No piece claims the gap -> it should be freed.
        let report = build_park(&base, &[], &tables, &shapes).unwrap();
        assert!(report.warnings.iter().any(|w| w.contains("was removed")));
        assert!(!item_is_used(&report.park.items[0]));
    }

    #[test]
    fn roundtrip_gap_moves_with_piece() {
        let mut base = Park::new_empty(0, 0).unwrap();
        let mut item = [0u8; parked_prk::ITEM_BYTES];
        item[0] = 3; item[2] = 0; item[4] = 3;
        item[1] = 3; item[3] = 0; item[5] = 3;
        item[8..10].copy_from_slice(&0xfu16.to_le_bytes()); // used
        base.items[0] = item;

        let tables = tables_with(&[0x10]);
        let shapes = shape_map(&[0x10]);
        // Piece claims both ends and is now at (7, 2, 0).
        let piece = ParkPiece::new(0x10, 7, 2, 0, 0)
            .with_label("P")
            .with_gap_ends(vec![(0, 0), (0, 1)]);
        let report = build_park(&base, &[piece], &tables, &shapes).unwrap();
        assert!(report.errors.is_empty(), "errors: {:?}", report.errors);
        let got = report.park.items[0];
        assert!(item_is_used(&got));
        assert_eq!(parked_prk::item_end(&got, 0), (7, 0, 2));
        assert_eq!(parked_prk::item_end(&got, 1), (7, 0, 2));
    }
}
