//! Editor model for a THPS2 park.
//!
//! Ported from the layout and build logic in `io_thps_scene/thps2_park.py`
//! (`PieceShape`, `piece_grid`, `floor_grid`, `layout`, `build_park`). All
//! engine/GUI concerns live in `parked-app`; this crate is headless.

use thiserror::Error;

pub mod build;
pub mod kind;
pub mod layout;
pub mod placement;
pub mod shape;

pub use build::{build_park, gaps_by_piece, BuildReport, ParkPiece};
pub use kind::{
    FILL_2X1_IDS, FILL_2X2_IDS, FILL_IDS, GAP_PIECE_ID, KIND_NO_FLOOR, KIND_NO_GAP, KIND_NO_HIDING, KIND_SOLID, KIND_SUNKEN,
    MAX_HORSE_STARTS, START_HORSE_ID, START_P1_ID, START_P2_ID,
};
pub use layout::{floor_grid, layout, piece_grid, Grid, LayerSlot, LayerStack};
pub use placement::{cell_at, cell_from_position, position_of, Placement};
pub use shape::PieceShape;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("{0}")]
    Park(#[from] parked_prk::ParkError),
    #[error("{0}")]
    Data(#[from] parked_data::DataError),
    #[error("piece id {0} has no model in the theme's library")]
    MissingShape(u16),
    #[error("piece at ({x}, {z}) runs off the park")]
    PieceOffGrid { x: u32, z: u32 },
}
