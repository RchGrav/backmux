//! Persistent hydrology (3-layer rain, glyph-edge bead retention, surface water runoff,
//! drizzle damp spots, sun-on-wet-ground glint, freezing rain/glaze) and electrical storms
//! (dry/approaching/departing/thundersnow + non-clipped `tanh` cloud-to-cloud sheet lightning).
//!
//! No erasure when rain stops; zero birds or crickets (`BM-124`).
use crate::env_sim::atmosphere::AtmosphereState;
use crate::snow_ref::math::{SnowRng, SplitMixSnowRng};
use crate::snow_ref::supports::LedgeCaps;
use backmux_weather::EnvironmentReport;
use fluitty_scene_api::PlayableBounds;

const FALL_DT: f32 = 0.36;
const MAX_DROPS: usize = 2560;
const MAX_BOLT_SEGS: usize = 320;

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug)]
pub struct RainDrop {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub terminal: f32,
    pub layer: u8,
    pub freezing: bool,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug)]
pub struct BoltSegment {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub level: f32,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug)]
pub struct Spark {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub life: f32,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct HydroStormState {
    pub drops: Vec<RainDrop>,
    pub rain_source_accum: f32,
    /// Persistent surface water depth in Braille dots per half-column (`0..2*cols`).
    pub layer: fluitty_core::layer::Layer,
    pub falling_ice: Vec<super::history::Ice>,
    pub water_depth: Vec<f32>,
    /// Retained glyph-edge water beads per half-column (drip after rain stops).
    pub retained_beads: Vec<f32>,
    /// Drizzle damp spots along dry ground (`0..2*cols`).
    pub damp_spots: Vec<f32>,
    /// Ground glaze ice crust thickness per half-column (`0..2*cols`).
    pub glaze_ground: Vec<f32>,
    pub total_infiltrated: f64,
    pub total_evaporated: f64,
    /// Active lightning channel segments (cloud-to-cloud `sheet` or cloud-to-ground).
    pub bolt_segments: Vec<BoltSegment>,
    pub bolt_is_sheet: bool,
    pub bolt_age_s: f32,
    pub next_bolt_s: f32,
    pub last_strike_seq: u64,
    pub flash_strength: f32,
    pub sparks: Vec<Spark>,
    rng: SplitMixSnowRng,
}

impl HydroStormState {
    pub fn new(cols: u16, seed: u64) -> Self {
        let w = usize::from(cols.max(1)) * 2;
        Self {
            drops: Vec::new(),
            rain_source_accum: 0.0,
            layer: fluitty_core::layer::Layer::new(w),
            falling_ice: Vec::new(),
            water_depth: vec![0.0; w],
            retained_beads: vec![0.0; w],
            damp_spots: vec![0.0; w],
            glaze_ground: vec![0.0; w],
            total_infiltrated: 0.0,
            total_evaporated: 0.0,
            bolt_segments: Vec::new(),
            bolt_is_sheet: false,
            bolt_age_s: 10.0,
            next_bolt_s: 1.5,
            last_strike_seq: 0,
            flash_strength: 0.0,
            sparks: Vec::new(),
            rng: SplitMixSnowRng::new(seed ^ 0x5700_4149),
        }
    }

    pub fn resize(&mut self, cols: u16) {
        let w = usize::from(cols.max(1)) * 2;
        if self.water_depth.len() == w {
            return;
        }
        // Match the landing rule. Preserve surviving columns and move only
        // clipped ice to the last site before a checkpoint can capture it.
        for ice in &mut self.falling_ice {
            ice.x = ice.x.min(w - 1);
        }
        self.layer.resize(w);
        self.water_depth.resize(w, 0.0);
        self.retained_beads.resize(w, 0.0);
        self.damp_spots.resize(w, 0.0);
        self.glaze_ground.resize(w, 0.0);
    }

    pub fn surface_water_total(&self) -> f64 {
        self.water_depth.iter().map(|&v| f64::from(v)).sum()
    }

