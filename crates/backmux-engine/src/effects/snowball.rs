//! Procedural rotating snowball paired with an inverse-mapped solid color badge.
use super::Effect;
use crate::compositor::{EffectDeclaration, VisualOverlay};
use crate::pixel_art::{add_blank_margin, blit_inverse_rotated, render_procedural_snowball, PixelSurface};
use crate::sim::EffectAuthoringContext;
use crate::vt::{Rgb, VtGrid};

pub struct SnowballEffect {
    badge: PixelSurface,
    cx: f32,
    cy: f32,
    radius: f32,
    angle_rad: f32,
    prev_rect: Option<(usize, usize, usize, usize)>,
}

impl SnowballEffect {
    pub fn new(width_px: usize, height_px: usize) -> Self {
        let mut raw = PixelSurface::new(7, 7);
        for y in 0..7 {
            for x in 0..7 {
                let c = if (x + y) % 2 == 0 {
                    Rgb::new(240, 168, 72)
                } else {
                    Rgb::new(220, 96, 86)
                };
                raw.set(x, y, c, 255);
            }
        }
        Self {
            badge: add_blank_margin(&raw),
            cx: width_px as f32 * 0.72,
            cy: height_px as f32 * 0.56,
            radius: 10.0,
            angle_rad: 0.0,
            prev_rect: None,
        }
    }
}

impl Effect for SnowballEffect {
    fn name(&self) -> &'static str { "snowball" }

    fn declaration(&self) -> EffectDeclaration {
        EffectDeclaration::background_only()
    }

    fn tick(&mut self, ctx: &mut EffectAuthoringContext<'_>) -> bool {
        if ctx.dt_s <= 0.0 {
            return false;
        }
        let dt = ctx.dt_s.min(0.25);
        self.angle_rad = (self.angle_rad + dt * 2.1).rem_euclid(std::f32::consts::TAU);
        true
    }

    fn rasterize(&mut self, surface: &mut PixelSurface, _overlay: &mut VisualOverlay, _vt: &VtGrid) {
        if let Some((x0, y0, w, h)) = self.prev_rect.take() {
            for y in y0..(y0 + h).min(surface.height()) {
                for x in x0..(x0 + w).min(surface.width()) {
                    surface.set(x, y, Rgb::BLACK, 0);
                }
            }
        }
        let bx = (self.cx + self.radius + 14.0).min(surface.width().saturating_sub(10) as f32);
        render_procedural_snowball(surface, self.cx, self.cy, self.radius, self.angle_rad);
        blit_inverse_rotated(surface, &self.badge, bx, self.cy, self.angle_rad, 1.0);

        let x0 = (self.cx - self.radius - 2.0).floor().max(0.0) as usize;
        let y0 = (self.cy - self.radius - 2.0).floor().max(0.0) as usize;
        let x1 = (bx + 9.0).ceil().min(surface.width() as f32) as usize;
        let y1 = (self.cy + self.radius + 2.0).ceil().min(surface.height() as f32) as usize;
        self.prev_rect = Some((x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)));
    }

    fn active_objects(&self) -> usize { 2 }
    fn dormant_objects(&self) -> usize { 0 }
}
