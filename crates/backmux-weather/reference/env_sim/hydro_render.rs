//! Protocol-independent subpixel rasterization for raindrops, persistent standing water,
//! sun-on-wet-ground glint, glaze ice, lightning bolts, and ground sparks (`BM-124`).
use super::hydro_storm::HydroStormState;
use crate::plan_exec::SubpixelSample;
use backmux_weather::EnvironmentReport;
use fluitty_scene_api::PlayableBounds;

impl HydroStormState {
    pub fn current_flash(&self) -> f32 {
        let u = self.bolt_age_s;
        if self.bolt_segments.is_empty() || !(0.0..=0.62).contains(&u) {
            return 0.0;
        }
        let env = if u < 0.05 {
            0.85
        } else if u < 0.10 {
            0.20
        } else if u < 0.18 {
            1.0
        } else {
            (0.65 * (1.0 - (u - 0.18) / 0.44)).max(0.0)
        };
        env * self.flash_strength
    }

    pub fn collect_samples(
        &self,
        report: &EnvironmentReport,
        cols: u16,
        bounds: PlayableBounds,
        out: &mut Vec<SubpixelSample>,
    ) {
        let sw = u32::from(cols.max(1)) * 2;
        let sh = u32::from(bounds.ground_rows()) * 4;
        let y_min = u32::from(bounds.row_start) * 4;
        let flash = self.current_flash();

        for ice in &self.falling_ice {
            push_px(
                out,
                sw,
                sh,
                y_min,
                ice.x as i32,
                ice.y as i32,
                [195, 229, 255],
                245,
            );
        }
        // 1. Raindrops with velocity-aligned streaks.
        for d in &self.drops {
            let x = d.x.round() as i32;
            let y = d.y.round() as i32;
            let rgb = if d.freezing {
                [195, 236, 255]
            } else {
                [122, 184, 248]
            };
            push_px(out, sw, sh, y_min, x, y, rgb, 235);
            let tx = (d.x - d.vx * 0.45).round() as i32;
            let ty = (d.y - d.vy * 0.45).round() as i32;
            push_px(
                out,
                sw,
                sh,
                y_min,
                tx,
                ty,
                [rgb[0].saturating_sub(25), rgb[1].saturating_sub(20), rgb[2]],
                195,
            );
        }

        // 2. Persistent standing water, damp spots (with sun-on-wet-ground glint), and glaze.
        let sun = report.effective_sunlight();
        for (x, &wd) in self.water_depth.iter().enumerate() {
            let x_i = x as i32;
            let h_dots = (wd.ceil() as u32).min(4);
            for k in 0..h_dots {
                let y = sh.saturating_sub(1 + k) as i32;
                let glint = sun > 0.35 && k + 1 == h_dots && (x % 5 == 0);
                let rgb = if glint {
                    [235, 244, 255]
                } else {
                    [78, 162, 238]
                };
                push_px(out, sw, sh, y_min, x_i, y, rgb, 230);
            }
            if h_dots == 0 && self.damp_spots.get(x).copied().unwrap_or(0.0) > 0.15 {
                let rgb = if sun > 0.35 {
                    [188, 218, 246]
                } else {
                    [92, 132, 174]
                };
                push_px(
                    out,
                    sw,
                    sh,
                    y_min,
                    x_i,
                    sh.saturating_sub(1) as i32,
                    rgb,
                    180,
                );
            }
            if self.glaze_ground.get(x).copied().unwrap_or(0.0) > 0.15 {
                push_px(
                    out,
                    sw,
                    sh,
                    y_min,
                    x_i,
                    sh.saturating_sub(1) as i32,
                    [168, 232, 255],
                    235,
                );
            }
        }

        // 3. Lightning bolts & ground sparks.
        if !self.bolt_segments.is_empty() && self.bolt_age_s < 0.85 {
            let lit = flash > 0.15;
            let rgb = if lit {
                [246, 248, 255]
            } else {
                [134, 112, 224]
            };
            for seg in &self.bolt_segments {
                let steps = ((seg.x1 - seg.x0).abs().max((seg.y1 - seg.y0).abs()).ceil() as usize)
                    .clamp(1, 32);
                for s in 0..=steps {
                    let u = (s as f32) / (steps as f32);
                    let px = (seg.x0 + (seg.x1 - seg.x0) * u).round() as i32;
                    let py = (seg.y0 + (seg.y1 - seg.y0) * u).round() as i32;
                    push_px(out, sw, sh, y_min, px, py, rgb, 250);
                }
            }
        }
        for sp in &self.sparks {
            push_px(
                out,
                sw,
                sh,
                y_min,
                sp.x.round() as i32,
                sp.y.round() as i32,
                [255, 165, 68],
                245,
            );
        }
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn push_px(
    out: &mut Vec<SubpixelSample>,
    sw: u32,
    sh: u32,
    y_min: u32,
    x: i32,
    y: i32,
    rgb: [u8; 3],
    alpha: u8,
) {
    if x >= 0 && y >= (y_min as i32) && (x as u32) < sw && (y as u32) < sh {
        out.push(SubpixelSample {
            x_px: x as u32,
            y_px: y as u32,
            rgb,
            alpha,
        });
    }
}
