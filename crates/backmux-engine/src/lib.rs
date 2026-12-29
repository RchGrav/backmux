//! Standalone pure-Rust virtual-TTY compositor and 4-layer programmable
//! pixel-art / effects engine (`Simulation -> Pixel-Art -> Compositor -> Adapter`).
//!
//! Zero C dependencies, zero `libvterm`, zero busy-waiting.

#[cfg(not(target_has_atomic = "64"))]
pub(crate) use portable_atomic::AtomicU64;
#[cfg(target_has_atomic = "64")]
pub(crate) use std::sync::atomic::AtomicU64;

pub mod adapter;
pub mod compositor;
pub mod effects;
pub mod pixel_art;
pub mod sim;
pub mod snow_scene;
pub mod vt;

pub use adapter::{AnsiEmitter, BrailleAdapter, HalfBlockAdapter, OutputAdapter, OutputCell};
pub use compositor::{
    apply_contrast_mitigation, apply_contrast_mitigation_policy, highlight_offset_blend,
    oklch_to_rgb, rgb_to_oklab, CapabilityCheck, CapabilityOutcome, CapabilityReport, Compositor,
    DisruptionPreset, EffectConfig, EffectDeclaration, EffectTelemetry, UserRestrictions,
};
pub use pixel_art::{
    add_blank_margin, blit_inverse_rotated, render_procedural_snowball, ArticulatedMesh, LayerStack,
    PixelSurface, TileDamage,
};
pub use sim::{
    ClockId, ClockSpec, EffectAuthoringContext, EnvEvent, EnvState, MultiClockScheduler, Rng,
    SimWorld,
};
pub use snow_scene::{
    SgrMouseEvent, SgrMouseParser, SgrMousePhase, SnowSceneEffect, SnowSeverity,
};
pub use vt::{
    char_display_width, CellAttrs, CellBitset, CellBgState, GroundTruthCell, Rgb, TerminalSource,
    VtGrid, VtParser,
};
