//! Full interactive snow physics & snowmen engine ported from
//! `Backmux-Snow-Physics-and-Interactions.md` (continuous `f64`, zero Braille
//! dependency in Layer 1, spatially indexed wakes, retained incremental contour).
pub mod ball_physics;
pub mod ball_stacks;
pub mod balls;
pub mod bank_and_slump;
pub mod hand;
pub mod ledges;
pub mod math;
pub mod piles;
mod render;
mod resize;
pub mod terrain;
mod wakes;
mod workspace;
mod precipitation;

pub use balls::{BallId, BallSystem, SnowBall};
pub use bank_and_slump::{ball_radius_from_mass, BaseTug, PlowBank, SnowmanSlump};
pub use hand::HandController;
pub use ledges::LedgeCaps;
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
use wakes::WakeGrid;

/// Weather severity bias coefficients from §3.2.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SnowSeverity {
    Off,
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
            Self::Off => (0.0, 0.90, 0.90, 0.0, 0.0),
            Self::Light => (0.50, 0.90, 0.90, 0.50, 0.0),
            Self::Ordinary => (1.00, 1.00, 1.00, 1.00, 0.0),
            Self::Heavy => (1.75, 1.05, 1.08, 1.75, 0.15),
            Self::Blizzard => (3.00, 1.10, 1.10, 2.00, 0.40),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Light => "light",
            Self::Ordinary => "ordinary",
            Self::Heavy => "heavy",
            Self::Blizzard => "blizzard",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Light,
            Self::Light => Self::Ordinary,
            Self::Ordinary => Self::Heavy,
            Self::Heavy => Self::Blizzard,
            Self::Blizzard => Self::Off,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Flake {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) vx: f64,
    pub(crate) vy: f64,
    pub(crate) u: f64,
    pub(crate) f: f64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WindWisp {
    pub(crate) x: f64,
    pub(crate) z: f64,
    pub(crate) vx: f64,
    pub(crate) vz: f64,
    pub(crate) seconds_left: f64,
    pub(crate) seed: f64,
}

/// Interactive snow scene operating in logical `8×16 p` cell coordinates
/// (`4 p` per Braille dot on each axis).
pub struct SnowSceneEffect {
    pub(crate) scene_px_h: usize,
    pub(crate) ref_w: f64,
    pub(crate) ref_h: f64,
    workspace: workspace::Workspace,
    pub severity: SnowSeverity,
    pub signed_wind: f64,
    pub(crate) sim_time_s: f64,
    pub drift: LooseDrift,
    pub piles: SnowPiles,
    pub hand: HandController,
    pub ledges: LedgeCaps,
    snowing: bool,
    exposure: f64,
    target: usize,
    old_pile: Vec<f64>,
    saved_profile: Vec<(f64, f64)>,
    pub(crate) bank_top: Vec<usize>,
    pub(crate) painted: (u64, u64),
    pub(crate) flakes: Vec<Flake>,
    wakes: WakeGrid,
    pub(crate) wisps: Vec<WindWisp>,
    rng: SplitMixSnowRng,
    pub(crate) stamp_gen: u32,
    pub(crate) stamped: Vec<u32>,
    pub(crate) scratch_rgb: Vec<Rgb>,
    pub(crate) prev_pixels: Vec<(usize, usize)>,
    pub(crate) next_pixels: Vec<(usize, usize)>,
}

fn air_for(wind: f64, seconds: f64) -> f64 {
    wind * wind.abs() * (62.0 + 24.0 * (seconds / 2.3).sin())
}

impl SnowSceneEffect {
    pub fn new(surf_w: usize, surf_h: usize, seed: u64) -> Self {
        Self::with_severity(surf_w, surf_h, seed, SnowSeverity::Ordinary)
    }

