//! Layer 3: Compositor with OKLab contrast mitigation, explicit-black
//! exception, Dynamic Blacklist permissions, non-destructive overlays, and telemetry.
mod color;
mod compose;
mod damage;
mod permissions;
mod suppression;
mod telemetry;

pub use color::{
    apply_contrast_mitigation, apply_contrast_mitigation_policy, highlight_offset_blend,
    oklch_to_rgb, rgb_to_oklab, suppress_bg_lightness, Oklab, SHADE_DELTA_L,
};
pub use compose::{CompositedCell, Compositor, VisualOverlay};
pub use permissions::{
    Capability, CapabilityCheck, CapabilityOutcome, CapabilityReport, DisruptionPreset,
    EffectConfig, EffectDeclaration, UserRestrictions,
};
pub use telemetry::EffectTelemetry;
