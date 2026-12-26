//! Standalone pure-Rust virtual-TTY compositor and 4-layer programmable
//! pixel-art / effects engine (`Simulation -> Pixel-Art -> Compositor -> Adapter`).
//!
//! Zero C dependencies, zero `libvterm`, zero busy-waiting.

pub mod adapter;
pub mod compositor;
pub mod effects;
pub mod pixel_art;
pub mod sim;
pub mod vt;

pub use adapter::{AnsiEmitter, BrailleAdapter, HalfBlockAdapter, OutputAdapter, OutputCell};
pub use compositor::{
    apply_contrast_mitigation, highlight_offset_blend, oklch_to_rgb, rgb_to_oklab,
    CapabilityCheck, CapabilityOutcome, CapabilityReport, Compositor, DisruptionPreset,
    EffectConfig, EffectDeclaration, EffectTelemetry, UserRestrictions,
};
pub use pixel_art::{
    add_blank_margin, blit_inverse_rotated, render_procedural_snowball, ArticulatedMesh,
    PixelSurface, TileDamage,
};
pub use sim::{
    ClockId, ClockSpec, EffectAuthoringContext, EnvEvent, EnvState, MultiClockScheduler,
    Rng, SimWorld,
};
pub use vt::{CellAttrs, CellBgState, GroundTruthCell, Rgb, VtGrid, VtParser};
