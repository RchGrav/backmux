//! Pure-Rust virtual-TTY state machine and immutable `GroundTruthCell` grid.
mod grid;
mod parser;

pub use grid::{CellAttrs, CellBgState, GroundTruthCell, Rgb, VtGrid};
pub use parser::VtParser;
