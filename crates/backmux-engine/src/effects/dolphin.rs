//! Authentic 8-pose articulated Backmux dolphin ported from
//! `crates/backmux/src/weather/dolphin/body.rs`.
//!
//! Uses `13×8` bitpacked poses around chest pivot `(7, 4)`, `4×4` sub-dot area
//! coverage, continuous `heading` rotation, and curved-spine `bend` unwrapping.
//! Renders a leaping hero pod with waterline foam/splash droplets.
use super::Effect;
use crate::compositor::{EffectDeclaration, VisualOverlay};
use crate::pixel_art::PixelSurface;
use crate::sim::EffectAuthoringContext;
use crate::vt::{Rgb, VtGrid};

pub type Pose = [u16; 8];

/// Bit 12 is the left edge. All poses share chest pivot `(7, 4)`.
pub const DOLPHIN: [Pose; 8] = [
    // 0 Bottom of stroke. Flukes angled back.
    [
        0b0000011000000,
        0b0000001100000,
        0b0000011111000,
        0b0000111110100,
        0b0001111111111,
        0b0011001110000,
        0b1110011000000,
        0b0001000000000,
    ],
    // 1 Lift begins at the tail stock. Flukes trail below.
    [
        0b0000011000000,
        0b0000001100000,
        0b0000011111000,
        0b0000111110100,
        0b0011111111111,
        0b1110001110000,
        0b0010011000000,
        0b0000000000000,
    ],
    // 2 Mid-upstroke. Body extends.
    [
        0b0000011000000,
        0b0000001100000,
        0b0000011111000,
        0b0001111110100,
        0b1111111111111,
        0b0100001110000,
        0b0010011000000,
        0b0000000000000,
    ],
    // 3 Flukes rise and begin to pitch over.
    [
        0b0000011000000,
        0b0000001100000,
        0b1000011111000,
        0b0111111110100,
        0b1001111111111,
        0b0000001110000,
        0b0000011000000,
        0b0000000000000,
    ],
    // 4 Top reversal. Tail arches above the spine.
    [
        0b0000011000000,
        0b1000001100000,
        0b0111111111000,
        0b1100111110100,
        0b0000111111111,
        0b0000001110000,
        0b0000011000000,
        0b0000000000000,
    ],
    // 5 Downstroke begins with blades still high.
    [
        0b0000011000000,
        0b0000001100000,
        0b1100011111000,
        0b0111111110100,
        0b1000111111111,
        0b0000001110000,
        0b0000011000000,
        0b0000000000000,
    ],
    // 6 Mid-downstroke. Tail stock leads the blades.
    [
        0b0000011000000,
        0b0000001100000,
        0b0000011111000,
        0b1101111110100,
        0b0111111111111,
        0b1000001110000,
        0b0000011000000,
        0b0000000000000,
    ],
    // 7 Tail sweeps down and opens for the next lift.
    [
        0b0000011000000,
        0b0000001100000,
        0b0000011111000,
        0b0000111110100,
        0b1111111111111,
        0b0110001110000,
        0b1000011000000,
        0b0000000000000,
    ],
];

/// Sampled articulated dolphin swimmer with curved-spine unwrapping.
#[derive(Clone, Copy, Debug)]
pub struct DolphinBody {
    pub x: f32,
    pub y: f32,
    pub heading: f32,
    pub phase: f32,
    pub bend: f32,
    pub mirrored: bool,
    pub scale: f32,
}

