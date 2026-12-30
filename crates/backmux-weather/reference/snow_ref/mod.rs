//! Full continuous `f64` reference snow & snowman simulation (`Backmux-Snow-Physics-and-Interactions.md`
//! §§2–13) decoupled from terminal protocols (`C01`/`C02`), with `PlayableBounds` ground floor,
//! ledge cascading, ground-blizzard wind saltation, and high-contrast Braille snowman features.
pub mod ball_contacts;
pub mod ball_stacks;
pub mod balls;
pub mod bank_slump;
pub mod hand;
pub mod math;
pub mod piles;
mod render;
pub mod staged_pile;
mod step_air;
pub mod supports;
mod sweep;
pub mod terrain;
pub use fluitty_core::wakes;

use crate::pointer_queue::TickPointerSlice;
use backmux_weather::SnowSeverity;
use bank_slump::PlowBank;
use fluitty_scene_api::{PlayableBounds, PointerSample};
use hand::HandController;
use math::{approach, round_js, RefVec2, SnowRng, SplitMixSnowRng};
use piles::SnowPiles;
use supports::{LedgeCaps, WorkspaceFlow};
use terrain::LooseDrift;
use wakes::WakeGrid;

#[derive(Clone, Copy, Debug)]
pub struct Flake {
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub u: f64,
    pub f: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct WindWisp {
    pub x: f64,
    pub z: f64,
    pub vx: f64,
    pub vz: f64,
    pub seconds_left: f64,
    pub seed: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct LiftedPowder {
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub mass: f64,
}

#[derive(Clone, Debug)]
pub struct SnowRefEngine {
    pub cols: u16,
    pub rows: u16,
    pub bounds: PlayableBounds,
    pub scene_px_h: usize,
    pub ref_w: f64,
    pub ref_h: f64,
    pub severity: SnowSeverity,
    pub dusting: bool,
    pub signed_wind: f64,
    /// Continuous precipitation intensity multiplier (`0.0..=5.0`; `1.0` = 100%).
    pub rate_scale: f64,
    pub sim_time_s: f64,
    pub exposure_s: f64,
    /// Cumulative elapsed seconds integrated by `hand.step()` (`V09` telemetry).
    pub hand_integrated_s: f64,
    /// Number of `hand.step()` invocations (`V09` telemetry).
    pub hand_step_calls: u64,
    pub drift: LooseDrift,
    pub piles: SnowPiles,
    pub hand: HandController,
    pub ledges: LedgeCaps,
    pub flow: WorkspaceFlow,
    pub wakes: WakeGrid,
    pub flakes: Vec<Flake>,
    pub wisps: Vec<WindWisp>,
    pub powder: Vec<LiftedPowder>,
    target_flakes: usize,
    old_pile: Vec<f64>,
    saved_profile: Vec<(f64, f64)>,
    rng: SplitMixSnowRng,
}

fn air_for(wind: f64, seconds: f64) -> f64 {
    wind * wind.abs() * (62.0 + 24.0 * (seconds / 2.3).sin())
}

impl SnowRefEngine {
    pub fn new(cols: u16, rows: u16, bounds: PlayableBounds, seed: u64) -> Self {
        let clamped = bounds.clamp_to(cols, rows);
        let surf_w = usize::from(cols.max(1)) * 2;
        let scene_px_h = usize::from(clamped.ground_rows()) * 4;
        let ref_w = (surf_w.max(8) as f64) * 4.0;
        let ref_h = (scene_px_h.max(8) as f64) * 4.0;
        let w_cols = ref_w.floor() as usize;
        let mut piles = SnowPiles::new();
        piles.fit_box(w_cols);
        piles.fit_ground(w_cols, ref_h);
        let drift = LooseDrift::new((w_cols + 5) as f64, 0.0, 0.0);
        let mut hand = HandController::new(drift.width);
        let neutral = RefVec2::new(ref_w * 0.5, ref_h * 0.35);
        hand.pointer = neutral;
        hand.last_pointer = neutral;
        hand.hand = neutral;
        let mut ledges = LedgeCaps::new();
        ledges.resize(surf_w.max(8), scene_px_h.max(8));
        Self {
            cols: cols.max(1),
            rows: rows.max(1),
            bounds: clamped,
            scene_px_h: scene_px_h.max(8),
            ref_w,
            ref_h,
            severity: SnowSeverity::Off,
            dusting: false,
            signed_wind: 0.0,
            rate_scale: 1.0,
            sim_time_s: 0.0,
            exposure_s: 0.0,
            hand_integrated_s: 0.0,
            hand_step_calls: 0,
            drift,
            piles,
            hand,
            ledges,
            flow: WorkspaceFlow::default(),
            wakes: WakeGrid::new(),
            flakes: Vec::new(),
            wisps: Vec::new(),
            powder: Vec::new(),
            target_flakes: 0,
            old_pile: Vec::new(),
            saved_profile: Vec::new(),
            rng: SplitMixSnowRng::new(seed),
        }
    }

    pub fn resize_or_rebound(&mut self, cols: u16, rows: u16, bounds: PlayableBounds) {
        let clamped = bounds.clamp_to(cols, rows);
        let new_px_w = (usize::from(cols.max(1)) * 2).max(8);
        let new_px_h = (usize::from(clamped.ground_rows()) * 4).max(8);
        if self.cols == cols.max(1)
            && self.rows == rows.max(1)
            && self.bounds == clamped
            && self.scene_px_h == new_px_h
        {
            return;
        }
        let old_ref_w = self.ref_w.max(1.0);
        let old_ref_h = self.ref_h.max(1.0);
        let new_ref_w = (new_px_w as f64) * 4.0;
        let new_ref_h = (new_px_h as f64) * 4.0;
        let w_cols = new_ref_w.floor() as usize;

        let mut new_drift = LooseDrift::new((w_cols + 5) as f64, 0.0, 0.0);
        let old_dw = self.drift.width;
        if old_dw > 0 && new_drift.width > 0 {
            let denom = new_drift.width.saturating_sub(1).max(1) as f64;
            let resample = |src: &[f64], dst: &mut [f64]| {
                for (i, slot) in dst.iter_mut().enumerate() {
                    let s = i as f64 * (old_dw - 1) as f64 / denom;
                    let idx = s.floor() as usize;
                    let frac = s.fract();
                    let a = src[idx];
                    let b = src[(idx + 1).min(old_dw - 1)];
                    *slot = a + (b - a) * frac;
                }
            };
            resample(&self.drift.depth, &mut new_drift.depth);
            resample(&self.drift.mass, &mut new_drift.mass);
            resample(&self.drift.loose, &mut new_drift.loose);
        }
        new_drift.seconds = self.drift.seconds;
        self.drift = new_drift;
        self.piles.fit_box(w_cols);
        self.piles.fit_ground(w_cols, new_ref_h);
        if self.exposure_s > 0.0 {
            self.piles.on_box.grow(0.0);
            self.piles.ground.grow(0.0);
        }
        self.hand.bank = PlowBank::new(self.drift.width);
        let sx = new_ref_w / old_ref_w;
        for b in &mut self.hand.balls.all {
            b.x = (b.x * sx).clamp(4.0, (new_ref_w - 4.0).max(4.0));
        }
        for fl in &mut self.flakes {
            fl.x = (fl.x * sx).rem_euclid(new_ref_w);
            fl.y = (fl.y * (new_ref_h / old_ref_h)).clamp(-20.0, new_ref_h);
        }
        self.wakes.clear();
        let neutral = RefVec2::new(new_ref_w * 0.5, new_ref_h * 0.35);
        self.hand.pointer = neutral;
        self.hand.last_pointer = neutral;
        self.hand.hand = neutral;
        self.cols = cols.max(1);
        self.rows = rows.max(1);
        self.bounds = clamped;
        self.scene_px_h = new_px_h;
        self.ref_w = new_ref_w;
        self.ref_h = new_ref_h;
        self.ledges.resize(new_px_w, new_px_h);
        self.sync_flake_target();
    }

    /// Update snow severity & wind continuously without resetting in-flight flakes (§3.2).
    pub fn apply_weather_bias(&mut self, severity: SnowSeverity, dusting: bool, signed_wind: f64) {
        self.apply_weather_bias_scaled(severity, dusting, signed_wind, 1.0);
    }

    /// Update snow severity, wind, and manual rate scale (`0.0..=5.0`, e.g. 20%–500%)
    /// continuously without resetting airborne flakes or accumulated terrain.
    pub fn apply_weather_bias_scaled(
        &mut self,
        severity: SnowSeverity,
        dusting: bool,
        signed_wind: f64,
        rate_scale: f64,
    ) {
        self.severity = severity;
        self.dusting = dusting;
        self.signed_wind = signed_wind.clamp(-1.5, 1.5);
        self.rate_scale = if rate_scale.is_finite() {
            rate_scale.clamp(0.0, 5.0)
        } else {
            1.0
        };
        self.sync_flake_target();
    }

    fn sync_flake_target(&mut self) {
        let (mut a_mult, _, _, _, _) = self.severity.coeffs();
        if self.severity == SnowSeverity::Light && self.dusting {
            a_mult = 0.25;
        }
        let target = if self.severity == SnowSeverity::Off || self.rate_scale <= 1e-4 {
            0
        } else {
            // Terminal Braille subpixel calibration (`2_400 p^2/flake` -> ~464 flakes @ 100x30 Blizzard).
            round_js(
                (self.ref_w * self.ref_h / backmux_weather::recipes::SNOW_V1.area_per_flake
                    * a_mult
                    * self.rate_scale)
                    .min(backmux_weather::recipes::SNOW_V1.max_flakes as f64),
            ) as usize
        };
        self.target_flakes = target;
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

    pub fn sync_occupancy(&mut self, mask: &[u8]) {
        let c = usize::from(self.cols);
        let r = usize::from(self.rows);
        if mask.len() != c * r {
            return;
        }
        let powder = &mut self.powder;
        self.ledges.sync_mask(mask, c, r, self.bounds, |x, y, h| {
            if powder.len() < 2048 {
                powder.push(LiftedPowder {
                    x: x as f64 * 4.0 + 2.0,
                    y: y as f64 * 4.0 - 2.0,
                    vx: 0.0,
                    vy: -15.0,
                    mass: h * 4.0,
                });
            }
        });
        self.flow.sync_geometry(c, r, mask);
    }

    pub fn shed_ledge_span(&mut self, row: u16, col_start: u16, col_end: u16) {
        let powder = &mut self.powder;
        self.ledges.shed_span(row, col_start, col_end, |x, y, h| {
            if powder.len() < 2048 {
                powder.push(LiftedPowder {
                    x: x as f64 * 4.0 + 2.0,
                    y: y as f64 * 4.0 - 2.0,
                    vx: 0.0,
                    vy: -15.0,
                    mass: h * 4.0,
                });
            }
        });
    }

    /// Record pointer intent and ownership (`Down`/`Up`) without stepping physics inline (`V09`).
    pub fn handle_pointer_sample(&mut self, sample: PointerSample) -> bool {
        sweep::apply_direct_pointer_sample(self, sample)
    }

    /// Read-only surface grab query at terminal cell `(col, row)` without mutating
    /// `self.hand.pointer` or cloning `HandController`.
    pub fn can_grab_at(&self, col: f32, row: f32) -> bool {
        if !col.is_finite() || !row.is_finite() {
            return false;
        }
        let sx = (f64::from(col) + 0.5) * 8.0;
        let sy = (f64::from(row) + 0.5) * 16.0;
        let pos = RefVec2::new(sx, self.ref_h - sy);
        self.hand
            .can_grab_surface_at(pos, &self.drift, &self.piles.on_box, &self.piles.ground)
    }

    pub fn total_stock_mass(&self) -> f64 {
        self.drift.total_mass()
            + self.piles.on_box.depth.iter().sum::<f64>()
            + self.piles.ground.depth.iter().sum::<f64>()
            + self.ledges.total_mass()
            + self.hand.balls.total_mass()
    }

    pub fn has_active_work(&self) -> bool {
        let ground_blizzard = self.severity == SnowSeverity::Off
            && self.signed_wind.abs() >= 0.45
            && self.total_stock_mass() > 1.0;
        let moving_balls = self.hand.balls.held.is_some()
            || self.hand.balls.pushed.is_some()
            || !self.hand.balls.plops.is_empty()
            || self.hand.balls.all.iter().any(|b| {
                b.vx.abs() > 0.5
                    || b.vz.abs() > 0.5
                    || b.flatness > 0.01
                    || b.merging_into.is_some()
                    || (b.on.is_some() && b.seconds_as_head < 2.2)
                    || b.unstacked_head_s > 0.0
            });
        self.severity != SnowSeverity::Off
            || ground_blizzard
            || !self.flakes.is_empty()
            || !self.wisps.is_empty()
            || !self.powder.is_empty()
            || !self.drift.crumbs.is_empty()
            || !self.piles.grains.is_empty()
            || self.piles.on_box.has_cuts
            || self.piles.ground.has_cuts
            || !self.wakes.is_empty()
            || self.flow.total_energy() > 0.002
            || moving_balls
    }

    pub fn step_16ms(&mut self, dt: f64) {
        self.step_16ms_with_sweep(dt, &TickPointerSlice::default());
    }

    pub fn step_16ms_with_sweep(&mut self, dt: f64, slice: &TickPointerSlice) {
        let (_, v_mult, _, g_mult, storm_bias) = self.severity.coeffs();
        let w_len = self.drift.width;
        let has_balls = !self.hand.balls.all.is_empty();

        self.flow.step_decay_and_curl();
        self.wakes.decay(dt);

        if self.exposure_s > 600.0 {
            self.merge_profiles();
        }
        if has_balls {
            self.old_pile.clone_from(&self.piles.on_box.depth);
        }
        sweep::step_hand_with_sweep(self, dt, slice);
        self.wakes.index(self.ref_w, self.ref_h);
        // Lift snowbank & ledge caps in scrolled columns or wake paths + ground blizzard saltation.
        self.lift_surface_powder(dt);
        if self.exposure_s > 600.0 {
            self.split_profiles();
        }
        self.sim_time_s += dt;
        if self.severity != SnowSeverity::Off && self.rate_scale > 1e-4 {
            let growth = if self.severity == SnowSeverity::Light && self.dusting {
                0.15
            } else {
                g_mult
            };
            let dt_g = dt * growth * self.rate_scale;
            let delayed = (self.exposure_s + dt - 600.0).clamp(0.0, dt);
            self.exposure_s += dt;
            self.drift.build_up(dt_g);
            self.piles.on_box.grow(approach(dt_g, 360.0));
            if delayed > 0.0 {
                self.piles
                    .ground
                    .grow(approach(delayed * growth * self.rate_scale, 1080.0));
            }
        }
        if self.exposure_s > 600.0 {
            self.merge_profiles();
        }
        for b in &self.hand.balls.all {
            if self.hand.balls.is_planted(b.id) {
                self.piles
                    .on_box
                    .spare(b.x, b.radius() + 8.0, b.z - b.radius() - 1.0);
            }
        }
        if has_balls {
            self.hand
                .balls
                .sink_with_pile(&self.old_pile, &self.drift, &self.piles.on_box);
        }

        let air_x = air_for(self.signed_wind, self.sim_time_s);
        self.piles.step_grains(
            dt,
            self.sim_time_s,
            self.ref_h,
            air_x,
            &mut self.drift,
            &mut self.rng,
            &self.wakes,
            &self.flow,
            &mut self.ledges,
        );
        self.step_powder(dt, air_x);
        self.step_flakes(dt, air_x, v_mult, storm_bias);
        self.step_wisps(dt, w_len);
        if self.exposure_s > 600.0 {
            self.split_profiles();
        }
    }
}
