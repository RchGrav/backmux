//! Permission-gated visual text displacement and particle disintegration.
//! Leaves the underlying `VtGrid` ground truth completely intact.
use super::Effect;
use crate::compositor::{EffectDeclaration, VisualOverlay};
use crate::pixel_art::PixelSurface;
use crate::sim::EffectAuthoringContext;
use crate::vt::{Rgb, VtGrid};

#[derive(Clone, Copy, Debug)]
struct TextParticle {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    life_s: f32,
    color: Rgb,
}

pub struct DisintegrateEffect {
    particles: Vec<TextParticle>,
    target_row: usize,
    wave_phase: f32,
    prev_px: Vec<(usize, usize)>,
    seeded: bool,
}

impl DisintegrateEffect {
    pub fn new(target_row: usize) -> Self {
        Self {
            particles: Vec::new(),
            target_row,
            wave_phase: 0.0,
            prev_px: Vec::new(),
            seeded: false,
        }
    }

    pub fn particle_count(&self) -> usize {
        self.particles.len()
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
        self.wave_phase = (self.wave_phase + dt * 3.0).rem_euclid(std::f32::consts::TAU);
        if !self.seeded {
            for i in 0..24 {
                let x = ctx.rng_f32(ctx.world.width_px * 0.2, ctx.world.width_px * 0.7);
                let y = (self.target_row * 4) as f32 + ctx.rng_f32(0.0, 4.0);
                self.particles.push(TextParticle {
                    x,
                    y,
                    vx: ctx.rng_f32(-10.0, 14.0),
                    vy: ctx.rng_f32(8.0, 26.0),
                    life_s: 1.5 + (i as f32) * 0.08,
                    color: Rgb::new(248, 204, 118),
                });
            }
            self.seeded = true;
        }
        let w = ctx.world.width_px;
        let h = ctx.world.height_px;
        for p in &mut self.particles {
            p.x = (p.x + p.vx * dt).rem_euclid(w);
            p.y += p.vy * dt;
            p.life_s -= dt;
            if p.y >= h || p.life_s <= 0.0 {
                p.y = (self.target_row * 4) as f32;
                p.life_s = 2.0;
            }
        }
        true
    }

    fn rasterize(&mut self, surface: &mut PixelSurface, overlay: &mut VisualOverlay, vt: &VtGrid) {
        for (px, py) in self.prev_px.drain(..) {
            surface.set(px, py, Rgb::BLACK, 0);
        }
        for p in &self.particles {
            let px = (p.x.round() as isize).clamp(0, surface.width() as isize - 1) as usize;
            let py = (p.y.round() as isize).clamp(0, surface.height() as isize - 1) as usize;
            surface.set(px, py, p.color, 255);
            self.prev_px.push((px, py));
        }

        let shift = (self.wave_phase.sin() * 2.0).round() as i32;
        if self.target_row < vt.rows() {
            overlay.row_shift.push((self.target_row, shift));
            for c in 2..vt.cols().min(10) {
                if let Some(cell) = vt.get(self.target_row, c) {
                    if cell.ch != ' ' {
                        overlay.hidden_cells.push((self.target_row, c));
                    }
                }
            }
        }
    }

    fn active_objects(&self) -> usize { self.particles.len() }
    fn dormant_objects(&self) -> usize { 0 }
}
