//! `VtGrid`-sampling Galaxy Vortex & Reform effect.
//!
//! Pulls terminal letters into a swirling 2-arm spiral galaxy around the screen
//! center with differential orbital velocity and starlight coloring, then
//! gracefully unwinds every shard back into exact crisp text.
use super::text_particles::{lerp_rgb, rasterize_particles, sample_vt_cells, GlyphParticle};
use super::Effect;
use crate::compositor::{EffectDeclaration, VisualOverlay};
use crate::pixel_art::PixelSurface;
use crate::sim::EffectAuthoringContext;
use crate::vt::{Rgb, VtGrid};

const CYCLE_S: f32 = 9.0;

pub struct GalaxyEffect {
    particles: Vec<GlyphParticle>,
    elapsed: f32,
    prev_px: Vec<(usize, usize)>,
    sampled_dims: (usize, usize),
}

impl GalaxyEffect {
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

impl Default for GalaxyEffect {
    fn default() -> Self {
        Self::new()
    }
}

impl Effect for GalaxyEffect {
    fn name(&self) -> &'static str { "galaxy" }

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
        let cx = ctx.world.width_px * 0.5;
        let cy = ctx.world.height_px * 0.48;
        let max_r = cx.min(cy).max(16.0) * 0.85;
        let core_gold = Rgb::new(255, 224, 150);
        let arm_blue = Rgb::new(124, 178, 255);

        for (idx, p) in self.particles.iter_mut().enumerate() {
            if self.elapsed < 5.2 {
                p.active = true;
                let arm = if idx & 1 == 0 { 0.0 } else { std::f32::consts::PI };
                let u = ((idx as f32 * 0.618_034) % 1.0).powf(0.75);
                let target_r = 4.0 + u * max_r;
                let spin = self.elapsed * (2.6 - u * 1.45);
                let theta = arm + u * 4.4 + spin;
                let tx = cx + theta.cos() * target_r * 1.35;
                let ty = cy + theta.sin() * target_r * 0.68;
                let pull = (self.elapsed * 0.9).clamp(0.0, 1.0) * 5.2;
                p.vx += ((tx - p.x) * pull - p.vx * 3.8) * dt;
                p.vy += ((ty - p.y) * pull - p.vy * 3.8) * dt;
                p.x += p.vx * dt;
                p.y += p.vy * dt;
                let star = lerp_rgb(core_gold, arm_blue, u);
                p.cur_color = lerp_rgb(p.orig_color, star, (self.elapsed * 0.6).clamp(0.0, 0.92));
            } else if self.elapsed < 8.0 {
                let dx = p.home_x - p.x;
                let dy = p.home_y - p.y;
                p.vx += (dx * 26.0 - p.vx * 6.8) * dt;
                p.vy += (dy * 26.0 - p.vy * 6.8) * dt;
                p.x += p.vx * dt;
                p.y += p.vy * dt;
                let d = (dx * dx + dy * dy).sqrt();
                p.cur_color = lerp_rgb(p.orig_color, arm_blue, (d / 60.0).clamp(0.0, 1.0));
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
