//! Atmospheric optics, astronomical sky (Sun/twilight/J2000 stars/synodic Moon/meteor),
//! dual-deck FBM clouds with independent upper/lower wind, valley fog, smoke/haze,
//! frontal & sea-breeze/cyclone wind modulation, and geometrically positioned 42° rainbow
//! (`BM-124`, `weathersim.md` §7, `Environmental-State-and-Backmux-Snow.md` §§C1–C3, E/E1).
//!
//! Strictly zero birds or crickets.
use crate::plan_exec::SubpixelSample;
use backmux_weather::{CloudGenus, EnvironmentReport, FrontKind};
use fluitty_scene_api::{CellBgTint, PlayableBounds};
use std::f32::consts::{PI, TAU};

/// Compact J2000 bright star catalog `(ra_centideg, dec_centideg, mag_centi)`.
const BRIGHT_STARS: &[(i16, i16, i16)] = &[
    (210, 2909, 207),
    (229, 5915, 228),
    (657, -4231, 240),
    (2443, -5724, 45),
    (3097, 4233, 210),
    (3795, 8926, 197),
    (5108, 4986, 179),
    (6898, 1651, 87),
    (7863, -820, 18),
    (7917, 4600, 8),
    (8128, 635, 164),
    (8405, -120, 169),
    (8879, 741, 45),
    (9599, -5270, -62),
    (10129, -1672, -144),
    (11483, 522, 40),
    (11633, 2803, 116),
    (13830, -6972, 167),
    (15209, 1197, 136),
    (-17335, -6310, 77),
    (-15870, -1116, 98),
    (-14904, -6037, 61),
    (-14608, 1918, -5),
    (-14010, -6083, -1),
    (-11265, -2643, 106),
    (-9660, -3710, 162),
    (-8077, 3878, 3),
    (-6230, 887, 76),
    (-4964, 4528, 125),
    (-1559, -2962, 117),
];

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default)]
pub struct AtmosphereState {
    pub sim_time_s: f64,
    pub lower_cloud_drift: f32,
    pub upper_cloud_drift: f32,
    pub effective_wind_x: f32,
    pub rainbow_intensity: f32,
    pub cloud_cover_grid: Vec<f32>,
    pub cloud_rows: usize,
    pub cloud_cols: usize,
}

#[inline]
fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

fn smooth_noise(seed: u32, x: f32, y: f32) -> f32 {
    let (xi, yi) = (x.floor() as i32, y.floor() as i32);
    let (xf, yf) = (x - xi as f32, y - yi as f32);
    let ux = xf * xf * (3.0 - 2.0 * xf);
    let uy = yf * yf * (3.0 - 2.0 * yf);
    let corner = |dx: i32, dy: i32| {
        let h = hash_u32(
            seed ^ ((xi + dx) as u32).wrapping_mul(0x8da6_b343)
                ^ ((yi + dy) as u32).wrapping_mul(0xd816_3841),
        );
        (h & 0xffff) as f32 / 65535.0
    };
    let a = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * ux;
    let b = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * ux;
    a + (b - a) * uy
}