    pub fn retained_beads_total(&self) -> f64 {
        self.retained_beads.iter().map(|&v| f64::from(v)).sum()
    }

    pub fn damp_ground_total(&self) -> f64 {
        self.damp_spots.iter().map(|&v| f64::from(v)).sum()
    }

    pub fn glaze_total(&self) -> f64 {
        self.glaze_ground.iter().map(|&v| f64::from(v)).sum()
    }

    pub fn has_wet_surface(&self) -> bool {
        self.surface_water_total() > 0.05 || self.damp_ground_total() > 0.05
    }

    pub fn add_meltwater(&mut self, amount_dots: f32) {
        if amount_dots <= 0.0 || self.water_depth.is_empty() {
            return;
        }
        let per_col = amount_dots / (self.water_depth.len() as f32);
        for d in &mut self.water_depth {
            *d = (*d + per_col).min(8.0);
        }
    }

    pub fn has_active_work(&self, report: &EnvironmentReport) -> bool {
        self.has_active_work_scaled(report, report.rain_flux.clamp(0.0, 5.0))
    }

    pub fn has_active_work_scaled(
        &self,
        report: &EnvironmentReport,
        effective_rain_rate: f32,
    ) -> bool {
        effective_rain_rate > 0.001
            || report.thunder_intensity > 0.001
            || report.lightning_strike_seq != self.last_strike_seq
            || !self.drops.is_empty()
            || !self.sparks.is_empty()
            || (!self.bolt_segments.is_empty() && self.bolt_age_s < 0.85)
            || self.layer.active(&self.water_depth, report.drain_open)
            || !self.falling_ice.is_empty()
            || (report.ambient_c < -0.2 && self.water_depth.iter().any(|&h| h > 0.01))
            || (report.ambient_c > 0.2 && self.glaze_ground.iter().any(|&h| h > 0.01))
            || (self.retained_beads_total() > 0.05)
            || (report.effective_sunlight() > 0.2
                && (self.damp_ground_total() > 0.05 || self.surface_water_total() > 0.05))
    }

    /// Trigger an explicit lightning bolt (cloud-to-cloud `sheet` or cloud-to-ground).
    pub fn trigger_lightning(
        &mut self,
        cols: u16,
        bounds: PlayableBounds,
        atmos: &AtmosphereState,
        force_sheet: Option<bool>,
    ) {
        let w_px = f32::from(cols.max(1)) * 2.0;
        let h_px = f32::from(bounds.ground_rows()) * 4.0;
        let cloud_h = (f32::from(bounds.ground_rows()) * 0.30).clamp(2.0, 10.0) * 4.0;
        let sheet = force_sheet.unwrap_or_else(|| self.rng.next_f64() < 0.35);
        self.bolt_is_sheet = sheet;
        self.bolt_segments.clear();
        self.bolt_age_s = 0.0;
        self.flash_strength = 0.70 + (self.rng.next_f64() as f32) * 0.30;

        let x0 = (0.15 + (self.rng.next_f64() as f32) * 0.70) * w_px;
        if sheet {
            // Cloud-to-cloud sheet lightning anchored to dense cloud pockets with pre-subdivision
            // `tanh` room scaling — NEVER post-hoc clipping to a flat horizontal band!
            let mut end_x = w_px * (0.08 + (self.rng.next_f64() as f32) * 0.30);
            if x0 < w_px * 0.5 {
                end_x = w_px - end_x;
            }
            let mut cur_x = x0;
            let mut cur_y = self.cloud_anchor(cur_x, cloud_h, atmos);
            let spans = 3 + ((end_x - x0).abs() / 36.0).min(7.0) as usize;
            for k in 1..=spans {
                let jitter = if k == spans {
                    0.0
                } else {
                    ((self.rng.next_f64() as f32) - 0.5) * 0.50
                };
                let u = ((k as f32) + jitter) / (spans as f32);
                let nx = x0 + (end_x - x0) * u;
                let ny = self.cloud_anchor(nx, cloud_h, atmos);
                self.subdivide_bolt(cur_x, cur_y, nx, ny, 4, 1.0, true, cloud_h, atmos);
                cur_x = nx;
                cur_y = ny;
            }
        } else {
            let x1 = (x0 + ((self.rng.next_f64() as f32) - 0.5) * 0.45 * w_px)
                .clamp(2.0, (w_px - 2.0).max(2.0));
            let y0 = cloud_h * (0.30 + (self.rng.next_f64() as f32) * 0.35);
            let y1 = h_px * (0.72 + (self.rng.next_f64() as f32) * 0.25);
            self.subdivide_bolt(x0, y0, x1, y1, 6, 1.0, false, cloud_h, atmos);
            for _ in 0..16 {
                if self.sparks.len() >= 96 {
                    break;
                }
                let a = -std::f32::consts::PI * (0.08 + (self.rng.next_f64() as f32) * 0.84);
                let v = 0.8 + (self.rng.next_f64() as f32) * 2.2;
                self.sparks.push(Spark {
                    x: x1,
                    y: y1,
                    vx: a.cos() * v,
                    vy: a.sin() * v,
                    life: 0.35 + (self.rng.next_f64() as f32) * 0.45,
                });
            }
        }
    }

