//! `VtGrid`-sampling Gravity Collapse & Reform effect.
//!
//! Releases terminal letters into sub-cell pixel shards that fall under gravity,
//! bounce and settle on the floor, then smoothly lift back home to reform text
//! without ever mutating the canonical `VtGrid`.
use super::text_particles::{lerp_rgb, rasterize_particles, sample_vt_cells, GlyphParticle};
use super::Effect;
use crate::compositor::{EffectDeclaration, VisualOverlay};
use crate::pixel_art::PixelSurface;
use crate::sim::EffectAuthoringContext;
use crate::vt::{Rgb, VtGrid};

const CYCLE_S: f32 = 8.0;
const GRAVITY: f32 = 130.0;

pub struct GravityEffect {
    particles: Vec<GlyphParticle>,
    elapsed: f32,
    prev_px: Vec<(usize, usize)>,
    sampled_dims: (usize, usize),
}

impl GravityEffect {
    pub fn new() -> Self {
        Self {
            particles: Vec::new(),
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
}

impl Default for GravityEffect {
    fn default() -> Self {
        Self::new()
    }
}

impl Effect for GravityEffect {
    fn name(&self) -> &'static str { "gravity" }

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
        let floor_y = (ctx.world.height_px - 6.0).max(8.0);
        let max_x = (ctx.world.width_px - 2.0).max(4.0);
        let cool = Rgb::new(150, 210, 255);

        for p in &mut self.particles {
            let release = (p.phase * 0.22).min(1.3);
            if self.elapsed < 4.2 {
                if self.elapsed >= release {
                    if !p.active {
                        p.active = true;
                        p.vx = (p.phase.sin()) * 22.0;
                        p.vy = -8.0 - (p.phase.cos().abs() * 14.0);
                    }
                    p.vy += GRAVITY * dt;
                    p.x = (p.x + p.vx * dt).clamp(0.0, max_x);
                    p.y += p.vy * dt;
                    if p.y >= floor_y {
                        p.y = floor_y;
                        p.vy = -p.vy * 0.42;
                        p.vx *= 0.80;
                    }
                    let fall_t = ((p.y - p.home_y) / floor_y.max(1.0)).clamp(0.0, 1.0);
                    p.cur_color = lerp_rgb(p.orig_color, cool, fall_t * 0.65);
                }
            } else if self.elapsed < 7.0 {
                let dx = p.home_x - p.x;
                let dy = p.home_y - p.y;
                p.vx += (dx * 28.0 - p.vx * 7.0) * dt;
                p.vy += (dy * 28.0 - p.vy * 7.0) * dt;
                p.x += p.vx * dt;
                p.y += p.vy * dt;
                let d = (dx * dx + dy * dy).sqrt();
                p.cur_color = lerp_rgb(p.orig_color, cool, (d / 60.0).clamp(0.0, 1.0));
                if d < 0.35 && p.vx.abs() < 1.5 && p.vy.abs() < 1.5 {
                    p.x = p.home_x;
                    p.y = p.home_y;
                    p.vx = 0.0;
                    p.vy = 0.0;
                    p.active = false;
                    p.cur_color = p.orig_color;
                }
            } else {
                p.x = p.home_x;
                p.y = p.home_y;
                p.vx = 0.0;
                p.vy = 0.0;
                p.active = false;
                p.cur_color = p.orig_color;
            }
        }
        true
    }

    fn rasterize(&mut self, surface: &mut PixelSurface, overlay: &mut VisualOverlay, vt: &VtGrid) {
        let dims = (vt.rows(), vt.cols());
        if self.sampled_dims != dims || self.particles.is_empty() {
            let start = 1.min(vt.rows().saturating_sub(1));
            let end = vt.rows().saturating_sub(1).min(start + 12);
            let (pts, _) = sample_vt_cells(vt, start, end, 2400);
            self.particles = pts;
            self.sampled_dims = dims;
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
