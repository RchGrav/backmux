//! Smooth diagonal background wave writing strictly to `bg_pixels`.
//!
//! Uses per-row span diffing, a single angle-stepped oscillator per row
//! (`cos(d*pi/2)^2 == 0.5 + 0.5*cos(d*pi)`), and span-batched `write_bg_span`
//! writes so overlapping plateau pixels short-circuit without false damage.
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
    prev_spans: Vec<(usize, usize)>,
    row_buf: Vec<(Rgb, u8)>,
    last_dims: (usize, usize),
}

impl WaveEffect {
    pub fn new() -> Self {
        Self {
            phase: 0.0,
            speed: 0.36,
            mode: WaveMode::White,
            prev_spans: Vec::new(),
            row_buf: Vec::new(),
            last_dims: (0, 0),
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
        let w = surface.width();
        let h = surface.height();
        if self.last_dims != (w, h) {
            self.prev_spans.clear();
            self.prev_spans.resize(h, (0, 0));
            self.row_buf.reserve(w);
            self.last_dims = (w, h);
        }
        let span = (w as f32 * 0.34).max(16.0);
        let center = -span + self.phase * (w as f32 + h as f32 * 0.45 + span * 2.0);
        let (base_luma, amp_luma) = match self.mode {
            WaveMode::White => (140.0f32, 115.0f32),
            WaveMode::Gray => (28.0f32, 96.0f32),
        };
        let (sin_step, cos_step) = (std::f64::consts::PI / span as f64).sin_cos();

        for y in 0..h {
            let row_offset = y as f32 * 0.45;
            let raw_lo = (center - span + row_offset).floor().max(0.0) as usize;
            let raw_hi = (center + span + row_offset).ceil().min(w as f32) as usize;
            let (old_lo, old_hi) = self.prev_spans[y];

            let mut new_lo = raw_lo;
            while new_lo < raw_hi && (((new_lo as f32 - row_offset) - center) / span).abs() >= 1.0 {
                new_lo += 1;
            }
            let mut new_hi = raw_hi;
            while new_hi > new_lo
                && ((((new_hi - 1) as f32 - row_offset) - center) / span).abs() >= 1.0
            {
                new_hi -= 1;
            }

            if new_lo < new_hi {
                let d0 = (((new_lo as f32 - row_offset) - center) / span) as f64;
                let (mut s, mut c) = (d0 * std::f64::consts::PI).sin_cos();
                self.row_buf.clear();
                for _ in new_lo..new_hi {
                    let crest = (0.5 + 0.5 * c) as f32;
                    let luma = (base_luma + amp_luma * crest).round().clamp(0.0, 255.0) as u8;
                    let color = match self.mode {
                        WaveMode::White if luma >= 252 => Rgb::WHITE,
                        WaveMode::White => Rgb::new(luma, luma, luma),
                        WaveMode::Gray => Rgb::new(luma, luma.saturating_add(1), luma.saturating_add(3)),
                    };
                    self.row_buf.push((color, 255));
                    let nc = c * cos_step - s * sin_step;
                    s = s * cos_step + c * sin_step;
                    c = nc;
                }
                surface.write_bg_span(new_lo, y, &self.row_buf);
            }

            if old_lo < old_hi {
                if new_lo >= new_hi {
                    for x in old_lo..old_hi {
                        surface.set_bg(x, y, Rgb::BLACK, 0);
                    }
                } else {
                    for x in old_lo..new_lo.min(old_hi) {
                        surface.set_bg(x, y, Rgb::BLACK, 0);
                    }
                    for x in new_hi.max(old_lo)..old_hi {
                        surface.set_bg(x, y, Rgb::BLACK, 0);
                    }
                }
            }
            self.prev_spans[y] = if new_lo < new_hi { (new_lo, new_hi) } else { (0, 0) };
        }
    }

    fn active_objects(&self) -> usize { 1 }
    fn dormant_objects(&self) -> usize { 0 }
}