impl DolphinBody {
    /// Emit each covered pixel with area coverage `1..=255`.
    pub fn paint(&self, mut dot: impl FnMut(i32, i32, u8)) {
        let t = self.phase.rem_euclid(1.0) * 8.0;
        let i = t.floor() as usize % 8;
        let (a, b) = (&DOLPHIN[i], &DOLPHIN[(i + 1) % 8]);
        let mix = t.fract();
        let (sin, cos) = self.heading.sin_cos();
        let k = self.bend / 7.0;
        let sign = if self.mirrored { -1.0 } else { 1.0 };
        let inv_scale = 1.0 / self.scale.max(0.25);
        let cx = self.x.round() as i32;
        let cy = self.y.round() as i32;
        let radius = ((if k == 0.0 { 10.0 } else { 13.0 }) * self.scale).ceil() as i32;

        for y in cy - radius..=cy + radius {
            for x in cx - radius..=cx + radius {
                let mut count = [0u32; 2];
                for dy in [-0.375, -0.125, 0.125, 0.375] {
                    for dx in [-0.375, -0.125, 0.125, 0.375] {
                        let u = ((x as f32 - self.x) + dx) * inv_scale;
                        let v = ((y as f32 - self.y) + dy) * inv_scale;
                        let mut along = u * cos + v * sin;
                        let mut across = v * cos - u * sin;
                        if along < 0.0 && k != 0.0 {
                            let p = along * k;
                            let q = 1.0 - across * k;
                            along = p.atan2(q) / k;
                            across = (2.0 * across - k * (u * u + v * v))
                                / (1.0 + (p * p + q * q).sqrt());
                        }
                        let sx = (along + 7.5).floor() as i32;
                        let sy = (across * sign + 4.5).floor() as i32;
                        if (0..13).contains(&sx) && (0..8).contains(&sy) {
                            let bit = 12 - sx;
                            count[0] += ((a[sy as usize] >> bit) & 1) as u32;
                            count[1] += ((b[sy as usize] >> bit) & 1) as u32;
                        }
                    }
                }
                let area = count[0] as f32 * (1.0 - mix) + count[1] as f32 * mix;
                let coverage = (area * (255.0 / 16.0)).round() as u8;
                if coverage != 0 {
                    dot(x, y, coverage);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SplashDrop {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    life: f32,
}

pub struct DolphinEffect {
    pub hero: DolphinBody,
    pub wingman: DolphinBody,
    t: f32,
    world_w: f32,
    world_h: f32,
    splashes: Vec<SplashDrop>,
    prev_above: (bool, bool),
    prev_px: Vec<(usize, usize)>,
}

impl DolphinEffect {
    pub fn new(width_px: usize, height_px: usize) -> Self {
        let w = width_px.max(16) as f32;
        let h = height_px.max(16) as f32;
        Self {
            hero: DolphinBody {
                x: w * 0.30,
                y: h * 0.56,
                heading: -0.45,
                phase: 0.0,
                bend: 0.35,
                mirrored: false,
                scale: 2.2,
            },
            wingman: DolphinBody {
                x: w * 0.68,
                y: h * 0.62,
                heading: std::f32::consts::PI,
                phase: 0.45,
                bend: -0.25,
                mirrored: true,
                scale: 1.35,
            },
            t: 0.0,
            world_w: w,
            world_h: h,
            splashes: Vec::with_capacity(48),
            prev_above: (false, false),
            prev_px: Vec::with_capacity(1024),
        }
    }

    pub fn resize(&mut self, width_px: usize, height_px: usize) {
        self.world_w = width_px.max(16) as f32;
        self.world_h = height_px.max(16) as f32;
        self.prev_px.clear();
    }

    pub fn position(&self) -> (f32, f32) {
        (self.hero.x, self.hero.y)
    }

    fn spawn_splash(&mut self, x: f32, water_y: f32, count: usize) {
        for i in 0..count {
            let spread = (i as f32 / count.max(1) as f32 - 0.5) * 46.0;
            self.splashes.push(SplashDrop {
                x: x + spread * 0.25,
                y: water_y,
                vx: spread,
                vy: -22.0 - ((i * 13) % 24) as f32,
                life: 0.85,
            });
        }
        if self.splashes.len() > 64 {
            let drain = self.splashes.len() - 64;
            self.splashes.drain(..drain);
        }
    }
}

impl Effect for DolphinEffect {
    fn name(&self) -> &'static str { "dolphin" }

    fn declaration(&self) -> EffectDeclaration {
        EffectDeclaration::background_only()
    }

    fn tick(&mut self, ctx: &mut EffectAuthoringContext<'_>) -> bool {
        if ctx.dt_s <= 0.0 {
            return false;
        }
        let dt = ctx.dt_s.min(0.25);
        self.t += dt;
        let w = self.world_w;
        let h = self.world_h;
        let water_y = h * 0.68;

        // Hero leaps in a sweeping breach arc across the viewport.
        let (hx0, hy0) = (self.hero.x, self.hero.y);
        let speed_h = (w * 0.16).max(26.0);
        let h_u = (self.t * 0.20).rem_euclid(1.0);
        self.hero.x = -24.0 + h_u * (w + 48.0);
        self.hero.y = water_y - (self.t * 1.45).sin() * (h * 0.28);
        let h_vx = speed_h;
        let h_vy = -(self.t * 1.45).cos() * (h * 0.28) * 1.45;
        let new_heading = h_vy.atan2(h_vx);
        let omega = (new_heading - self.hero.heading) / dt;
        let speed = (h_vx * h_vx + h_vy * h_vy).sqrt().max(1.0);
        self.hero.heading = new_heading;
        self.hero.bend = (7.0 * omega / speed).clamp(-0.95, 0.95);
        self.hero.mirrored = false;
        self.hero.phase = (self.hero.phase + dt * 1.35).rem_euclid(1.0);

        // Wingman cruises the opposite direction along a graceful loop.
        let w_u = (self.t * 0.14 + 0.35).rem_euclid(1.0);
        let wx = w + 18.0 - w_u * (w + 36.0);
        let wy = water_y - (self.t * 2.1 + 1.4).sin() * (h * 0.18);
        let w_vx = -(w * 0.14).max(18.0);
        let w_vy = -(self.t * 2.1 + 1.4).cos() * (h * 0.18) * 2.1;
        let w_heading = w_vy.atan2(w_vx);
        let w_omega = (w_heading - self.wingman.heading) / dt;
        let w_speed = (w_vx * w_vx + w_vy * w_vy).sqrt().max(1.0);
        self.wingman.x = wx;
        self.wingman.y = wy;
        self.wingman.heading = w_heading;
        self.wingman.bend = (7.0 * w_omega / w_speed).clamp(-0.95, 0.95);
        self.wingman.mirrored = true;
        self.wingman.phase = (self.wingman.phase + dt * 1.85).rem_euclid(1.0);

        let hero_above = self.hero.y < water_y;
        let wing_above = self.wingman.y < water_y;
        if hero_above != self.prev_above.0 && (self.hero.x - hx0).abs() < w * 0.5 && (hy0 - water_y).abs() < h * 0.4 {
            self.spawn_splash(self.hero.x, water_y, 12);
        }
        if wing_above != self.prev_above.1 {
            self.spawn_splash(self.wingman.x, water_y, 8);
        }
        self.prev_above = (hero_above, wing_above);

        for d in &mut self.splashes {
            d.x += d.vx * dt;
            d.y += d.vy * dt;
            d.vy += 88.0 * dt;
            d.life -= dt;
        }
        self.splashes.retain(|d| d.life > 0.0 && d.y <= h);
        true
    }

    fn rasterize(&mut self, surface: &mut PixelSurface, _overlay: &mut VisualOverlay, _vt: &VtGrid) {
        let w = surface.width();
        let h = surface.height();
        for (px, py) in self.prev_px.drain(..) {
            surface.set(px, py, Rgb::BLACK, 0);
        }
        let water_y = (h as f32 * 0.68).round() as isize;
        // Subtle shimmering waterline wave.
        for x in 0..w {
            let ripple = ((x as f32 * 0.09) + self.t * 2.8).sin() * 1.6;
            let y = (water_y + ripple.round() as isize).clamp(0, h as isize - 1) as usize;
            surface.set(x, y, Rgb::new(56, 130, 192), 180);
            self.prev_px.push((x, y));
        }

        // Paint articulated dolphins using authentic 4×4 area coverage.
        let mut draw_body = |body: &DolphinBody, top: Rgb, belly: Rgb| {
            body.paint(|px, py, cov| {
                if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 || cov < 48 {
                    return;
                }
                let below = py > water_y as i32;
                let tint = if (py as f32) < body.y { top } else { belly };
                let c = if below {
                    Rgb::new(tint.r / 2, (tint.g as u16 * 3 / 4) as u8, tint.b)
                } else {
                    tint
                };
                surface.set(px as usize, py as usize, c, cov);
                self.prev_px.push((px as usize, py as usize));
            });
        };
        draw_body(&self.wingman, Rgb::new(88, 166, 224), Rgb::new(158, 212, 240));
        draw_body(&self.hero, Rgb::new(118, 198, 248), Rgb::new(212, 238, 255));

        for d in &self.splashes {
            let px = d.x.round() as isize;
            let py = d.y.round() as isize;
            if px >= 0 && py >= 0 && px < w as isize && py < h as isize {
                let a = (d.life.clamp(0.0, 1.0) * 255.0) as u8;
                surface.set(px as usize, py as usize, Rgb::new(210, 240, 255), a);
                self.prev_px.push((px as usize, py as usize));
            }
        }
    }

    fn active_objects(&self) -> usize { 2 + self.splashes.len() }
    fn dormant_objects(&self) -> usize { 0 }
}
