//! Full interactive snow physics & snowmen engine ported from
//! `Backmux-Snow-Physics-and-Interactions.md` (continuous `f64`, zero Braille
//! dependency in Layer 1, sparse dirty-pixel rasterization into `PixelSurface`).
pub mod ball_physics;
pub mod ball_stacks;
pub mod balls;
pub mod bank_and_slump;
pub mod hand;
pub mod math;
pub mod piles;
pub mod terrain;

pub use balls::{BallId, BallSystem, SnowBall};
pub use bank_and_slump::{ball_radius_from_mass, BaseTug, PlowBank, SnowmanSlump};
pub use hand::HandController;
pub use math::{
    round_js, FixedSnowRng, SgrMouseEvent, SgrMouseParser, SgrMousePhase, SnowRng, SplitMixSnowRng,
    Vec2,
};
pub use piles::{visible_height, SnowPiles, StagedPile};
pub use terrain::LooseDrift;

use crate::compositor::{EffectDeclaration, VisualOverlay};
use crate::effects::Effect;
use crate::pixel_art::PixelSurface;
use crate::sim::EffectAuthoringContext;
use crate::vt::{Rgb, VtGrid};
use std::f64::consts::PI;

/// Weather severity bias coefficients from §3.2.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SnowSeverity {
    Light,
    #[default]
    Ordinary,
    Heavy,
    Blizzard,
}

