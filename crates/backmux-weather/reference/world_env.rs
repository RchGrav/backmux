//! Environmental simulation, `PlayableBounds`, pointer wake/segment routing,
//! divider flow deflection, and upward-scroll updraft APIs on `EngineWorld` (`BM-123`/`BM-124`).
use crate::env_sim::EnvironmentSim;
use crate::snow_ref::SnowRefEngine;
use crate::weather_sim::MATERIAL_SNOW;
use crate::world::EngineWorld;
use backmux_weather::{
    EnvImpulse, EnvironmentCheckpoint, EnvironmentReport, EnvironmentStockSnapshot,
};
use fluitty_core::pointer_queue::SequencedPointerSample;
use fluitty_scene_api::{CellBgTint, PlayableBounds, PointerPhase, PointerSample};

impl EngineWorld {
    /// Set playable physics ground/ceiling bounds distinct from raw terminal `rows` (`BM-123`).
    pub fn set_ground_bounds(&mut self, bounds: PlayableBounds) {
        if bounds.clamp_to(self.viewport().0, self.viewport().1) == self.core.ground_bounds() {
            return;
        }
        self.core.set_ground_bounds(bounds);
        self.env.resize_or_rebound(
            self.core.viewport().0,
            self.core.viewport().1,
            self.core.ground_bounds(),
        );
    }

    pub fn ground_bounds(&self) -> PlayableBounds {
        self.core.ground_bounds()
    }

    /// Apply continuous orthogonal environmental drivers without resetting snow/water stock.
    /// Automatically activates single-stock `EnvironmentSim` ownership and absorbs any legacy
    /// `ParticlePool`/`SnowBallSystem` snow so rain/snow/snowballs are never duplicated.
    pub fn apply_environment_report(&mut self, report: &EnvironmentReport) {
        if !self.env.enabled {
            let (pool, ledger) = self.core.matter_mut();
            self.env
                .absorb_legacy_pool_and_balls(pool, &mut self.snowballs, ledger);
        }
        self.env.apply_report(report);
        self.core.mark_changed();
    }

    /// Set manual precipitation rate scale (`0.0..=5.0`; e.g. `0.2` = 20%, `1.0` = 100%,
    /// `5.0` = 500%) on the unified environmental stock without resetting particles or terrain.
    pub fn set_precip_rate_scale(&mut self, scale: f32) {
        if !self.env.enabled {
            let (pool, ledger) = self.core.matter_mut();
            self.env
                .absorb_legacy_pool_and_balls(pool, &mut self.snowballs, ledger);
        }
        self.env.set_precip_rate_scale(scale);
        self.core.mark_changed();
    }

    pub fn precip_rate_scale(&self) -> f32 {
        self.env.report.precip_rate_scale
    }

    pub fn environment_report(&self) -> &EnvironmentReport {
        &self.env.report
    }

    pub fn environment_stock(&self) -> EnvironmentStockSnapshot {
        self.env.stock_snapshot()
    }

    pub fn checkpoint_environment(&self) -> EnvironmentCheckpoint {
        self.env.checkpoint()
    }

    pub fn restore_environment(&mut self, cp: &EnvironmentCheckpoint) {
        self.env.restore(cp);
        self.core.mark_changed();
    }

    pub fn env_sim(&self) -> &EnvironmentSim {
        &self.env
    }

    pub fn env_sim_mut(&mut self) -> &mut EnvironmentSim {
        &mut self.env
    }

    pub fn snow_ref(&self) -> &SnowRefEngine {
        &self.env.snow
    }

    pub fn snow_ref_mut(&mut self) -> &mut SnowRefEngine {
        &mut self.env.snow
    }

    pub fn spawn_snowman(&mut self, col_frac: f32) -> u32 {
        let id = if self.env.enabled {
            self.env.snow.spawn_snowman(f64::from(col_frac))
        } else {
            self.snowballs.spawn_snowman(
                col_frac,
                self.core.viewport().0,
                self.core.ground_bounds().ground_rows(),
                self.core.ledger_mut(),
            )
        };
        self.core.mark_changed();
        id
    }

    pub fn throw_snowball(&mut self, col: f32, row: f32, vx: f32, vy: f32, mass: f32) -> u32 {
        let id = if self.env.enabled {
            self.env.snow.throw_snowball(col, row, vx, vy, mass)
        } else {
            self.snowballs.throw_snowball(
                col,
                row,
                vx,
                vy,
                mass,
                self.core.ground_bounds().ground_rows(),
                self.core.ledger_mut(),
            )
        };
        self.core.mark_changed();
        id
    }

