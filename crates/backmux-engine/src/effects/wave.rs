//! Smooth `C¹` quintic-eased OKLab diagonal background wave.
//!
//! Eliminates hard white-to-black jumps by tapering luminance smoothly down to
//! the ambient background floor across the full feathered wave envelope, keeping
//! white text crisp and readable via compositor-aware feathered suppression.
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

#[inline]
fn quintic_smooth(t: f32) -> f32 {
    let u = t.clamp(0.0, 1.0);
    u * u * u * (u * (u * 6.0 - 15.0) + 10.0)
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
            speed: 0.30,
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
        let span = (w as f32 * 0.42).max(24.0);
        let center = -span + self.phase * (w as f32 + h as f32 * 0.42 + span * 2.0);
        let (floor_luma, peak_luma) = match self.mode {
            WaveMode::White => (18.0f32, 255.0f32),
            WaveMode::Gray => (16.0f32, 136.0f32),
        };

        for y in 0..h {
            let row_offset = y as f32 * 0.42;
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
                self.row_buf.clear();
                for x in new_lo..new_hi {
                    let norm = (((x as f32 - row_offset) - center) / span).abs();
                    // Continuous C² quintic envelope (zero slope & zero curvature at edges and peak).
                    let env = quintic_smooth(1.0 - norm);
                    let luma = (floor_luma + (peak_luma - floor_luma) * env)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    let alpha = (env * 255.0).round().clamp(0.0, 255.0) as u8;
                    let color = match self.mode {
                        WaveMode::White if luma >= 253 => Rgb::WHITE,
                        WaveMode::White => Rgb::new(luma, luma, luma.saturating_add(2)),
                        WaveMode::Gray => Rgb::new(luma, luma.saturating_add(2), luma.saturating_add(6)),
                    };
                    self.row_buf.push((color, alpha));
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
