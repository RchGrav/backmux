//! Pure-Rust virtual-TTY state machine and immutable `GroundTruthCell` grid.
mod grid;
mod parser;
mod source;

pub use grid::VtGrid;
pub use parser::VtParser;
pub use source::{
    char_display_width, CellAttrs, CellBitset, CellBgState, GroundTruthCell, Rgb, TerminalSource,
};
