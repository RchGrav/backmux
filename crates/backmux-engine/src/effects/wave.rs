//! Smooth diagonal grayscale background wave writing strictly to `bg_pixels`.
//!
//! Demonstrates continuous background-plane effects: as the gray wave crest
//! passes behind gray text, `Compositor` temporarily whitens the text foreground
//! for legibility and restores its original color from `VtGrid` once it passes.
use super::Effect;
use crate::compositor::{EffectDeclaration, VisualOverlay};
use crate::pixel_art::PixelSurface;
use crate::sim::EffectAuthoringContext;
use crate::vt::{Rgb, VtGrid};

pub struct WaveEffect {
    phase: f32,
    speed: f32,
    prev_band: Vec<(usize, usize)>,
}

impl WaveEffect {
    pub fn new() -> Self {
        Self {
            phase: 0.0,
            speed: 0.48,
            prev_band: Vec::new(),
        }
    }
}

impl Default for WaveEffect {
    fn default() -> Self {
        Self::new()
    }
}

impl Effect for WaveEffect {
    fn name(&self) -> &'static str { "wave" }

    fn declaration(&self) -> EffectDeclaration {
        EffectDeclaration::background_only()
    }

    fn tick(&mut self, ctx: &mut EffectAuthoringContext<'_>) -> bool {
        let dt = ctx.dt_s.clamp(0.001, 0.25);
        self.phase = (self.phase + dt * self.speed).rem_euclid(1.0);
        true
    }

    fn rasterize(&mut self, surface: &mut PixelSurface, _overlay: &mut VisualOverlay, _vt: &VtGrid) {
        for &(x, y) in &self.prev_band {
            surface.set_bg(x, y, Rgb::BLACK, 0);
        }
        self.prev_band.clear();

        let w = surface.width();
        let h = surface.height();
        let span = (w as f32 * 0.28).max(12.0);
        let center = -span + self.phase * (w as f32 + h as f32 * 0.55 + span * 2.0);

        for y in 0..h {
            let row_offset = y as f32 * 0.55;
            let x_lo = (center - span + row_offset).floor().max(0.0) as usize;
            let x_hi = (center + span + row_offset).ceil().min(w as f32) as usize;
            for x in x_lo..x_hi {
                let d = ((x as f32 - row_offset) - center) / span;
                if d.abs() >= 1.0 {
                    continue;
                }
                let crest = (d * std::f32::consts::FRAC_PI_2).cos().powi(2);
                let luma = (28.0 + 92.0 * crest).round().clamp(0.0, 122.0) as u8;
                surface.set_bg(x, y, Rgb::new(luma, luma + 1, luma + 3), 255);
                self.prev_band.push((x, y));
            }
        }
    }

    fn active_objects(&self) -> usize { 1 }
    fn dormant_objects(&self) -> usize { 0 }
}
