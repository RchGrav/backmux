//! Continuous-coordinate snowfall with a dormant 1D height-profile snowbank.
//!
//! When active flakes finish settling into the snowbank and precipitation stops,
//! `SnowEffect` disables its simulation clocks and performs zero recurring
//! simulation or rasterization work (`active_objects == 0`).
use super::Effect;
use crate::compositor::{EffectDeclaration, VisualOverlay};
use crate::pixel_art::PixelSurface;
use crate::sim::{ClockId, EffectAuthoringContext, SurfaceQuery};
use crate::vt::{Rgb, VtGrid};

#[derive(Clone, Copy, Debug)]
struct Flake {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    radius: f32,
    brightness: u8,
}

pub struct SnowEffect {
    width_px: usize,
    height_px: usize,
    flakes: Vec<Flake>,
    /// 1D height profile: height in pixels above the bottom edge.
    bank_heights: Vec<f32>,
    bank_dirty: bool,
    flakes_dirty: bool,
    spawning: bool,
    target_flakes: usize,
    settled_columns: usize,
    prev_positions: Vec<(usize, usize)>,
}

impl SnowEffect {
    pub fn new(width_px: usize, height_px: usize, target_flakes: usize) -> Self {
        let w = width_px.max(1);
        let h = height_px.max(1);
        Self {
            width_px: w,
            height_px: h,
            flakes: Vec::with_capacity(target_flakes.min(256)),
            bank_heights: vec![0.0; w],
            bank_dirty: false,
            flakes_dirty: false,
            spawning: true,
            target_flakes,
            settled_columns: 0,
            prev_positions: Vec::with_capacity(target_flakes.min(256)),
        }
    }

    pub fn spawn_single(&mut self, x: f32, y: f32, vx: f32, vy: f32) {
        self.spawning = false;
        self.target_flakes = 1;
        self.flakes.clear();
        self.flakes.push(Flake {
            x: x.clamp(0.0, (self.width_px - 1) as f32),
            y: y.clamp(0.0, (self.height_px - 1) as f32),
            vx,
            vy,
            radius: 1.0,
            brightness: 238,
        });
        self.flakes_dirty = true;
    }

    pub fn stop_spawning(&mut self) {
        self.spawning = false;
    }

    pub fn settle_all_now(&mut self) {
        self.spawning = false;
        let drained = std::mem::take(&mut self.flakes);
        for f in drained {
            self.deposit(f.x, 1.5);
        }
        self.flakes_dirty = true;
        self.bank_dirty = true;
    }

    pub fn is_dormant(&self) -> bool {
        !self.spawning && self.flakes.is_empty() && !self.bank_dirty && !self.flakes_dirty
    }

    pub fn bank_height_at(&self, x: usize) -> f32 {
        self.bank_heights.get(x).copied().unwrap_or(0.0)
    }

    fn deposit(&mut self, x: f32, amount: f32) {
        let idx = (x.round() as isize).clamp(0, (self.width_px - 1) as isize) as usize;
        let max_h = (self.height_px as f32 * 0.18).max(4.0);
        for d in -2isize..=2 {
            let i = idx as isize + d;
            if i < 0 || i >= self.width_px as isize {
                continue;
            }
            let w = match d.abs() {
                0 => 1.0,
                1 => 0.65,
                _ => 0.3,
            };
            let cell = &mut self.bank_heights[i as usize];
            if *cell == 0.0 {
                self.settled_columns += 1;
            }
            *cell = (*cell + amount * w).min(max_h);
        }
        self.bank_dirty = true;
    }
}

impl SurfaceQuery for SnowEffect {
    fn floor_y_at(&self, x: f32) -> f32 {
        let idx = (x.round() as isize).clamp(0, (self.width_px - 1) as isize) as usize;
        (self.height_px as f32 - 1.0) - self.bank_heights[idx]
    }
}

impl Effect for SnowEffect {
    fn name(&self) -> &'static str { "snow" }

    fn declaration(&self) -> EffectDeclaration {
        EffectDeclaration::background_only()
    }