    pub fn with_severity(surf_w: usize, surf_h: usize, seed: u64, severity: SnowSeverity) -> Self {
        let scene_px_h = surf_h.max(8);
        let ref_w = (surf_w.max(8) as f64) * 4.0;
        let ref_h = (scene_px_h as f64) * 4.0;
        let w_cols = ref_w.floor() as usize;
        let mut piles = SnowPiles::new();
        piles.fit_box(w_cols);
        piles.fit_ground(w_cols, ref_h);
        let drift = LooseDrift::new((w_cols + 5) as f64, 0.0, 0.0);
        let hand = HandController::new(drift.width);
        let mut ledges = LedgeCaps::new();
        ledges.resize(surf_w.max(8), scene_px_h);
        let mut scene = Self {
            scene_px_h,
            ref_w,
            ref_h,
            workspace: workspace::Workspace::default(),
            severity,
            signed_wind: 0.25,
            sim_time_s: 0.0,
            drift,
            piles,
            hand,
            ledges,
            snowing: severity != SnowSeverity::Off,
            exposure: 0.0,
            target: 0,
            old_pile: Vec::new(),
            saved_profile: Vec::new(),
            bank_top: Vec::new(),
            painted: (0, 0),
            flakes: Vec::new(),
            wakes: WakeGrid::new(),
            wisps: Vec::new(),
            rng: SplitMixSnowRng::new(seed),
            stamp_gen: 0,
            stamped: Vec::new(),
            scratch_rgb: Vec::new(),
            prev_pixels: Vec::with_capacity(4096),
            next_pixels: Vec::with_capacity(4096),
        };
        scene.sync_flake_population();
        scene
    }

    pub fn cycle_severity(&mut self) -> SnowSeverity {
        let next = self.severity.next();
        self.set_severity(next);
        self.signed_wind = match next {
            SnowSeverity::Off => self.signed_wind * 0.4,
            SnowSeverity::Light => 0.12,
            SnowSeverity::Ordinary => 0.25,
            SnowSeverity::Heavy => 0.55,
            SnowSeverity::Blizzard => 0.92,
        };
        next
    }

    pub fn set_severity(&mut self, sev: SnowSeverity) {
        self.severity = sev;
        if sev == SnowSeverity::Off {
            // Cessation preserves accumulated drifts and ledge caps.
            self.snowing = false;
            self.target = 0;
        } else {
            self.snowing = true;
            self.sync_flake_population();
        }
    }

    pub fn set_wind(&mut self, wind: f64) {
        self.signed_wind = wind.clamp(-1.0, 1.0);
    }

    pub fn is_snowing(&self) -> bool {
        self.snowing
    }

    pub fn snow_depth_sum(&self) -> f64 {
        self.drift.depth.iter().sum::<f64>()
            + self.piles.on_box.depth.iter().sum::<f64>()
            + self.piles.ground.depth.iter().sum::<f64>()
    }

    pub fn ledge_snow_pixels(&self) -> usize {
        self.ledges.snow_pixels()
    }

    /// Host supplies the snow component of a report and normalized signed wind.
    /// `None` ends fresh deposition while existing flakes finish falling.
    pub fn apply_report(&mut self, snow: Option<SnowSeverity>, signed_wind: f64) {
        self.signed_wind = signed_wind.clamp(-1.0, 1.0);
        if let Some(severity) = snow {
            self.set_severity(severity);
        } else {
            self.snowing = false;
            self.target = 0;
        }
    }

    pub fn airborne_flakes(&self) -> usize {
        self.flakes.len()
    }

    pub fn clear_airborne_for_test(&mut self) {
        self.flakes.clear();
        self.wakes.clear();
        self.wisps.clear();
        self.drift.crumbs.clear();
        self.piles.grains.clear();
        for b in &mut self.hand.balls.all {
            b.vx = 0.0;
            b.vz = 0.0;
        }
    }

    pub fn prewarm_seconds(&mut self, secs: f64) {
        let secs = secs.max(0.0);
        self.sim_time_s += secs;
        if !self.snowing {
            return;
        }
        self.grow_snow(secs);
        self.sync_flake_population();
    }

