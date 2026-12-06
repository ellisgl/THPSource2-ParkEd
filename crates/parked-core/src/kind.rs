//! Piece-kind flag bits and the specially handled fill / start-point IDs.
//!
//! Piece kind lives in byte +0x24 of a piece record (see
//! `parked_data::PieceTables`). The game treats these bits specially during
//! floor generation and face elimination.

/// A piece whose faces are never hidden by a neighbour.
pub const KIND_NO_HIDING: u8 = 0x01;
/// A piece with no floor under it on its own layer.
pub const KIND_NO_FLOOR: u8 = 0x02;
/// A piece that above ground level has no floor under it (in-game only).
pub const KIND_SUNKEN: u8 = 0x04;
/// A piece that takes every layer it spans.
pub const KIND_SOLID: u8 = 0x10;
/// A piece that cannot hold a gap end (the start points, the gap piece).
pub const KIND_NO_GAP: u8 = 0x20;

/// The park editor's "Gap creation piece" (theme 0 id): it switches the
/// editor to making gaps and is never placed as a piece.
pub const GAP_PIECE_ID: u8 = 0x94;

// Specially handled pieces, as theme 0 IDs. One per layer (0..5).
//
// `FILL_IDS[y]` is the fill piece of layer `y`. `FILL_2X1_IDS[y]` and
// `FILL_2X2_IDS[y]` are the 2x1 and 2x2 pieces the fill is merged into.
pub const FILL_IDS: [u8; 5] = [0x15, 0x24, 0x24, 0x24, 0x24];
pub const FILL_2X1_IDS: [u8; 5] = [0x17, 0x2b, 0x2b, 0x2b, 0x2b];
pub const FILL_2X2_IDS: [u8; 5] = [0x76, 0x2a, 0x2a, 0x2a, 0x2a];

// Start-point pieces as theme 0 IDs. The park editor takes up to
// `MAX_HORSE_STARTS` Horse start points and one each of Player 1 / Player 2.
pub const START_P1_ID: u8 = 0x72;
pub const START_P2_ID: u8 = 0x73;
pub const START_HORSE_ID: u8 = 0x74;
pub const MAX_HORSE_STARTS: usize = 6;