    fn tick(&mut self, ctx: &mut EffectAuthoringContext<'_>) -> bool {
        let env = ctx.env();
        let cap = self.target_flakes.min(ctx.world.max_active_objects);

        if self.spawning && env.precipitation_rate > 0.0 && self.flakes.len() < cap {
            let spawn_n = (cap - self.flakes.len()).min(2);
            for _ in 0..spawn_n {
                let x = ctx.rng_f32(0.0, self.width_px as f32);
                let y = ctx.rng_f32(0.0, 4.0);
                let vy = ctx.rng_f32(14.0, 28.0) * (0.6 + 0.6 * env.precipitation_rate);
                let vx = ctx.rng_f32(-4.0, 4.0);
                let b = (205.0 + ctx.rng_f32(0.0, 45.0)) as u8;
                self.flakes.push(Flake {
                    x,
                    y,
                    vx,
                    vy,
                    radius: 1.0,
                    brightness: b,
                });
            }
        }

        if self.flakes.is_empty() && !self.bank_dirty && !self.flakes_dirty {
            // Truly dormant: zero recurring simulation work.
            ctx.world.scheduler.set_enabled(ClockId::SlowSnowfall, false, ctx.now_ms);
            ctx.world.scheduler.set_enabled(ClockId::CollisionSubstep, false, ctx.now_ms);
            return false;
        }

        if ctx.dt_s <= 0.0 {
            return false;
        }
        let dt = ctx.dt_s.min(0.25);
        let wind = env.wind_x;
        let w_f = self.width_px as f32;
        let mut i = 0;
        let mut moved = false;

        while i < self.flakes.len() {
            let mut f = self.flakes[i];
            f.x = (f.x + (f.vx + wind * 0.25) * dt).rem_euclid(w_f);
            f.y += f.vy * dt;
            let floor = self.floor_y_at(f.x);
            moved = true;
            if f.y >= floor {
                self.deposit(f.x, f.radius * 0.8);
                if self.spawning && env.precipitation_rate > 0.0 {
                    f.x = ctx.rng_f32(0.0, w_f);
                    f.y = 0.0;
                    self.flakes[i] = f;
                    i += 1;
                } else {
                    self.flakes.swap_remove(i);
                }
            } else {
                self.flakes[i] = f;
                i += 1;
            }
        }

        self.flakes_dirty = moved || self.flakes_dirty;
        moved || self.bank_dirty
    }

    fn rasterize(&mut self, surface: &mut PixelSurface, _overlay: &mut VisualOverlay, _vt: &VtGrid) {
        if !self.flakes_dirty && !self.bank_dirty {
            return;
        }

        // Erase only previous flake pixels (O(active_flakes), NOT O(width * height)).
        for idx in 0..self.prev_positions.len() {
            let (px, py) = self.prev_positions[idx];
            let x = px.min(surface.width() - 1);
            let h_bank = self.bank_height_at(x);
            let bank_top = (surface.height() as f32 - h_bank) as usize;
            if h_bank == 0.0 || py < bank_top {
                surface.set(px, py, Rgb::BLACK, 0);
            }
        }
        self.prev_positions.clear();

        // Draw active flakes.
        for f in &self.flakes {
            let px = (f.x.round() as isize).clamp(0, surface.width() as isize - 1) as usize;
            let py = (f.y.round() as isize).clamp(0, surface.height() as isize - 1) as usize;
            let c = Rgb::new(f.brightness.saturating_sub(14), f.brightness.saturating_sub(6), f.brightness);
            surface.set(px, py, c, 255);
            self.prev_positions.push((px, py));
        }

        // Redraw 1D snowbank only when modified.
        if self.bank_dirty {
            let h = surface.height();
            for x in 0..self.width_px.min(surface.width()) {
                let bh = self.bank_heights[x].ceil() as usize;
                let y0 = h.saturating_sub(bh);
                for y in y0..h {
                    let shade = if y == y0 { 236 } else { 196 };
                    surface.set(x, y, Rgb::new(shade - 12, shade - 4, shade), 255);
                }
            }
            self.bank_dirty = false;
        }

        self.flakes_dirty = false;
    }

    fn active_objects(&self) -> usize {
        self.flakes.len()
    }

    fn dormant_objects(&self) -> usize {
        self.settled_columns
    }
}