    /// Place a settled 3-tier snowman ready for inspection, plowing, throwing, or base-tugging.
    pub fn spawn_demo_snowman(&mut self, x_frac: f64) {
        let x = (self.ref_w * x_frac.clamp(0.15, 0.85)).round();
        let base_r = ball_radius_from_mass(1300.0);
        let col = (round_js(x) as usize).min(self.drift.width.saturating_sub(1));
        let floor_z = self.drift.floor.get(col).copied().unwrap_or(1.0)
            + self.drift.depth.get(col).copied().unwrap_or(0.0)
            + self.piles.on_box.depth[col].max(self.piles.ground.depth[col]);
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
    /// Only the secondary button (`button == 2`) grabs/throws; motion stirs and plows.
    pub fn handle_sgr_mouse(
        &mut self,
        ev: SgrMouseEvent,
        surf_w: usize,
        surf_h: usize,
        now_ms: u64,
        cols: usize,
        rows: usize,
    ) {
        if matches!(ev.phase, SgrMousePhase::WheelUp | SgrMousePhase::WheelDown) {
            return;
        }
        if matches!(ev.phase, SgrMousePhase::Down | SgrMousePhase::Up) && ev.button != 2 {
            return;
        }
        let sx = (ev.col_0 as f64 + 0.5) * (surf_w as f64 / cols.max(1) as f64) * 4.0;
        let sy = (ev.row_0 as f64 + 0.5) * (surf_h as f64 / rows.max(1) as f64) * 4.0;
        self.update_pointer(sx, sy, now_ms);

        match ev.phase {
            SgrMousePhase::Down if ev.button == 2 => {
                if self.hand.can_grab(&self.drift) {
                    self.hand.grab(&mut self.drift, &mut self.rng);
                }
            }
            SgrMousePhase::Up | SgrMousePhase::Move if self.hand.balls.held.is_some() => {
                self.hand.drop(&mut self.drift, &mut self.rng);
            }
            _ => {}
        }
    }

    fn update_pointer(&mut self, x: f64, y: f64, ms: u64) {
        let entry = !self.wakes.has_anchor();
        let z = self.ref_h - y;
        let h = &mut self.piles.hand;
        let elapsed = (ms as f64 - h.at_ms).max(4.0);
        if entry || elapsed > 200.0 {
            h.vx = 0.0;
            h.vy = 0.0;
        } else {
            let k = 1.0 - (-elapsed / 30.0).exp();
            h.vx += k * (((x - h.x) * 1000.0 / elapsed).clamp(-1500.0, 1500.0) - h.vx);
            h.vy += k * (((y - h.y) * 1000.0 / elapsed).clamp(-1500.0, 1500.0) - h.vy);
        }
        if !entry && elapsed <= 200.0 && (x != h.x || y != h.y) {
            let a = x.min(h.x);
            let b = x.max(h.x);
            // Sweeping a slope must not excavate the entire path at its
            // lowest endpoint. The ball collects its own footprint.
            if self.hand.balls.pushed.is_none() && self.hand.balls.held.is_none() {
                let n = ((b - a) / 8.).ceil().max(1.) as usize;
                for k in 0..n {
                    let t = (k as f64 + 0.5) / n as f64;
                    let cx = h.x + (x - h.x) * t;
                    let cut = self.ref_h - (h.y + (y - h.y) * t);
                    self.piles.on_box.dig(cx, cx, cut);
                    if self.exposure > 600.0 {
                        self.piles.ground.dig(cx, cx, cut);
                    }
                }
            }
        }
        h.x = x;
        h.y = y;
        h.at_ms = ms as f64;
        self.hand.point(Vec2::new(x, z), entry || elapsed > 200.0, &mut self.drift);
        self.wakes.record(x, y, ms);
    }

    pub(crate) fn sync_flake_population(&mut self) {
        let (a_mult, _, _, _, _) = self.severity.coeffs();
        let density = self.workspace.snowfall.unwrap_or(a_mult);
        let target = round_js((self.ref_w * self.ref_h / 11_000.0 * density).min(8000.0)) as usize;
        self.target = target;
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
    }

    fn grow_snow(&mut self, dt: f64) {
        let growth = self.workspace.snowfall.unwrap_or(self.severity.coeffs().3);
        let delayed = (self.exposure + dt - 600.0).clamp(0.0, dt);
        self.exposure += dt;
        self.drift.build_up(dt * growth);
        self.piles.on_box.grow(math::approach(dt * growth, 360.0));
        if delayed > 0.0 {
            self.piles.ground.grow(math::approach(delayed * growth, 1080.0));
        }
    }

    fn merge_profiles(&mut self) {
        let p = &mut self.piles.on_box;
        let g = &mut self.piles.ground;
        self.saved_profile.clear();
        for i in 0..p.width {
            self.saved_profile.push((p.depth[i], p.stage[i]));
            p.depth[i] = p.depth[i].max(g.depth[i]);
            p.cut_to[i] = p.cut_to[i].min(g.cut_to[i]);
            g.cut_to[i] = f64::INFINITY;
        }
        p.has_cuts |= g.has_cuts;
        g.has_cuts = false;
        p.recompute_max();
    }

    fn split_profiles(&mut self) {
        let p = &mut self.piles.on_box;
        let g = &mut self.piles.ground;
        for (i, &(depth, stage)) in self.saved_profile.iter().enumerate() {
            let after = p.depth[i];
            p.depth[i] = depth;
            p.stage[i] = stage;
            if after < depth {
                p.lower(i, after);
            }
            if after < g.depth[i] {
                g.lower(i, after);
            }
        }
        p.recompute_max();
        g.recompute_max();
    }

    fn step_scene(&mut self, dt: f64) {
        let (_, v_mult, _, _, storm_bias) = self.severity.coeffs();
        let w_len = self.drift.width;
        let has_balls = !self.hand.balls.all.is_empty();

        self.wakes.decay(dt);

        if self.exposure > 600.0 {
            self.merge_profiles();
        }
        if has_balls {
            self.old_pile.clone_from(&self.piles.on_box.depth);
        }
        self.hand.step(dt, self.ref_h, &mut self.drift, &mut self.piles.on_box, &mut self.rng);
        if self.exposure > 600.0 {
            self.split_profiles();
        }
        self.sim_time_s += dt;
        if self.snowing {
            self.grow_snow(dt);
        }
        if self.exposure > 600.0 {
            self.merge_profiles();
        }
        let rh = self.ref_h;
        for b in &self.hand.balls.all {
            if self.hand.balls.is_planted(b.id) {
                self.piles.on_box.spare(b.x, b.radius() + 8., b.z - b.radius() - 1.);
            }
        }

        if has_balls {
            self.hand.balls.sink_with_pile(&self.old_pile, &self.drift, &self.piles.on_box);
        }

        self.wakes.index(self.ref_w, self.ref_h);
        let air_x = air_for(self.signed_wind, self.sim_time_s);
        self.piles.step_grains(dt, self.sim_time_s, rh, air_x, &mut self.drift, &mut self.rng,
                               &self.wakes, &self.workspace, &mut self.ledges);
        self.settle_powder(dt, air_x);
        let rw = self.ref_w;
        let mut idx = 0;
        while idx < self.flakes.len() {
            let fl = self.flakes[idx];
            let draw_x = fl.x + (self.sim_time_s * (0.3 + fl.f * 0.04) + fl.f).sin() * (7.0 + fl.u * 12.0);
            let (wx, wy) = self.wakes.sample(draw_x, fl.y, rw);
            let (eddy, lift) = self.workspace.air(draw_x, fl.y, self.sim_time_s);
            let resp = ((3.5 + fl.u * 2.5) * dt).min(1.0);
            let mut vx = fl.vx + (wx + eddy + air_x * (0.6 + fl.u) - fl.vx) * resp;
            let mut vy = fl.vy + (wy + lift + 30.0 * storm_bias - fl.vy) * resp;
            let mut x = (fl.x + vx * dt).rem_euclid(rw);
            if self.workspace.divider(draw_x + vx * dt, fl.y) && !self.workspace.divider(draw_x, fl.y) {
                vx *= -0.55;
                x = fl.x;
            }
            let old_y = fl.y;
            let mut y = (fl.y + ((15.0 + fl.u * 20.0) * v_mult + vy) * dt).max(-20.0);
            let col = (round_js(draw_x) as usize).min(w_len.saturating_sub(1));
            let px_col = ((draw_x + vx * dt) / 4.0).round();
            let landed_ledge = px_col >= 0. && self.ledges.try_land(px_col as usize, old_y / 4. + 0.5, y / 4. + 0.5);
            let ground_y = if w_len > 0 {
                rh - visible_height(&self.drift, &self.hand.bank.depth, &self.piles.on_box, col)
            } else {
                rh
            };
            if landed_ledge || y > rh || y > ground_y {
                if !landed_ledge && self.workspace.snowfall.is_some() && y > ground_y {
                    // Deposit a local mound alongside the slow drift profile.
                    if self.drift.depth[col] < 0.15 * rh {
                        self.drift.heap(10. + 10. * fl.u, draw_x, 9., 1.);
                    }
                }
                if self.flakes.len() > self.target {
                    self.flakes.swap_remove(idx);
                    continue;
                }
                x = self.rng.next_f64() * rw;
                y = -4.0;
                vx = 0.0;
                vy = 0.0;
            }
            self.flakes[idx] = Flake { x, y, vx, vy, u: fl.u, f: fl.f };
            idx += 1;
        }

        let wdt = dt.min(0.05);
        if self.signed_wind.abs() > 0.05 && self.piles.on_box.max_depth > 28.0 {
            let rate = wdt * self.signed_wind.abs() * 18.0 * math::smooth(-0.3, 1.0, (self.sim_time_s * 0.9).sin());
            if self.rng.next_f64() < rate {
                let pidx = self.piles.on_box.max_depth_col;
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
        if self.exposure > 600.0 {
            self.split_profiles();
        }
        let mut wi = 0;
        while wi < self.wisps.len() {
            let mut w = self.wisps[wi];
            w.vz -= 13.0 * wdt;
            w.x += w.vx * wdt;
            w.z += w.vz * wdt;
            w.seconds_left -= wdt;
            if w.seconds_left > 0.0 {
                self.wisps[wi] = w;
                wi += 1;
            } else {
                self.wisps.swap_remove(wi);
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
        let dt = ctx.dt_s as f64;
        if let Some((px, py)) = ctx.pointer_px {
            let sx = px as f64 * 4.0;
            let sy = py as f64 * 4.0;
            self.update_pointer(sx, sy, ctx.now_ms);
        }
        if dt <= 0.0 {
            return false;
        }
        let mut remaining = dt;
        while remaining > 0.016_001 {
            self.step_scene(0.016);
            remaining -= 0.016;
        }
        self.step_scene(remaining);
        true
    }

    fn rasterize(&mut self, surface: &mut PixelSurface, _overlay: &mut VisualOverlay, vt: &VtGrid) {
        self.ledges.sync_vt(vt, surface.width(), self.scene_px_h.min(surface.height()));
        self.rasterize_retained(surface);
    }

    fn active_objects(&self) -> usize {
        self.flakes.len() + self.hand.balls.all.len() + self.drift.crumbs.len() + self.wakes.len()
    }

    fn dormant_objects(&self) -> usize {
        self.drift.width
    }
}