    /// Read-only surface/snowball grab query at `(col, row)` without mutating pointer state.
    pub fn can_grab_at(&self, col: f32, row: f32) -> bool {
        if self.env.enabled {
            return self.env.snow.can_grab_at(col, row);
        }
        if !col.is_finite() || !row.is_finite() {
            return false;
        }
        let ground_rows = self.core.ground_bounds().ground_rows();
        let cols = self.core.viewport().0;
        let cx = col.clamp(0.0, f32::from(cols.saturating_sub(1)));
        let y_row = (f32::from(ground_rows.saturating_sub(1)) - row)
            .clamp(0.0, f32::from(ground_rows.saturating_sub(1)));
        if self.snowballs.balls().iter().any(|b| {
            let dx = b.x_col - cx;
            let dy = b.y_row - y_row;
            dx * dx + dy * dy <= (b.radius_cols() + 1.5).powi(2)
        }) {
            return true;
        }
        self.core
            .pool()
            .has_settled_grains_near_xy(MATERIAL_SNOW, cx, y_row, 3.0, 2.5, ground_rows)
    }

    /// Route secondary-button pointer interaction into rolling snowballs & snowmen (`C13`).
    pub fn handle_secondary_pointer(&mut self, phase: PointerPhase, col: f32, row: f32) -> bool {
        if self.env.enabled {
            let sample = PointerSample {
                button: 2,
                is_secondary: true,
                phase,
                col,
                row,
                timestamp_ms: self.pointer_clock_ms,
            };
            let accepted = self
                .pointer_queue
                .push_batch(&[sample], self.core.primary_clock().sim_time_ns());
            if accepted > 0 {
                self.core.mark_changed();
                return true;
            }
            return false;
        }
        let ground_rows = self.core.ground_bounds().ground_rows();
        let cols = self.core.viewport().0;
        let (pool, ledger) = self.core.matter_mut();
        let changed =
            self.snowballs
                .handle_pointer(phase, col, row, cols, ground_rows, pool, ledger);
        if changed {
            self.core.mark_changed();
        }
        changed
    }

    /// Apply an explicit environmental impulse (upward-scroll column lift, radial air gust,
    /// or lightning strike).
    pub fn apply_env_impulse(&mut self, impulse: EnvImpulse) {
        match impulse {
            EnvImpulse::ScrollUpdraft {
                col_start,
                col_end,
                lines_up,
                ..
            } => {
                if lines_up > 0 {
                    let max_lift = (usize::from(lines_up).saturating_mul(24)).clamp(16, 256);
                    self.core.pool_mut().lift_settled_in_columns(
                        MATERIAL_SNOW,
                        col_start,
                        col_end,
                        lines_up,
                        max_lift,
                    );
                    self.updraft
                        .add_scroll_updraft(col_start, col_end, lines_up);
                }
            }
            EnvImpulse::RadialAir {
                col,
                row,
                vx,
                vy,
                radius_cols,
            } => {
                self.wakes.inject_radial(
                    f64::from(col) * 8.0 + 4.0,
                    f64::from(row) * 16.0 + 8.0,
                    f64::from(vx) * 8.0,
                    f64::from(vy) * 16.0,
                );
                let ground_rows = self.core.ground_bounds().ground_rows();
                let r2 = radius_cols.max(0.5).powi(2);
                let active = self.core.pool_mut().active_page_indices().to_vec();
                for idx in active {
                    if let Some(page) = self.core.pool_mut().page_mut(idx) {
                        let base_row = f32::from(page.support_row.unwrap_or(ground_rows));
                        for i in 0..page.count {
                            let pr = base_row - page.y[i];
                            let dx = page.x[i] - col;
                            let dy = pr - row;
                            if dx * dx + dy * dy <= r2 {
                                page.vx[i] += vx;
                                page.vy[i] += vy;
                                page.dwell_ms = 0;
                            }
                        }
                    }
                }
            }
            EnvImpulse::LightningStrike { .. } => {}
        }
        self.env.apply_impulse(impulse);
        self.core.mark_changed();
    }

