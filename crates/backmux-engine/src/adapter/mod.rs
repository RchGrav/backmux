//! Layer 4: Output adapters (`2×4` Braille, `1×2` half-block) and differential
//! Mode `?2026` ANSI emitter.
mod ansi;
mod braille;

pub use ansi::AnsiEmitter;
pub use braille::{BrailleAdapter, HalfBlockAdapter, OutputAdapter, OutputCell};
