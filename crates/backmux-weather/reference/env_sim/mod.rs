//! Persistent surface-scoped environmental simulation (`BM-124`, `weathersim.md` §7,
//! `Environmental-State-and-Backmux-Snow.md` A–G, E/E1).
//!
//! Couples `EnvironmentReport`, `SurfacePatchLedger` (`S1`/`I1`/`W1`), `SnowRefEngine` (§§2–13),
//! `AtmosphereState` (twilight/stars/moon/clouds/fog/fronts/rainbow), and `HydroStormState`
//! (3-layer rain/beads/water/glaze/dry & cloud-to-cloud lightning). Zero birds or crickets.
pub mod atmosphere;
pub mod history;
mod hydro_render;
pub mod hydro_storm;

use crate::physics::{MaterialBucket, MaterialLedger};
use crate::plan_exec::SubpixelSample;
use crate::pointer_queue::TickPointerSlice;
use crate::snow_ref::SnowRefEngine;
use crate::snowman::SnowBallSystem;
use crate::storage::ParticlePool;
use crate::weather_sim::MATERIAL_SNOW;
use atmosphere::AtmosphereState;
use backmux_weather::{
    EnvImpulse, EnvironmentCheckpoint, EnvironmentReport, EnvironmentStockSnapshot, PatchFluxStep,
    SnowSeverity, SurfacePatchLedger,
};
use fluitty_scene_api::{CellBgTint, PlayableBounds, PointerSample};
use hydro_storm::HydroStormState;

#[derive(Clone, Debug)]
pub struct EnvironmentSim {
    pub enabled: bool,
    pub report: EnvironmentReport,
    pub patch_ledger: SurfacePatchLedger,
    pub snow: SnowRefEngine,
    pub atmos: AtmosphereState,
    pub hydro: HydroStormState,
    pub cols: u16,
    pub rows: u16,
    pub bounds: PlayableBounds,
    last_occupancy: Vec<u8>,
}

impl EnvironmentSim {
    pub fn new(cols: u16, rows: u16, bounds: PlayableBounds, seed: u64) -> Self {
        let clamped = bounds.clamp_to(cols, rows);
        Self {
            enabled: false,
            report: EnvironmentReport::default(),
            patch_ledger: SurfacePatchLedger::default(),
            snow: SnowRefEngine::new(cols, rows, clamped, seed),
            atmos: AtmosphereState::default(),
            hydro: HydroStormState::new(cols, seed),
            cols: cols.max(1),
            rows: rows.max(1),
            bounds: clamped,
            last_occupancy: Vec::new(),
        }
    }

    pub fn resize_or_rebound(&mut self, cols: u16, rows: u16, bounds: PlayableBounds) {
        self.cols = cols.max(1);
        self.rows = rows.max(1);
        self.bounds = bounds.clamp_to(self.cols, self.rows);
        self.snow
            .resize_or_rebound(self.cols, self.rows, self.bounds);
        self.hydro.resize(self.cols);
    }

    pub fn sync_occupancy(&mut self, mask: &[u8]) {
        self.release_ice(mask);
        self.last_occupancy.clear();
        self.last_occupancy.extend_from_slice(mask);
        self.snow.sync_occupancy(mask);
    }

