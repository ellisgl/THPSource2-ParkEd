//! Reads data ParkEd needs from a user's THPS2 installation: the piece tables
//! from `THawk2.exe` and the bounding boxes of the models in `SKED<n>.PSX`.
//!
//! Ported from `io_thps_scene/thps2_park.py` (`_PEReader`, `PieceTables`,
//! `read_psx_model_bboxes`).

use thiserror::Error;

pub mod custom_pieces;
pub mod gaps;
pub mod pe;
pub mod piece_build;
pub mod pieces;
pub mod psx;
pub mod psx_file;
pub mod texlib;

pub use custom_pieces::{CustomPiece, CustomPieceTable};
pub use gaps::GapTables;
pub use pe::PeImage;
pub use pieces::{PieceRecord, PieceTables, EXE_LISTED_PIECES, EXE_PIECE_RECORDS, EXE_RECORD_BYTES};
pub use psx::{read_psx_model_bboxes, Bbox};
pub use psx_file::PsxFile;
pub use texlib::{PsxTexture, TextureLibrary};

#[derive(Debug, Error)]
pub enum DataError {
    #[error("not a Windows executable")]
    NotPe,
    #[error("address 0x{0:08x} is not in the executable")]
    AddressNotMapped(u32),
    #[error("address 0x{0:08x} is not in the file")]
    AddressNotInFile(u32),
    #[error("piece record table has no end marker; is this the retail THawk2.exe?")]
    PieceRecordsNoEnd,
    #[error("listed piece table has no end marker; is this the retail THawk2.exe?")]
    ListedPiecesNoEnd,
    #[error("no piece tables found; is this the retail THawk2.exe?")]
    EmptyPieceTables,
    #[error("no piece with theme 0 id {0}")]
    NoThemeZeroId(u8),
    #[error("no piece with id {0} in theme {1}")]
    NoPieceInTheme(u8, u32),
    #[error("piece reference {0} is outside the listed pieces")]
    ReferenceOutOfRange(u8),
    #[error("piece {0:?} is not in the listed pieces")]
    PieceNotListed(String),
    #[error("not a THPS2 PSX file")]
    NotPsx,
    #[error("PSX file is truncated")]
    PsxTruncated,
    #[error("too much data for a PSX file")]
    PsxTooBig,
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}