    fn cloud_anchor(&mut self, x_px: f32, cloud_h: f32, atmos: &AtmosphereState) -> f32 {
        let mut best_score = -1.0f32;
        let mut best_y = cloud_h * 0.5;
        let col = (x_px / 2.0).max(0.0) as usize;
        for _ in 0..6 {
            let cand = (0.12 + (self.rng.next_f64() as f32) * 0.79) * cloud_h;
            let row = (cand / 4.0) as usize;
            let score = (self.rng.next_f64() as f32) + atmos.cloud_density_at(row, col);
            if score > best_score {
                best_score = score;
                best_y = cand;
            }
        }
        best_y
    }

    #[allow(clippy::too_many_arguments)]
    fn subdivide_bolt(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        depth: u8,
        level: f32,
        sheet: bool,
        cloud_h: f32,
        atmos: &AtmosphereState,
    ) {
        if depth == 0 || self.bolt_segments.len() >= MAX_BOLT_SEGS - 1 {
            if self.bolt_segments.len() < MAX_BOLT_SEGS {
                self.bolt_segments.push(BoltSegment {
                    x0,
                    y0,
                    x1,
                    y1,
                    level,
                });
            }
            return;
        }
        let len = (x1 - x0).hypot(y1 - y0);
        let offset = ((self.rng.next_f64() as f32) - 0.5) * 0.45;
        let mx = (x0 + x1) * 0.5 + offset * (y1 - y0);
        let mut my = (y0 + y1) * 0.5 - offset * (x1 - x0);
        if sheet {
            // Smooth pre-subdivision `tanh` room scaling prevents flat horizontal shelf clipping!
            let mid = (y0 + y1) * 0.5;
            let room = if my < mid {
                mid
            } else {
                (cloud_h - mid).max(0.5)
            };
            my = mid + room * 0.85 * ((my - mid) / room.max(0.1)).tanh();
        }
        self.subdivide_bolt(x0, y0, mx, my, depth - 1, level, sheet, cloud_h, atmos);
        self.subdivide_bolt(mx, my, x1, y1, depth - 1, level, sheet, cloud_h, atmos);
        if depth >= 3 && level > 0.5 && self.rng.next_f64() < 0.35 {
            let dir = if self.rng.next_f64() < 0.5 { -1.0 } else { 1.0 };
            let bx = mx + dir * len * (0.4 + (self.rng.next_f64() as f32) * 0.4);
            let by = if sheet {
                self.cloud_anchor(bx, cloud_h, atmos)
            } else {
                my + len * (0.4 + (self.rng.next_f64() as f32) * 0.3)
            };
            self.subdivide_bolt(
                mx,
                my,
                bx,
                by,
                depth - 2,
                level * 0.55,
                sheet,
                cloud_h,
                atmos,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_16ms(
        &mut self,
        dt_s: f32,
        report: &EnvironmentReport,
        effective_rain_rate: f32,
        cols: u16,
        bounds: PlayableBounds,
        occupancy: &[u8],
        atmos: &AtmosphereState,
        ledges: &mut LedgeCaps,
    ) -> (f64, f64, f64) {
        self.resize(cols);
        let w_px = f32::from(cols.max(1)) * 2.0;
        let h_px = f32::from(bounds.ground_rows()) * 4.0;
        let wind = atmos.effective_wind_x * 2.4;
        let mut rain_landed = 0.0f64;
        let mut frozen_glaze = 0.0f64;
        let mut evaporated = 0.0f64;

        // 1. Advance airborne raindrops (3 depth layers; orthogonal wind & rain_flux).
        let mut i = 0;
        while i < self.drops.len() {
            let mut d = self.drops[i];
            let ratio = d.vy / d.terminal.max(0.2);
            d.vy += FALL_DT * 0.24 * (1.0 - ratio * ratio);
            d.vx += FALL_DT * (0.24 / d.terminal.max(0.2)) * (wind - d.vx);
            let next_x = (d.x + FALL_DT * d.vx).rem_euclid(w_px);
            let cur_col = ((d.x / 2.0) as usize).min(usize::from(cols.saturating_sub(1)));
            let next_col = ((next_x / 2.0) as usize).min(usize::from(cols.saturating_sub(1)));
            let cur_row = ((d.y / 4.0).max(0.0) as usize)
                .min(usize::from(bounds.ground_rows().saturating_sub(1)));
            let hit_div = cur_col != next_col
                && occupancy
                    .get(cur_row * usize::from(cols.max(1)) + next_col)
                    .copied()
                    == Some(2);
            if hit_div {
                d.vx *= -0.45;
            } else {
                d.x = next_x;
            }
            d.y += FALL_DT * d.vy;

            let xi = (d.x as usize).min(self.water_depth.len().saturating_sub(1));
            let row = (d.y / 4.0).floor() as i32;
            let hit_text = row > 0
                && row < i32::from(bounds.ground_rows())
                && d.layer == 2
                && occupancy
                    .get((row as usize) * usize::from(cols.max(1)) + (xi / 2))
                    .copied()
                    .unwrap_or(0)
                    != 0;
            if hit_text || d.y >= h_px - 0.5 {
                rain_landed += 1.0;
                if d.freezing || report.ambient_c <= 0.0 {
                    if hit_text {
                        ledges.deposit_glaze(xi, 0.35);
                    } else if let Some(g) = self.glaze_ground.get_mut(xi) {
                        *g = (*g + 0.12).min(3.5);
                    }
                    frozen_glaze += 1.0;
                } else if hit_text {
                    if let Some(b) = self.retained_beads.get_mut(xi) {
                        *b = (*b + 0.5).min(3.0);
                    }
                } else if report.rain_flux <= 0.22 && self.water_depth[xi] < 0.05 {
                    if let Some(sp) = self.damp_spots.get_mut(xi) {
                        *sp = (*sp + 0.8).min(4.0);
                    }
                } else if let Some(wd) = self.water_depth.get_mut(xi) {
                    *wd = (*wd + 0.35).min(8.0);
                }
                self.drops.swap_remove(i);
                continue;
            }
            self.drops[i] = d;
            i += 1;
        }

        // 2. Emit new raindrops according to `effective_rain_rate` (supports 20%..500% scaling & mixed phase).
        let eff_rain = effective_rain_rate.clamp(0.0, 5.0);
        if eff_rain > 0.001 && self.drops.len() < MAX_DROPS {
            const TERM: [f32; 3] = [1.05, 1.75, 2.55];
            self.rain_source_accum += eff_rain * f32::from(cols) * 0.055;
            let count = (self.rain_source_accum.floor() as usize).min(MAX_DROPS - self.drops.len());
            self.rain_source_accum -= count as f32;
            for _ in 0..count {
                let layer = (self.rng.next_f64() * 3.0) as u8;
                let term =
                    TERM[(layer as usize).min(2)] * (0.86 + (self.rng.next_f64() as f32) * 0.26);
                let freezing = report.freezing_rain_mix > 0.0
                    && (self.rng.next_f64() as f32) < report.freezing_rain_mix;
                self.drops.push(RainDrop {
                    x: (self.rng.next_f64() as f32) * w_px,
                    y: (f32::from(bounds.row_start) * 4.0) - (self.rng.next_f64() as f32) * 4.0,
                    vx: wind * 0.45,
                    vy: term * 0.42,
                    terminal: term,
                    layer,
                    freezing,
                });
            }
        }

        // 3. Persistent surface water smoothing, bead dripping, refreeze, drainage, and solar drying.
        for x in 0..self.retained_beads.len() {
            if self.retained_beads[x] > 0.01 {
                let drip = (0.18 * dt_s).min(self.retained_beads[x]);
                self.retained_beads[x] -= drip;
                if report.ambient_c <= 0.0 {
                    self.glaze_ground[x] = (self.glaze_ground[x] + drip * 0.5).min(3.5);
                } else {
                    self.water_depth[x] = (self.water_depth[x] + drip).min(8.0);
                }
            }
        }
        let n = self.water_depth.len();
        self.step_ice(dt_s, h_px);
        self.layer
            .advance(&mut self.water_depth, dt_s, report.drain_open);
        // Freeze standing water into glaze when ambient_c < 0, or drain/evaporate under sun.
        let sun = report.effective_sunlight();
        for x in 0..n {
            if report.ambient_c < -0.2 && self.water_depth[x] > 0.01 {
                let fr = ((-report.ambient_c) * 0.12 * dt_s).min(self.water_depth[x]);
                self.water_depth[x] -= fr;
                self.glaze_ground[x] = (self.glaze_ground[x] + fr).min(3.5);
                frozen_glaze += f64::from(fr);
            } else if report.ambient_c > 0.2 && self.glaze_ground[x] > 0.01 {
                let ml = (report.ambient_c * 0.08 * dt_s).min(self.glaze_ground[x]);
                self.glaze_ground[x] -= ml;
                self.water_depth[x] = (self.water_depth[x] + ml).min(8.0);
            }
            if sun > 0.2 && effective_rain_rate <= 0.01 {
                let ev_d = (sun * 0.16 * dt_s).min(self.damp_spots[x]);
                self.damp_spots[x] -= ev_d;
                let ev_w = (sun * 0.04 * dt_s).min(self.water_depth[x]);
                self.water_depth[x] -= ev_w;
                evaporated += f64::from(ev_d + ev_w);
                self.total_evaporated += f64::from(ev_d + ev_w);
            }
        }

        // 4. Electrical storm scheduling (supports dry thunderstorms & thundersnow!).
        self.bolt_age_s += dt_s;
        if report.lightning_strike_seq != self.last_strike_seq {
            self.last_strike_seq = report.lightning_strike_seq;
            self.trigger_lightning(cols, bounds, atmos, None);
        } else if report.thunder_intensity > 0.05 {
            self.next_bolt_s -= dt_s * (0.6 + 1.4 * report.thunder_intensity.clamp(0.0, 1.0));
            if self.next_bolt_s <= 0.0 {
                self.trigger_lightning(cols, bounds, atmos, None);
                self.next_bolt_s = 1.8 + (self.rng.next_f64() as f32) * 3.0;
            }
        }
        for sp in &mut self.sparks {
            sp.x += sp.vx;
            sp.y += sp.vy;
            sp.vy += 0.12;
            sp.life -= dt_s;
        }
        self.sparks.retain(|s| s.life > 0.0);
        if self.bolt_age_s > 0.85 {
            self.bolt_segments.clear();
        }
        (rain_landed, frozen_glaze, evaporated)
    }
}