    /// Buffer monotonic, sequenced millisecond pointer samples without stepping physics inline (`V09`).
    /// When unified `EnvironmentSim` is active, samples integrate once at tick boundaries;
    /// otherwise hover wakes record segments and secondary events route to `SnowBallSystem`.
    pub fn feed_pointer_samples(&mut self, samples: &[PointerSample]) -> bool {
        if samples.is_empty() {
            return false;
        }
        if self.env.enabled {
            let accepted = self
                .pointer_queue
                .push_batch(samples, self.core.primary_clock().sim_time_ns());
            if accepted > 0 {
                self.core.mark_changed();
                return true;
            }
            return false;
        }
        let mut ordered = samples.to_vec();
        ordered.sort_by_key(|s| s.timestamp_ms);
        let mut any_changed = false;
        for sample in ordered {
            let x_ref = f64::from(sample.col) * 8.0 + 4.0;
            let y_ref = f64::from(sample.row) * 16.0 + 8.0;
            self.wakes.record_segment(x_ref, y_ref, sample.timestamp_ms);
            if sample.is_secondary
                && self.handle_secondary_pointer(sample.phase, sample.col, sample.row)
            {
                any_changed = true;
            }
        }
        if any_changed {
            self.core.mark_changed();
        }
        any_changed
    }

    /// Buffer monotonic, sequenced nanosecond pointer samples for tick-boundary integration (`V09`).
    pub fn feed_pointer_samples_ns(&mut self, samples: &[SequencedPointerSample]) -> usize {
        let accepted = self
            .pointer_queue
            .push_batch_ns(samples, self.core.primary_clock().sim_time_ns());
        if accepted > 0 {
            self.core.mark_changed();
        }
        accepted
    }

    /// Collect per-cell atmospheric background tints (twilight, clouds, fog, lightning flash, rainbow).
    pub fn collect_cell_bg_tints(&self, out: &mut Vec<CellBgTint>) {
        self.env.collect_bg_tints(out);
    }

    /// Apply pointer wakes, upward-scroll updrafts, and divider airflow deflection to active
    /// `ParticlePool` particles before ballistic integration (`BM-123`).
    pub(crate) fn apply_flow_and_divider_forces(&mut self, dt_sec: f32, ground_rows: u16) {
        let has_wakes = !self.wakes.is_empty();
        let has_updraft = self.updraft.total_energy() > 0.002;
        let has_dividers = self.core.occupancy().contains(&2);
        if !has_wakes && !has_updraft && !has_dividers {
            return;
        }
        let ref_w = f64::from(self.core.viewport().0) * 8.0;
        let time_s = (self.pointer_clock_ms as f64) * 1e-3;
        let cols_u = usize::from(self.core.viewport().0);
        let rows_u = usize::from(self.core.viewport().1);
        let (occupancy, pool) = self.core.occupied_pool();
        let active = pool.active_page_indices().to_vec();

        for idx in active {
            let Some(page) = pool.page_mut(idx) else {
                continue;
            };
            let base_row = f32::from(page.support_row.unwrap_or(ground_rows));
            for i in 0..page.count {
                let row_f = (base_row - page.y[i]).max(0.0);
                let x_ref = f64::from(page.x[i]) * 8.0;
                let y_ref = f64::from(row_f) * 16.0;

                if has_wakes {
                    let (wx, wy) = self.wakes.sample(x_ref, y_ref, ref_w);
                    if wx != 0.0 || wy != 0.0 {
                        page.vx[i] += ((wx / 8.0) as f32) * dt_sec * 3.2;
                        page.vy[i] += ((-wy / 16.0) as f32) * dt_sec * 3.2;
                        page.dwell_ms = 0;
                    }
                }
                if has_updraft {
                    let (ux, uy) = self.updraft.air(x_ref, y_ref, time_s);
                    if ux != 0.0 || uy != 0.0 {
                        page.vx[i] += ((ux / 8.0) as f32) * dt_sec * 1.4;
                        page.vy[i] += ((-uy / 16.0) as f32) * dt_sec * 1.4;
                        page.dwell_ms = 0;
                    }
                }
                if has_dividers && page.y[i] > 0.05 {
                    let next_x = page.x[i] + page.vx[i] * dt_sec;
                    let c_cur = (page.x[i].max(0.0) as usize).min(cols_u.saturating_sub(1));
                    let c_next = (next_x.max(0.0) as usize).min(cols_u.saturating_sub(1));
                    let r_cur = (row_f as usize).min(rows_u.saturating_sub(1));
                    if c_next != c_cur && occupancy.get(r_cur * cols_u + c_next).copied() == Some(2)
                    {
                        // Vertical pane divider blocks horizontal drift and deflects downward/rebound.
                        page.vx[i] = -page.vx[i] * 0.35;
                        page.vy[i] = (page.vy[i] - 0.6).max(-18.0);
                    }
                }
            }
        }
    }
}