impl SnowSeverity {
    /// Returns `(density A, speed V, size S, growth G, storm_bias B)`.
    pub const fn coeffs(self) -> (f64, f64, f64, f64, f64) {
        match self {
            Self::Light => (0.50, 0.90, 0.90, 0.50, 0.0),
            Self::Ordinary => (1.00, 1.00, 1.00, 1.00, 0.0),
            Self::Heavy => (1.75, 1.05, 1.08, 1.75, 0.15),
            Self::Blizzard => (3.00, 1.10, 1.10, 2.00, 0.40),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Ordinary => "ordinary",
            Self::Heavy => "heavy",
            Self::Blizzard => "blizzard",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Light => Self::Ordinary,
            Self::Ordinary => Self::Heavy,
            Self::Heavy => Self::Blizzard,
            Self::Blizzard => Self::Light,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Flake {
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    u: f64,
    f: f64,
}

#[derive(Clone, Copy, Debug)]
struct PointerWake {
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    strength: f64,
}

#[derive(Clone, Copy, Debug)]
struct WindWisp {
    x: f64,
    z: f64,
    vx: f64,
    vz: f64,
    seconds_left: f64,
    seed: f64,
}

/// Interactive snow scene operating in logical `8×16 p` cell coordinates
/// (`4 p` per Braille dot on each axis).
pub struct SnowSceneEffect {
    ref_w: f64,
    ref_h: f64,
    pub severity: SnowSeverity,
    pub signed_wind: f64,
    sim_time_s: f64,
    pub drift: LooseDrift,
    pub piles: SnowPiles,
    pub hand: HandController,
    flakes: Vec<Flake>,
    wakes: Vec<PointerWake>,
    wisps: Vec<WindWisp>,
    wake_anchor: Option<(f64, f64, u64)>,
    rng: SplitMixSnowRng,
    prev_pixels: Vec<(usize, usize)>,
}

impl SnowSceneEffect {
    pub fn new(surf_w: usize, surf_h: usize, seed: u64) -> Self {
        let ref_w = (surf_w.max(8) as f64) * 4.0;
        let ref_h = (surf_h.max(8) as f64) * 4.0;
        let w_cols = ref_w.floor() as usize;
        let mut piles = SnowPiles::new();
        piles.fit_box(w_cols);
        piles.fit_ground(w_cols, ref_h);
        let drift = LooseDrift::new((w_cols + 5) as f64, 0.0, 0.0);
        let hand = HandController::new(drift.width);
        let mut scene = Self {
            ref_w,
            ref_h,
            severity: SnowSeverity::Ordinary,
            signed_wind: 0.25,
            sim_time_s: 0.0,
            drift,
            piles,
            hand,
            flakes: Vec::new(),
            wakes: Vec::new(),
            wisps: Vec::new(),
            wake_anchor: None,
            rng: SplitMixSnowRng::new(seed),
            prev_pixels: Vec::with_capacity(4096),
        };
        scene.sync_flake_population();
        scene
    }

    pub fn cycle_severity(&mut self) -> SnowSeverity {
        self.severity = self.severity.next();
        self.signed_wind = match self.severity {
            SnowSeverity::Light => 0.12,
            SnowSeverity::Ordinary => 0.25,
            SnowSeverity::Heavy => 0.55,
            SnowSeverity::Blizzard => 0.92,
        };
        self.sync_flake_population();
        self.severity
    }

    pub fn set_severity(&mut self, sev: SnowSeverity) {
        self.severity = sev;
        self.sync_flake_population();
    }

    pub fn prewarm_seconds(&mut self, secs: f64) {
        let secs = secs.max(0.0);
        self.sim_time_s += secs;
        self.drift.build_up(secs);
        self.piles.grow(secs, self.sim_time_s);
        self.sync_flake_population();
    }

    /// Place a settled 3-tier snowman ready for inspection, plowing, throwing, or base-tugging.
    pub fn spawn_demo_snowman(&mut self, x_frac: f64) {
        let x = (self.ref_w * x_frac.clamp(0.15, 0.85)).round();
        let base_r = ball_radius_from_mass(1300.0);
        let col = (round_js(x) as usize).min(self.drift.width.saturating_sub(1));
        let floor_z = self.drift.floor.get(col).copied().unwrap_or(1.0)
            + self.drift.depth.get(col).copied().unwrap_or(0.0)
            + self.piles.on_box.depth.get(col).copied().unwrap_or(0.0);
        self.hand.balls.make(x, floor_z + base_r, 0.0, 0.0, 1300.0, 0.0, &mut self.drift, &mut self.rng);
        self.hand.balls.make(x, floor_z + base_r + 24.0, 0.0, 0.0, 550.0, 0.0, &mut self.drift, &mut self.rng);
        for _ in 0..45 {
            self.hand.step(0.016, self.ref_h, &mut self.drift, &mut self.piles.on_box, &mut self.rng);
        }
        self.hand.balls.make(x, floor_z + base_r + 44.0, 0.0, 0.0, 250.0, 0.0, &mut self.drift, &mut self.rng);
        for _ in 0..55 {
            self.hand.step(0.016, self.ref_h, &mut self.drift, &mut self.piles.on_box, &mut self.rng);
        }
    }

    /// Launch a snowball from the left side across the scene.
    pub fn throw_demo_snowball(&mut self) {
        let x = self.ref_w * 0.14;
        let z = (self.ref_h * 0.42).max(90.0);
        self.hand.balls.make(x, z, 520.0, 260.0, 480.0, 0.0, &mut self.drift, &mut self.rng);
    }

    /// Feed a terminal SGR mouse event converted into surface pixel coordinates.
    pub fn handle_sgr_mouse(&mut self, ev: SgrMouseEvent, surf_w: usize, surf_h: usize, now_ms: u64, cols: usize, rows: usize) {
        let sx = (ev.col_0 as f64 + 0.5) * (surf_w as f64 / cols.max(1) as f64) * 4.0;
        let sy = (ev.row_0 as f64 + 0.5) * (surf_h as f64 / rows.max(1) as f64) * 4.0;
        let z = self.ref_h - sy;
        self.record_wake(sx, sy, now_ms);

        let entry = self.wake_anchor.is_none();
        self.hand.point(Vec2::new(sx, z), entry, &mut self.drift);

        match ev.phase {
            // Observe secondary button per spec AND allow primary drag in standalone demo.
            SgrMousePhase::Down if ev.button == 2 || ev.button == 0 => {
                if self.hand.can_grab(&self.drift) {
                    self.hand.grab(&mut self.drift, &mut self.rng);
                }
            }
            SgrMousePhase::Up if ev.button == 2 || ev.button == 0 => {
                self.hand.drop(&mut self.drift, &mut self.rng);
            }
            _ => {}
        }
    }

    fn record_wake(&mut self, x: f64, y: f64, now_ms: u64) {
        if let Some((ax, ay, at)) = self.wake_anchor {
            let dt_ms = now_ms.saturating_sub(at);
            if dt_ms <= 250 {
                let dx = x - ax;
                let dy = y - ay;
                let d = dx.hypot(dy);
                if d < 14.0 {
                    return;
                }
                let k = (0.45 + 0.6 * d / (dt_ms as f64 + 1.0)).min(1.25) * (90.0 / d).min(1.0);
                self.wakes.push(PointerWake { x, y, vx: k * dx, vy: k * dy, strength: 1.0 });
                if self.wakes.len() > 160 {
                    let excess = self.wakes.len() - 160;
                    self.wakes.drain(0..excess);
                }
            }
        }
        self.wake_anchor = Some((x, y, now_ms));
    }

    fn sync_flake_population(&mut self) {
        let (a_mult, _, _, _, _) = self.severity.coeffs();
        let target = round_js((self.ref_w * self.ref_h / 11_000.0 * a_mult).min(4000.0)) as usize;
        while self.flakes.len() < target {
            self.flakes.push(Flake {
                x: self.rng.next_f64() * self.ref_w,
                y: self.rng.next_f64() * self.ref_h,
                vx: 0.0,
                vy: 0.0,
                u: self.rng.next_f64().powf(1.6),
                f: self.rng.next_f64() * 7.0,
            });
        }
        if self.flakes.len() > target {
            self.flakes.truncate(target);
        }
    }

    fn sample_wake(&self, x: f64, y: f64) -> (f64, f64) {
        let (mut sx, mut sy) = (0.0, 0.0);
        let denom = 105.0 * 105.0;
        for w in &self.wakes {
            let dx = x - w.x;
            let dy = y - w.y;
            if dx.abs() > 315.0 || dy.abs() > 315.0 {
                continue;
            }
            let wt = w.strength * (-(dx * dx + dy * dy) / (2.0 * denom)).exp();
            let spin = (w.vx * dy - w.vy * dx) / denom;
            sx += wt * (w.vx - spin * dy);
            sy += wt * (w.vy + spin * dx);
        }
        let scale = (1.0f64.hypot(sx.hypot(sy) / 340.0)) / 0.4;
        (sx / scale, sy / scale)
    }

    fn step_scene(&mut self, dt: f64) {
        let (_, v_mult, _, g_rate, storm_bias) = self.severity.coeffs();
        let w_len = self.drift.width;

        // Decay wakes.
        self.wakes.retain_mut(|w| {
            w.strength *= (-dt / 1.05).exp();
            w.strength > 0.03
        });

        let old_pile = self.piles.on_box.depth.clone();
        self.hand.step(dt, self.ref_h, &mut self.drift, &mut self.piles.on_box, &mut self.rng);
        self.sim_time_s += dt;
        let dt_grow = dt * g_rate;
        self.drift.build_up(dt_grow);
        self.piles.grow(dt_grow, self.sim_time_s);
        self.hand.balls.sink_with_pile(&old_pile, &self.drift, &self.piles.on_box);

        let rh = self.ref_h;
        self.piles.step_grains(dt, self.sim_time_s, 0.0, rh, rh, &mut self.rng, |_, gy| gy >= rh);

        // Update airborne flakes.
        let air_x = self.signed_wind * self.signed_wind.abs() * (62.0 + 24.0 * (self.sim_time_s / 2.3).sin());
        let rw = self.ref_w;
        for idx in 0..self.flakes.len() {
            let fl = self.flakes[idx];
            let draw_x = fl.x + (self.sim_time_s * (0.3 + fl.f * 0.04) + fl.f).sin() * (7.0 + fl.u * 12.0);
            let (wx, wy) = self.sample_wake(draw_x, fl.y);
            let resp = ((3.5 + fl.u * 2.5) * dt).min(1.0);
            let mut vx = fl.vx + (wx + air_x * (0.6 + fl.u) - fl.vx) * resp;
            let mut vy = fl.vy + (wy + 30.0 * storm_bias - fl.vy) * resp;
            let mut x = (fl.x + vx * dt).rem_euclid(rw);
            let mut y = (fl.y + ((15.0 + fl.u * 20.0) * v_mult + vy) * dt).max(-20.0);
            let col = (round_js(draw_x) as usize).min(w_len.saturating_sub(1));
            let ground_y = if w_len > 0 {
                rh - self.drift.depth[col].max(self.piles.on_box.depth[col])
            } else {
                rh
            };
            if y > rh || y > ground_y {
                x = self.rng.next_f64() * rw;
                y = -4.0;
                vx = 0.0;
                vy = 0.0;
            }
            self.flakes[idx] = Flake { x, y, vx, vy, u: fl.u, f: fl.f };
        }

        // Update wind wisps off high crests.
        let wdt = dt.min(0.05);
        let peak = self.piles.on_box.depth.iter().copied().fold(0.0f64, f64::max);
        if peak > 28.0 {
            let rate = wdt * 18.0 * math::smooth(-0.3, 1.0, (self.sim_time_s * 0.9).sin());
            if self.rng.next_f64() < rate {
                if let Some(pidx) = self.piles.on_box.depth.iter().position(|&d| (d - peak).abs() < 1e-6) {
                    let sign = if self.signed_wind < 0.0 { -1.0 } else { 1.0 };
                    let wx = (pidx as f64 - sign * self.rng.next_f64() * 16.0).clamp(0.0, (w_len - 1) as f64);
                    let wz = self.piles.on_box.depth[wx as usize] + 1.0;
                    self.wisps.push(WindWisp {
                        x: wx,
                        z: wz,
                        vx: sign * (22.0 + self.rng.next_f64() * 36.0),
                        vz: 2.0 + self.rng.next_f64() * 12.0,
                        seconds_left: 0.6 + self.rng.next_f64() * 1.7,
                        seed: self.rng.next_f64(),
                    });
                }
            }
        }
        self.wisps.retain_mut(|w| {
            w.vz -= 13.0 * wdt;
            w.x += w.vx * wdt;
            w.z += w.vz * wdt;
            w.seconds_left -= wdt;
            w.seconds_left > 0.0
        });
    }

    #[inline]
    fn plot(&mut self, surface: &mut PixelSurface, px: isize, py: isize, color: Rgb) {
        if px < 0 || py < 0 {
            return;
        }
        let (x, y) = (px as usize, py as usize);
        if x < surface.width() && y < surface.height() {
            surface.set(x, y, color, 255);
            self.prev_pixels.push((x, y));
        }
    }

    fn draw_ball(&mut self, surface: &mut PixelSurface, b: &SnowBall, parent: Option<&SnowBall>) {
        let r_ref = b.radius();
        let r = r_ref / 4.0;
        let cx = b.x / 4.0;
        let cy = (self.ref_h - b.z) / 4.0;
        let settled = b.settled;
        let squash_y = 1.0 - 0.1 * b.flatness;
        let stretch_x = 1.0 + 0.14 * b.flatness;
        let ri = r.ceil() as isize + 1;
        for dy in -ri..=ri {
            for dx in -ri..=ri {
                let fx = dx as f64 / stretch_x;
                let fy = dy as f64 / squash_y;
                let ang = fy.atan2(fx);
                let rim = r * (1.0 + 0.025 * (3.0 * (ang + b.angle)).sin() + 0.018 * (5.0 * (ang + b.angle) + 1.0).sin());
                let dist = fx.hypot(fy);
                if dist <= rim {
                    let shade = (0.72 + 0.28 * (-dx as f64 / r.max(1.0) * 0.4 - dy as f64 / r.max(1.0) * 0.5).clamp(0.0, 1.0))
                        * (1.0 - 0.08 * settled * (dy as f64 / r.max(1.0)).max(0.0));
                    let v = (242.0 * shade).clamp(155.0, 248.0) as u8;
                    self.plot(surface, (cx + dx as f64).round() as isize, (cy + dy as f64).round() as isize, Rgb::new(v, v, v.saturating_add(4)));
                }
            }
        }
        // Snowman face, carrot nose, scarf, and twig arms.
        if b.seconds_as_head > 0.25 {
            let ex_off = (r_ref * 0.32 / 4.0).round() as isize;
            let gx = (b.gaze.x * 1.0).round() as isize;
            let ey = (cy - r_ref * 0.30 / 4.0).round() as isize;
            let eye_c = Rgb::new(50, 52, 56);
            self.plot(surface, cx.round() as isize - ex_off + gx, ey, eye_c);
            self.plot(surface, cx.round() as isize + ex_off + gx, ey, eye_c);
            let ny = (cy - r_ref * 0.02 / 4.0).round() as isize;
            let nose_c = Rgb::new(235, 128, 82);
            self.plot(surface, cx.round() as isize + gx, ny, nose_c);
            self.plot(surface, cx.round() as isize + gx + if b.gaze.x < 0.0 { -1 } else { 1 }, ny, nose_c);
            if b.has_scarf {
                let scarf_y = (cy + r * 0.85).round() as isize;
                let sc_w = (r * 0.95).round() as isize;
                let sc_c = Rgb::new(217, 119, 87);
                for sx in -sc_w..=sc_w {
                    self.plot(surface, cx.round() as isize + sx, scarf_y, sc_c);
                }
                self.plot(surface, cx.round() as isize + sc_w.saturating_sub(1), scarf_y + 1, Rgb::new(198, 97, 70));
                self.plot(surface, cx.round() as isize + sc_w.saturating_sub(1), scarf_y + 2, Rgb::new(198, 97, 70));
            }
            if let Some(p) = parent {
                let pr = p.radius() / 4.0;
                let pcx = (p.x / 4.0).round() as isize;
                let pcy = ((self.ref_h - p.z) / 4.0).round() as isize;
                let arm_c = Rgb::new(138, 108, 84);
                let t = b.seconds_as_head - 0.25;
                let wave = ((t / 1.9).min(1.0) * PI).sin() * (0.3 + 0.27 * (t * 15.0).sin());
                for side in [-1.0f64, 1.0] {
                    let ang = 0.52 + if side > 0.0 { wave } else { 0.0 };
                    for step in 1..=3 {
                        let s = step as f64;
                        let ax = pcx + (side * (pr * 0.9 + s * 1.1 * ang.cos())).round() as isize;
                        let ay = pcy - (s * 1.1 * ang.sin()).round() as isize;
                        self.plot(surface, ax, ay, arm_c);
                    }
                }
            }
        }
    }
}

impl Effect for SnowSceneEffect {
    fn name(&self) -> &'static str { "snow-scene" }

    fn declaration(&self) -> EffectDeclaration {
        EffectDeclaration::background_only()
    }

    fn tick(&mut self, ctx: &mut EffectAuthoringContext<'_>) -> bool {
        let dt = (ctx.dt_s as f64).clamp(0.004, 0.05);
        if let Some((px, py)) = ctx.pointer_px {
            let sx = px as f64 * 4.0;
            let sy = py as f64 * 4.0;
            self.record_wake(sx, sy, ctx.now_ms);
            let entry = self.wake_anchor.is_none();
            self.hand.point(Vec2::new(sx, self.ref_h - sy), entry, &mut self.drift);
        }
        self.step_scene(dt);
        true
    }

    fn rasterize(&mut self, surface: &mut PixelSurface, _overlay: &mut VisualOverlay, _vt: &VtGrid) {
        // Clear strictly the pixels written on the previous frame (sparse!).
        for (x, y) in self.prev_pixels.drain(..) {
            surface.set(x, y, Rgb::BLACK, 0);
        }

        let sw = surface.width();
        let sh = surface.height();
        let rh = self.ref_h;

        // 1. Falling airborne flakes with depth-cued tone.
        let flakes: Vec<(isize, isize, Rgb)> = self
            .flakes
            .iter()
            .map(|fl| {
                let draw_x = fl.x + (self.sim_time_s * (0.3 + fl.f * 0.04) + fl.f).sin() * (7.0 + fl.u * 12.0);
                let luma = (155.0 + fl.u * 95.0).round() as u8;
                ((draw_x / 4.0).round() as isize, (fl.y / 4.0).round() as isize, Rgb::new(luma, luma.saturating_add(3), 255))
            })
            .collect();
        for (px, py, c) in flakes {
            self.plot(surface, px, py, c);
        }

        // 2. Collapsing snowman slumps.
        let slumps: Vec<(f64, f64, f64)> = self
            .hand
            .balls
            .plops
            .iter()
            .flat_map(|p| {
                p.balls.iter().map(move |b| {
                    (b.x, b.z, ball_radius_from_mass(b.mass) * (1.0 - 0.35 * p.slumped))
                })
            })
            .collect();
        for (bx, bz, r) in slumps {
            let cx = (bx / 4.0).round() as isize;
            let cy = ((rh - bz) / 4.0).round() as isize;
            let ri = (r / 4.0).ceil() as isize;
            for dy in -ri..=ri {
                for dx in -ri..=ri {
                    if dx * dx + dy * dy <= ri * ri {
                        self.plot(surface, cx + dx, cy + dy, Rgb::new(226, 232, 240));
                    }
                }
            }
        }

        // 3. Live snowballs sorted by ascending height.
        let mut order: Vec<usize> = (0..self.hand.balls.all.len()).collect();
        order.sort_by(|&a, &b| self.hand.balls.all[a].z.total_cmp(&self.hand.balls.all[b].z));
        let snapshot = self.hand.balls.all.clone();
        for idx in order {
            let b = &snapshot[idx];
            let parent = b.on.and_then(|pid| snapshot.iter().find(|p| p.id == pid));
            self.draw_ball(surface, b, parent);
        }

        // 4. Visible drift + ridge + slow pile surface (shaded two-tone snowbank).
        let cols = self.drift.width;
        if cols > 0 {
            let mut heights = vec![0usize; sw];
            for (x, slot) in heights.iter_mut().enumerate() {
                let sc = (x * 4 + 2).min(cols - 1);
                let h = visible_height(&self.drift, &self.hand.bank.depth, &self.piles.on_box, sc);
                *slot = (h / 4.0).ceil().min(sh as f64) as usize;
            }
            for (x, &h_px) in heights.iter().enumerate() {
                if h_px == 0 {
                    continue;
                }
                let y0 = sh.saturating_sub(h_px);
                for y in y0..sh {
                    let depth = y - y0;
                    let c = if depth == 0 {
                        Rgb::new(244, 248, 255)
                    } else if depth < 3 {
                        Rgb::new(210, 222, 238)
                    } else {
                        Rgb::new(168, 184, 206)
                    };
                    self.plot(surface, x as isize, y as isize, c);
                }
            }
        }

        // 5. Crumbs, wisps, and excavation grains.
        let crumbs: Vec<(isize, isize)> = self
            .drift
            .crumbs
            .iter()
            .map(|c| ((c.x / 4.0).round() as isize, ((rh - c.z) / 4.0).round() as isize))
            .collect();
        for (px, py) in crumbs {
            self.plot(surface, px, py, Rgb::new(235, 240, 248));
        }
        let wisps: Vec<(isize, isize, f64)> = self
            .wisps
            .iter()
            .map(|w| ((w.x / 4.0).round() as isize, ((rh - w.z) / 4.0).round() as isize, w.seed))
            .collect();
        for (px, py, seed) in wisps {
            let v = (206.0 + seed * 32.0).round() as u8;
            self.plot(surface, px, py, Rgb::new(v, v.saturating_add(6), 244));
        }
        let grains: Vec<(isize, isize)> = self
            .piles
            .grains
            .iter()
            .map(|g| ((g.x / 4.0).round() as isize, (g.y / 4.0).round() as isize))
            .collect();
        for (px, py) in grains {
            self.plot(surface, px, py, Rgb::new(232, 236, 242));
        }
    }

    fn active_objects(&self) -> usize {
        self.flakes.len() + self.hand.balls.all.len() + self.drift.crumbs.len() + self.wakes.len()
    }

    fn dormant_objects(&self) -> usize {
        self.drift.width
    }
}
