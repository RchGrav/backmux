//! Programmable Layer 1/2 effects built on top of `SimWorld` and `PixelSurface`.
//! None of these effects know about Braille characters or terminal cell grids.
pub mod disintegrate;
pub mod dolphin;
pub mod snow;
pub mod snowball;
pub mod wave;

pub use disintegrate::DisintegrateEffect;
pub use dolphin::DolphinEffect;
pub use snow::SnowEffect;
pub use snowball::SnowballEffect;
pub use wave::{WaveEffect, WaveMode};

use crate::compositor::{EffectDeclaration, VisualOverlay};
use crate::pixel_art::PixelSurface;
use crate::sim::EffectAuthoringContext;
use crate::vt::VtGrid;

/// Unified programmable effect interface (`Simulation -> Pixel-Art`).
pub trait Effect {
    fn name(&self) -> &'static str;
    fn declaration(&self) -> EffectDeclaration;
    /// Advance simulation state. Returns `true` if visual state changed.
    fn tick(&mut self, ctx: &mut EffectAuthoringContext<'_>) -> bool;
    /// Rasterize current state into `surface` (in virtual pixel coordinates).
    fn rasterize(&mut self, surface: &mut PixelSurface, overlay: &mut VisualOverlay, vt: &VtGrid);
    fn active_objects(&self) -> usize;
    fn dormant_objects(&self) -> usize;
}
