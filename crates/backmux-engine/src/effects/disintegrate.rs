//! `VtGrid`-sampling Disintegrate & Reform effect.
//!
//! Peels actual terminal letters into sub-cell Braille pixel shards on a
//! sweeping wind wave, swirls them across the viewport, and springs every
//! particle home to reform exact crisp text while leaving `VtGrid` untouched.
use super::text_particles::{lerp_rgb, rasterize_particles, sample_vt_cells, GlyphParticle};
use super::Effect;
use crate::compositor::{EffectDeclaration, VisualOverlay};
use crate::pixel_art::PixelSurface;
use crate::sim::EffectAuthoringContext;
use crate::vt::{Rgb, VtGrid};

const CYCLE_S: f32 = 7.5;

pub struct DisintegrateEffect {
    particles: Vec<GlyphParticle>,
    target_row: usize,
    row_span: usize,
    elapsed: f32,
    prev_px: Vec<(usize, usize)>,
    sampled_dims: (usize, usize),
}

impl DisintegrateEffect {
    pub fn new(target_row: usize) -> Self {
        Self {
            particles: Vec::new(),
            target_row,
            row_span: 6,
            elapsed: 0.0,
            prev_px: Vec::with_capacity(2048),
            sampled_dims: (0, 0),
        }
    }

    pub fn invalidate(&mut self) {
        self.sampled_dims = (0, 0);
        self.particles.clear();
        self.prev_px.clear();
        self.elapsed = 0.0;
    }

    pub fn particle_count(&self) -> usize {
        self.particles.len()
    }

    fn step_particles(&mut self, dt: f32, w: f32) {
        let phase = self.elapsed;
        let ember = Rgb::new(252, 184, 96);
        for p in &mut self.particles {
            let sweep_delay = (p.home_x / w) * 1.4;
            if phase < 3.6 {
                // Phase 1: peel off left-to-right into wind turbulence.
                if phase >= sweep_delay {
                    if !p.active {
                        p.active = true;
                        p.vx = 46.0 + (p.phase.sin() * 14.0);
                        p.vy = -12.0 + (p.phase.cos() * 16.0);
                    }
                    let swirl_x = 28.0 + (phase * 3.1 + p.phase).sin() * 28.0;
                    let swirl_y = (phase * 2.4 + p.phase * 1.7).cos() * 18.0;
                    p.vx += (swirl_x - p.vx) * (dt * 2.4).min(1.0);
                    p.vy += (swirl_y - p.vy) * (dt * 2.4).min(1.0);
                    p.x += p.vx * dt;
                    p.y += p.vy * dt;
                    let age = ((phase - sweep_delay) * 0.6).clamp(0.0, 1.0);
                    p.cur_color = lerp_rgb(p.orig_color, ember, age);
                }
            } else if phase < 6.4 {
                // Phase 2: damped spring pulls every shard smoothly home to reform text.
                let dx = p.home_x - p.x;
                let dy = p.home_y - p.y;
                p.vx += (dx * 24.0 - p.vx * 6.5) * dt;
                p.vy += (dy * 24.0 - p.vy * 6.5) * dt;
                p.x += p.vx * dt;
                p.y += p.vy * dt;
                let d = (dx * dx + dy * dy).sqrt();
                p.cur_color = lerp_rgb(p.orig_color, ember, (d / 45.0).clamp(0.0, 1.0));
                if d < 0.35 && p.vx.abs() < 1.5 && p.vy.abs() < 1.5 {
                    p.x = p.home_x;
                    p.y = p.home_y;
                    p.vx = 0.0;
                    p.vy = 0.0;
                    p.active = false;
                    p.cur_color = p.orig_color;
                }
            } else {
                // Phase 3: crisp reformed hold.
                p.x = p.home_x;
                p.y = p.home_y;
                p.vx = 0.0;
                p.vy = 0.0;
                p.active = false;
                p.cur_color = p.orig_color;
            }
        }
    }
}

impl Effect for DisintegrateEffect {
    fn name(&self) -> &'static str { "disintegrate" }

    fn declaration(&self) -> EffectDeclaration {
        EffectDeclaration {
            can_background_animation: true,
            can_foreground_adjustment: true,
            can_visual_text_displacement: true,
            can_visual_text_disintegration: true,
            can_passthrough_transparency: true,
            can_contrast_mitigation: true,
            can_highlight_offset: true,
            ..Default::default()
        }
    }

    fn tick(&mut self, ctx: &mut EffectAuthoringContext<'_>) -> bool {
        if ctx.dt_s <= 0.0 {
            return false;
        }
        let dt = ctx.dt_s.min(0.25);
        self.elapsed = (self.elapsed + dt).rem_euclid(CYCLE_S);
        let w = ctx.world.width_px.max(16.0);
        self.step_particles(dt, w);
        true
    }

    fn rasterize(&mut self, surface: &mut PixelSurface, overlay: &mut VisualOverlay, vt: &VtGrid) {
        let dims = (vt.rows(), vt.cols());
        if self.sampled_dims != dims || self.particles.is_empty() {
            let start = self.target_row.min(vt.rows().saturating_sub(1));
            let end = (start + self.row_span).min(vt.rows().saturating_sub(1));
            let (pts, _) = sample_vt_cells(vt, start, end, 2200);
            self.particles = pts;
            self.sampled_dims = dims;
            if self.elapsed > 0.0 {
                let dt = self.elapsed.min(0.25);
                self.step_particles(dt, surface.width().max(16) as f32);
            }
        }
        rasterize_particles(&self.particles, &mut self.prev_px, surface, overlay, false);
    }

    fn active_objects(&self) -> usize {
        self.particles.iter().filter(|p| p.active).count()
    }
    fn dormant_objects(&self) -> usize {
        self.particles.iter().filter(|p| !p.active).count()
    }
}
