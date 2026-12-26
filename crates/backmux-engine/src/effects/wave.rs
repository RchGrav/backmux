//! Smooth diagonal background wave writing strictly to `bg_pixels`.
//!
//! Supports both a pure white `#FFFFFF` wave (`WaveMode::White`) demonstrating
//! signed polarity + 2D smooth text-region suppression (never darkening white
//! text), and a medium-gray wave (`WaveMode::Gray`) demonstrating gray-text lifting.
use super::Effect;
use crate::compositor::{EffectDeclaration, VisualOverlay};
use crate::pixel_art::PixelSurface;
use crate::sim::EffectAuthoringContext;
use crate::vt::{Rgb, VtGrid};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WaveMode {
    #[default]
    White,
    Gray,
}

pub struct WaveEffect {
    phase: f32,
    speed: f32,
    pub mode: WaveMode,
    prev_band: Vec<(usize, usize)>,
}

impl WaveEffect {
    pub fn new() -> Self {
        Self {
            phase: 0.0,
            speed: 0.36,
            mode: WaveMode::White,
            prev_band: Vec::new(),
        }
    }

    pub fn set_mode(&mut self, mode: WaveMode) {
        self.mode = mode;
    }

    pub fn set_phase(&mut self, phase: f32) {
        self.phase = phase.rem_euclid(1.0);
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
        if ctx.dt_s <= 0.0 {
            return false;
        }
        let dt = ctx.dt_s.min(0.25);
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
        let span = (w as f32 * 0.34).max(16.0);
        let center = -span + self.phase * (w as f32 + h as f32 * 0.45 + span * 2.0);
        let (base_luma, amp_luma) = match self.mode {
            WaveMode::White => (140.0f32, 115.0f32),
            WaveMode::Gray => (28.0f32, 96.0f32),
        };

        for y in 0..h {
            let row_offset = y as f32 * 0.45;
            let x_lo = (center - span + row_offset).floor().max(0.0) as usize;
            let x_hi = (center + span + row_offset).ceil().min(w as f32) as usize;
            for x in x_lo..x_hi {
                let d = ((x as f32 - row_offset) - center) / span;
                if d.abs() >= 1.0 {
                    continue;
                }
                let crest = (d * std::f32::consts::FRAC_PI_2).cos().powi(2);
                let luma = (base_luma + amp_luma * crest).round().clamp(0.0, 255.0) as u8;
                let color = match self.mode {
                    WaveMode::White if luma >= 252 => Rgb::WHITE,
                    WaveMode::White => Rgb::new(luma, luma, luma),
                    WaveMode::Gray => Rgb::new(luma, luma.saturating_add(1), luma.saturating_add(3)),
                };
                surface.set_bg(x, y, color, 255);
                self.prev_band.push((x, y));
            }
        }
    }

    fn active_objects(&self) -> usize { 1 }
    fn dormant_objects(&self) -> usize { 0 }
}