impl AtmosphereState {
    pub fn step(
        &mut self,
        dt_s: f64,
        report: &EnvironmentReport,
        cols: u16,
        rows: u16,
        has_wet_ground: bool,
    ) {
        self.sim_time_s += dt_s;
        let t = self.sim_time_s as f32;
        let gust = if report.gustiness > 0.0 {
            report.gustiness.clamp(0.0, 1.0) * 0.35 * (t * 1.15).sin()
        } else {
            0.0
        };
        // Frontal / sea-breeze / cyclone eye-lull and wind-reversal modulation (Transitions 9, 10, 23, 24).
        let base_wind = match report.front_kind {
            FrontKind::None => report.wind_x,
            FrontKind::Warm => report.wind_x * (0.85 + 0.3 * report.front_progress.clamp(0.0, 1.0)),
            FrontKind::Cold => {
                let p = report.front_progress.clamp(0.0, 1.0);
                let shift = if p < 0.5 { 1.0 } else { -1.0 };
                let squall = 1.0 + 0.45 * (1.0 - (2.0 * p - 1.0).abs());
                report.wind_x * shift * squall
            }
            FrontKind::Occluded => {
                report.wind_x * (1.0 - 0.35 * report.front_progress.clamp(0.0, 1.0))
            }
            FrontKind::SeaBreeze => {
                let diurnal = (report.solar_arc * PI).sin() * 2.0 - 1.0;
                (report.wind_x + 0.45 * diurnal).clamp(-1.5, 1.5)
            }
            FrontKind::CycloneBand => {
                let p = report.front_progress.clamp(0.0, 1.0);
                // Outer bands (0..0.38) -> calm eye lull (0.42..0.58) -> reversed eyewall (0.62..1.0).
                if (0.42..=0.58).contains(&p) {
                    report.wind_x * 0.05
                } else if p > 0.58 {
                    -report.wind_x
                } else {
                    report.wind_x
                }
            }
        };
        self.effective_wind_x = (base_wind + gust).clamp(-1.5, 1.5);
        let upper_wind = report.upper_wind_x.unwrap_or(self.effective_wind_x * 1.35);
        self.lower_cloud_drift += self.effective_wind_x * (dt_s as f32) * 1.4;
        self.upper_cloud_drift += upper_wind * (dt_s as f32) * 1.8;

        // Recompute dual-deck cloud coverage grid (`cloud_rows = 30%` of viewport, up to 10 rows).
        let cw = usize::from(cols.max(1));
        let ch = ((f32::from(rows) * 0.30).ceil() as usize)
            .clamp(2, 10)
            .min(usize::from(rows.max(1)));
        self.cloud_cols = cw;
        self.cloud_rows = ch;
        self.cloud_cover_grid.resize(cw * ch, 0.0);
        let cov = report.cloud_cover.clamp(0.0, 1.0);
        if cov <= 0.01 {
            self.cloud_cover_grid.fill(0.0);
        } else {
            let genus_scale = match report.cloud_genus {
                CloudGenus::Cirrus | CloudGenus::Cirrostratus => 0.55,
                CloudGenus::Cumulonimbus | CloudGenus::Nimbostratus => 1.25,
                CloudGenus::Stratus => 1.10,
                _ => 1.0,
            };
            for r in 0..ch {
                let depth_f = (r as f32 + 0.5) / (ch as f32);
                let vertical_env = (1.0 - depth_f * 0.55).max(0.15);
                for c in 0..cw {
                    let x = c as f32;
                    let y = r as f32;
                    let upper = smooth_noise(0xc101, x * 0.06 - self.upper_cloud_drift, y * 0.35);
                    let lower = smooth_noise(0xc102, x * 0.10 - self.lower_cloud_drift, y * 0.45);
                    let raw = (0.45 * upper + 0.55 * lower) * vertical_env * genus_scale;
                    let c_val = ((raw + cov - 0.55) * 1.7).clamp(0.0, 1.0);
                    self.cloud_cover_grid[r * cw + c] = c_val;
                }
            }
        }

        // Geometric 42° primary rainbow: appears when direct sunlight coexists with local rain,
        // distant rain (`distant_rain_flux > 0` with zero local rain!), or post-rain wet mist,
        // and solar elevation is low enough (`sin(arc*PI) < 0.78`) for the apex to rise above horizon.
        let sun = report.effective_sunlight();
        let solar_elev = (report.solar_arc.clamp(0.0, 1.0) * PI).sin();
        let droplets = report
            .rain_flux
            .max(report.distant_rain_flux)
            .max(if has_wet_ground { 0.35 } else { 0.0 });
        let target_bow = if sun > 0.25 && droplets > 0.08 && solar_elev < 0.85 {
            (sun * droplets * (1.0 - solar_elev * 0.65)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.rainbow_intensity +=
            (target_bow - self.rainbow_intensity) * (dt_s as f32 * 2.5).min(1.0);
    }

    pub fn cloud_density_at(&self, row: usize, col: usize) -> f32 {
        if row >= self.cloud_rows || col >= self.cloud_cols {
            return 0.0;
        }
        self.cloud_cover_grid
            .get(row * self.cloud_cols + col)
            .copied()
            .unwrap_or(0.0)
    }

    pub fn has_active_animation(&self, report: &EnvironmentReport) -> bool {
        let moving_clouds = report.cloud_cover > 0.02
            && (report.wind_x.abs() > 0.02
                || self.effective_wind_x.abs() > 0.02
                || report.upper_wind_x.is_some_and(|w| w.abs() > 0.02));
        let rainbow_due = report.effective_sunlight() > 0.25
            && (report.rain_flux > 0.08 || report.distant_rain_flux > 0.08)
            && (report.solar_arc.clamp(0.0, 1.0) * PI).sin() < 0.85;
        report.fog_density > 0.02
            || report.smoke_haze > 0.02
            || moving_clouds
            || rainbow_due
            || self.rainbow_intensity > 0.05
    }

    /// Emit astronomical Braille subpixel dots (J2000 stars, synodic Moon, rare night meteor,
    /// geometric 42° rainbow arc).
    pub fn collect_samples(
        &self,
        report: &EnvironmentReport,
        cols: u16,
        bounds: PlayableBounds,
        out: &mut Vec<SubpixelSample>,
    ) {
        let w_px = u32::from(cols.max(1)) * 2;
        let h_px = u32::from(bounds.ground_rows()) * 4;
        let y_min = u32::from(bounds.row_start) * 4;
        let t = self.sim_time_s as f32;

        // Night sky: stars & synodic Moon visible when daylight < 0.9 and not occluded by dense cloud.
        if report.daylight < 0.9 {
            let night = (1.0 - report.daylight.clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let (sl, cl) = report.latitude_rad.sin_cos();
            for &(ra, dec, mag) in BRIGHT_STARS {
                let (sh, ch) = (report.sidereal_rad - (ra as f32 * 0.01).to_radians()).sin_cos();
                let (sd, cd) = (dec as f32 * 0.01).to_radians().sin_cos();
                let up = sl * sd + cl * cd * ch;
                if up <= 0.0 {
                    continue;
                }
                let az = (-cd * sh).atan2(cl * sd - sl * cd * ch);
                let x = ((0.5 + az / TAU).rem_euclid(1.0) * (w_px as f32)) as u32;
                let y = (up.min(1.0).acos() / PI * (h_px as f32)) as u32;
                if x >= w_px || y < y_min || y >= h_px {
                    continue;
                }
                if self.cloud_density_at((y / 4) as usize, (x / 2) as usize) > 0.45 {
                    continue;
                }
                let pulse = 0.78 + 0.22 * (t * 1.1 + ra as f32 * 0.01).sin();
                let v = ((225.0 - mag as f32 * 0.35).clamp(110.0, 250.0) * pulse * night) as u8;
                if v >= 32 {
                    out.push(SubpixelSample {
                        x_px: x,
                        y_px: y,
                        rgb: [v, v, v.saturating_add(12)],
                        alpha: 210,
                    });
                }
            }
            // Synodic Moon disc carved by real terminator (`0.0` new .. `0.5` full).
            let phase = report.lunar_phase.rem_euclid(1.0);
            let illum = 0.5 * (1.0 - (phase * TAU).cos());
            if illum >= 0.05 && report.daylight < 0.45 && report.cloud_cover < 0.85 {
                let az = (report.sidereal_rad / TAU + phase + 0.35).rem_euclid(1.0);
                let cx = ((0.14 + 0.72 * az) * (w_px as f32)).round() as i32;
                let cy = ((0.22 - 0.10 * (az * PI).sin()) * (h_px as f32)).round() as i32;
                let waxing = phase < 0.5;
                let term = (phase * TAU).cos();
                let v = ((150.0 + 100.0 * illum) * night).clamp(60.0, 252.0) as u8;
                for dy in -3..=3 {
                    for dx in -3..=3 {
                        let nx = dx as f32 / 2.6;
                        let ny = dy as f32 / 2.6;
                        if nx * nx + ny * ny > 1.05 {
                            continue;
                        }
                        let x_edge = (1.0 - ny * ny).max(0.0).sqrt();
                        let lit = if waxing {
                            nx >= term * x_edge
                        } else {
                            nx <= -term * x_edge
                        };
                        let px = cx + dx;
                        let py = cy + dy;
                        if lit
                            && px >= 0
                            && py >= (y_min as i32)
                            && (px as u32) < w_px
                            && (py as u32) < h_px
                        {
                            out.push(SubpixelSample {
                                x_px: px as u32,
                                y_px: py as u32,
                                rgb: [v, v.saturating_sub(4), v.saturating_sub(18)],
                                alpha: 235,
                            });
                        }
                    }
                }
            }
        }

        // Geometrically positioned 42° primary rainbow arc opposite the Sun (`solar_arc`).
        if self.rainbow_intensity > 0.10 && w_px >= 24 && h_px >= 16 {
            let anti_sun_x = (1.0 - report.solar_arc.clamp(0.0, 1.0)) * (w_px as f32);
            let r_outer = (h_px as f32 * 0.75).min(w_px as f32 * 0.42).max(10.0);
            const BANDS: [[u8; 3]; 5] = [
                [245, 72, 62],
                [248, 165, 48],
                [235, 228, 72],
                [76, 215, 118],
                [84, 152, 248],
            ];
            let steps = 48usize;
            for (bi, &rgb) in BANDS.iter().enumerate() {
                let rad = (r_outer - bi as f32 * 1.1).max(4.0);
                for s in 0..=steps {
                    let ang = PI * (s as f32) / (steps as f32);
                    let px = (anti_sun_x + rad * ang.cos()).round() as i32;
                    let py = (h_px as f32 - 2.0 - rad * ang.sin()).round() as i32;
                    if px >= 0 && py >= (y_min as i32) && (px as u32) < w_px && (py as u32) < h_px {
                        out.push(SubpixelSample {
                            x_px: px as u32,
                            y_px: py as u32,
                            rgb,
                            alpha: (self.rainbow_intensity * 195.0).clamp(100.0, 220.0) as u8,
                        });
                    }
                }
            }
        }
    }

    /// Emit sparse per-cell background atmospheric tints (twilight, cloud deck, fog, smoke/haze).
    pub fn collect_bg_tints(
        &self,
        report: &EnvironmentReport,
        cols: u16,
        bounds: PlayableBounds,
        lightning_flash: f32,
        out: &mut Vec<CellBgTint>,
    ) {
        let r0 = bounds.row_start;
        let r1 = bounds.ground_rows();
        let rows_f = f32::from(r1.saturating_sub(r0).max(1));
        let t = self.sim_time_s as f32;
        let edge_sun =
            (1.0 - (report.solar_arc * (1.0 - report.solar_arc) * 14.0).min(1.0)) * report.daylight;
        let twilight = (((1.0 - (2.0 * report.daylight - 1.0).abs()) * 0.85).max(edge_sun * 0.75))
            * (1.0 - report.cloud_cover * 0.7);
        let fog = report.fog_density.clamp(0.0, 1.0);
        let smoke = report.smoke_haze.clamp(0.0, 1.0);

        if twilight < 0.14
            && report.cloud_cover < 0.08
            && fog < 0.05
            && smoke < 0.05
            && lightning_flash < 0.08
        {
            return;
        }

        for row in r0..r1 {
            let v = f32::from(row - r0) / rows_f;
            let fog_v = fog * (0.25 + 0.75 * v.powf(1.35));
            for col in 0..cols {
                let cloud = self.cloud_density_at(usize::from(row), usize::from(col));
                let mut rgb = [0u8; 3];
                let mut alpha = 0u8;

                if cloud > 0.25 {
                    let lit = (lightning_flash * 160.0) as u8;
                    rgb = [
                        44u8.saturating_add(lit),
                        50u8.saturating_add(lit),
                        68u8.saturating_add(lit),
                    ];
                    alpha = (cloud * 70.0 + lightning_flash * 90.0).min(165.0) as u8;
                } else if fog_v > 0.18 {
                    let n = smooth_noise(
                        0xf061,
                        f32::from(col) * 0.04 - t * self.effective_wind_x * 0.35,
                        f32::from(row) * 0.14,
                    );
                    let a = (fog_v * (0.55 + 0.45 * n) * 95.0).min(120.0) as u8;
                    if a >= 14 {
                        rgb = [165, 178, 192];
                        alpha = a;
                    }
                } else if smoke > 0.15 {
                    rgb = [138, 108, 86];
                    alpha = (smoke * 72.0).min(90.0) as u8;
                } else if twilight > 0.18 && v > 0.55 {
                    let band = ((v - 0.55) / 0.45).powi(2) * twilight;
                    let a = (band * 85.0).min(95.0) as u8;
                    if a >= 12 {
                        rgb = [215, 118, 74];
                        alpha = a;
                    }
                } else if lightning_flash > 0.15 {
                    rgb = [208, 224, 255];
                    alpha = (lightning_flash * 75.0).min(95.0) as u8;
                }

                if alpha >= 12 {
                    out.push(CellBgTint {
                        optics: None,
                        row,
                        col,
                        rgb,
                        alpha,
                    });
                }
            }
        }
    }
}