    /// Compute unified snow severity, snow rate scale, and liquid rain flux from `report`
    /// (`precip_rate_scale` `0.0..=5.0` and reversible `mixed_rain_snow` `0.0..=1.0`).
    pub fn effective_phase_rates(&self) -> (SnowSeverity, f64, f32) {
        let scale = if self.report.precip_rate_scale.is_finite() {
            self.report.precip_rate_scale.clamp(0.0, 5.0)
        } else {
            1.0
        };
        let mix = if self.report.mixed_rain_snow.is_finite() {
            self.report.mixed_rain_snow.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let snow_scale = f64::from(scale * (1.0 - mix));
        let eff_snow = if mix >= 0.99 || snow_scale <= 1e-4 {
            SnowSeverity::Off
        } else {
            self.report.snow_severity
        };
        let snow_equiv = (self.report.snow_severity.coeffs().0 / 3.0) as f32;
        let base_rain = self.report.rain_flux.clamp(0.0, 1.0).max(snow_equiv * mix);
        let eff_rain = (base_rain * scale).clamp(0.0, 5.0);
        (eff_snow, snow_scale, eff_rain)
    }

    /// Apply continuous orthogonal environmental drivers in place without resetting stock
    /// or airborne particles.
    pub fn apply_report(&mut self, report: &EnvironmentReport) {
        self.enabled = true;
        self.report = *report;
        let (eff_snow, snow_scale, _) = self.effective_phase_rates();
        self.snow.apply_weather_bias_scaled(
            eff_snow,
            report.dusting,
            f64::from(report.wind_x),
            snow_scale,
        );
    }

    /// Update manual precipitation rate multiplier (`0.0..=5.0`, e.g. 20%–500%) in place
    /// without resetting airborne particles or accumulated terrain/water stock.
    pub fn set_precip_rate_scale(&mut self, scale: f32) {
        self.enabled = true;
        self.report.precip_rate_scale = if scale.is_finite() {
            scale.clamp(0.0, 5.0)
        } else {
            1.0
        };
        let (eff_snow, snow_scale, _) = self.effective_phase_rates();
        self.snow.apply_weather_bias_scaled(
            eff_snow,
            self.report.dusting,
            f64::from(self.report.wind_x),
            snow_scale,
        );
    }

    /// Migrate any legacy `ParticlePool` snow grains / `SnowBallSystem` balls into the single
    /// unified `SnowRefEngine` stock when `EnvironmentSim` takes ownership (zero duplication).
    pub fn absorb_legacy_pool_and_balls(
        &mut self,
        pool: &mut ParticlePool,
        snowballs: &mut SnowBallSystem,
        ledger: &mut MaterialLedger,
    ) {
        let settled = pool.settled_count_of(MATERIAL_SNOW);
        if settled > 0 {
            let counts = pool.remove_settled_grains_detailed(MATERIAL_SNOW, settled);
            let removed = counts.total();
            if removed > 0 && self.snow.drift.width > 0 {
                let per = (removed as f64 * 0.4) / (self.snow.drift.width as f64);
                for i in 0..self.snow.drift.width {
                    self.snow.drift.depth[i] += per;
                    self.snow.drift.mass[i] += per;
                }
                counts.transfer_to(MaterialBucket::Compacted, ledger);
            }
        }
        if snowballs.snowball_count() > 0 {
            let had_snowman = snowballs.snowman_count();
            let _ = snowballs.thaw_step(1000.0, 1.0, ledger);
            for k in 0..had_snowman {
                let frac = 0.5 + (k as f64) * 0.12;
                let _ = self.snow.spawn_snowman(frac);
            }
        }
    }

    pub fn apply_impulse(&mut self, impulse: EnvImpulse) {
        match impulse {
            EnvImpulse::ScrollUpdraft {
                col_start,
                col_end,
                lines_up,
                ..
            } => {
                self.snow
                    .flow
                    .add_scroll_updraft(col_start, col_end, lines_up);
            }
            EnvImpulse::RadialAir {
                col, row, vx, vy, ..
            } => {
                let x = f64::from(col) * 8.0 + 4.0;
                let y = f64::from(row) * 16.0 + 8.0;
                self.snow
                    .wakes
                    .inject_radial(x, y, f64::from(vx) * 8.0, f64::from(vy) * 16.0);
            }
            EnvImpulse::LightningStrike {
                sheet_cloud_to_cloud,
            } => {
                self.enabled = true;
                self.hydro.trigger_lightning(
                    self.cols,
                    self.bounds,
                    &self.atmos,
                    sheet_cloud_to_cloud,
                );
            }
        }
    }

    pub fn handle_pointer_sample(&mut self, sample: PointerSample) -> bool {
        self.snow.handle_pointer_sample(sample)
    }

    pub fn has_active_work(&self) -> bool {
        if !self.enabled {
            return false;
        }
        let (_, _, eff_rain) = self.effective_phase_rates();
        let thawing = self.report.ambient_c > 0.0 && self.snow.total_stock_mass() > 0.1;
        self.snow.has_active_work()
            || self.hydro.has_active_work_scaled(&self.report, eff_rain)
            || self.atmos.has_active_animation(&self.report)
            || thawing
    }

    pub fn step_16ms(&mut self, dt_s: f64) {
        self.step_16ms_with_sweep(dt_s, &TickPointerSlice::default());
    }

    pub fn step_16ms_with_sweep(&mut self, dt_s: f64, slice: &TickPointerSlice) {
        if !self.enabled {
            return;
        }
        let has_wet = self.hydro.has_wet_surface();
        self.atmos
            .step(dt_s, &self.report, self.cols, self.rows, has_wet);

        // Route modulated wind, mixed-phase split, and 20%-500% rate scale into unified stock.
        let (eff_snow, snow_scale, eff_rain) = self.effective_phase_rates();
        self.snow.apply_weather_bias_scaled(
            eff_snow,
            self.report.dusting,
            f64::from(self.atmos.effective_wind_x),
            snow_scale,
        );
        self.snow.step_16ms_with_sweep(dt_s, slice);

        // Positive ambient_c melts exposed snow while preserving shaded patches, feeding meltwater.
        let melted = self.snow.apply_thaw(
            f64::from(self.report.ambient_c),
            f64::from(self.report.effective_sunlight()),
            f64::from(self.report.shaded_fraction),
            dt_s,
        );
        if melted > 0.0 {
            self.hydro.add_meltwater((melted * 0.05) as f32);
        }

        let drained_before = self.hydro.layer.discharged;
        let (rain_landed, frozen_glaze, evaporated) = self.hydro.step_16ms(
            dt_s as f32,
            &self.report,
            eff_rain,
            self.cols,
            self.bounds,
            &self.last_occupancy,
            &self.atmos,
            &mut self.snow.ledges,
        );
        // Warm liquid rain landing on snow gently compacts/wets the shared snowpack into water.
        let mut rain_eroded = 0.0f64;
        if rain_landed > 0.0
            && self.report.ambient_c > 0.0
            && self.report.freezing_rain_mix < 0.95
            && self.snow.drift.width > 0
        {
            let cut_per_col = (rain_landed * 0.008) / (self.snow.drift.width as f64);
            for i in 0..self.snow.drift.width {
                rain_eroded += self
                    .snow
                    .drift
                    .cut(i, self.snow.drift.depth[i] - cut_per_col, 0.0);
            }
            if rain_eroded > 0.0 {
                self.hydro.add_meltwater((rain_eroded * 0.04) as f32);
            }
        }

        // Advance physical mm-SWE SurfacePatchLedger once per interval (§D3).
        let (snow_a, _, _, _, _) = eff_snow.coeffs();
        let snowfall_mm = snow_a * snow_scale * 0.002 * dt_s;
        let rain_mm = rain_landed * 0.005;
        let snow_melt_mm = (melted + rain_eroded) * 0.002;
        let freeze_mm = frozen_glaze * 0.004;
        let evap_mm = evaporated * 0.005;
        let drainage_mm = (self.hydro.layer.discharged - drained_before) * 0.005;
        let ret = f64::from(self.report.surface_retention_mm.max(0.0));
        let _runoff = self.patch_ledger.advance(PatchFluxStep {
            snowfall_mm,
            rain_mm,
            snow_melt_mm,
            freeze_mm,
            evaporation_mm: evap_mm,

            retention_capacity_mm: ret,
            ..PatchFluxStep::default()
        });
        let runoff = drainage_mm.min(self.patch_ledger.liquid_mm);
        self.patch_ledger.liquid_mm -= runoff;
        self.patch_ledger.cumulative_runoff_mm += runoff;
    }

    pub fn stock_snapshot(&self) -> EnvironmentStockSnapshot {
        EnvironmentStockSnapshot {
            airborne_flakes: self.snow.flakes.len(),
            airborne_raindrops: self.hydro.drops.len(),
            airborne_powder_and_spray: self.snow.powder.len()
                + self.snow.wisps.len()
                + self.snow.drift.crumbs.len()
                + self.snow.piles.grains.len(),
            drift_mass: self.snow.drift.total_mass(),
            staged_pile_mass: self.snow.piles.on_box.depth.iter().sum::<f64>()
                + self.snow.piles.ground.depth.iter().sum::<f64>(),
            ledge_cap_mass: self.snow.ledges.total_mass(),
            glaze_ice_mass: self.hydro.glaze_total() + self.snow.ledges.total_glaze(),
            surface_water_volume: self.hydro.surface_water_total(),
            retained_bead_volume: self.hydro.retained_beads_total(),
            damp_ground_volume: self.hydro.damp_ground_total(),
            infiltrated_or_drained_volume: self.hydro.total_infiltrated
                + self.hydro.layer.discharged,
            snowball_count: self.snow.hand.balls.all.len(),
            snowman_count: self.snow.hand.balls.snowmen().len(),
            active_slump_count: self.snow.hand.balls.plops.len(),
            snowball_mass: self.snow.hand.balls.total_mass(),
            active_lightning_segments: self.hydro.bolt_segments.len(),
            cloud_to_cloud_sheet: self.hydro.bolt_is_sheet && !self.hydro.bolt_segments.is_empty(),
            wake_count: self.snow.wakes.len(),
            updraft_energy: self.snow.flow.total_energy(),
            patch_ledger: self.patch_ledger,
        }
    }

    pub fn checkpoint(&self) -> EnvironmentCheckpoint {
        let glaze_avg = if self.hydro.glaze_ground.is_empty() {
            0.0
        } else {
            (self.hydro.glaze_total() / (self.hydro.glaze_ground.len() as f64)) as f32
        };
        EnvironmentCheckpoint {
            report: self.report,
            patch_ledger: self.patch_ledger,
            sim_time_s: self.snow.sim_time_s,
            snow_exposure_s: self.snow.exposure_s,
            drift_fill: self.snow.drift.fill(),
            glaze_avg,
            water_total: self.hydro.surface_water_total(),
            local_stock: self.encode_stock(),
        }
    }

    pub fn restore(&mut self, cp: &EnvironmentCheckpoint) {
        self.enabled = true;
        self.report = cp.report;
        self.patch_ledger = cp.patch_ledger;
        self.snow.sim_time_s = cp.sim_time_s;
        self.snow.exposure_s = cp.snow_exposure_s;
        let fill = cp.drift_fill.clamp(0.0, 1.0);
        for i in 0..self.snow.drift.width {
            let d = self.snow.drift.full_depth[i] * fill;
            self.snow.drift.depth[i] = d;
            self.snow.drift.mass[i] = d;
        }
        if cp
            .local_stock
            .as_deref()
            .is_some_and(|data| self.restore_stock(data))
        {
            self.apply_report(&cp.report);
            return;
        }
        self.hydro.glaze_ground.fill(cp.glaze_avg.max(0.0));
        if !self.hydro.water_depth.is_empty() {
            let per = (cp.water_total / (self.hydro.water_depth.len() as f64)) as f32;
            self.hydro.water_depth.fill(per.max(0.0));
        }
        self.apply_report(&cp.report);
    }

    pub fn collect_samples(&self, out: &mut Vec<SubpixelSample>) {
        if !self.enabled {
            return;
        }
        self.atmos
            .collect_samples(&self.report, self.cols, self.bounds, out);
        self.hydro
            .collect_samples(&self.report, self.cols, self.bounds, out);
        // Snow draws last so foreground snowmen & facial features are never overwritten by rain/puddles.
        self.snow.collect_samples(out);
    }

    pub fn collect_bg_tints(&self, out: &mut Vec<CellBgTint>) {
        out.clear();
        if !self.enabled {
            return;
        }
        self.atmos.collect_bg_tints(
            &self.report,
            self.cols,
            self.bounds,
            self.hydro.current_flash(),
            out,
        );
    }
}
