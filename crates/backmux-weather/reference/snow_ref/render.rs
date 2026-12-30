//! Subpixel projection for `SnowRefEngine` bounded strictly within `PlayableBounds`,
//! using back-to-front painter layering (airborne flakes + ground snowbank FIRST, then
//! two-pass standing snowballs/snowmen ON TOP) with negative-space coal-eye cutouts and
//! vivid chroma-distinct scarf, nose, and twig arms (`BM-123`/`BM-127`).
use super::bank_slump::ball_radius_from_mass;
use super::piles::visible_height;
use super::SnowRefEngine;
use crate::plan_exec::SubpixelSample;
use backmux_weather::SnowSeverity;
use std::f64::consts::PI;

impl SnowRefEngine {
    /// Emit protocol-agnostic `(2*cols) x (4*rows)` subpixel samples bounded strictly
    /// within `self.bounds` (never clipping into protected status bars).
    pub fn collect_samples(&self, out: &mut Vec<SubpixelSample>) {
        let sw = u32::from(self.cols) * 2;
        let sh = self.scene_px_h as u32;
        let y_min = u32::from(self.bounds.row_start) * 4;

        // 1. Ledge caps and airborne snow (flakes, saltation powder, crumbs, wisps, spray).
        self.ledges.collect_samples(sw, sh, out);
        for p in &self.powder {
            push_px(
                out,
                sw,
                sh,
                y_min,
                (p.x / 4.0).round() as i32,
                (p.y / 4.0).round() as i32,
                [212, 228, 252],
                240,
            );
        }
        let size = self.severity.coeffs().2;
        let windy_streaks = matches!(self.severity, SnowSeverity::Heavy | SnowSeverity::Blizzard)
            || self.signed_wind.abs() >= 0.6;
        let wind_dx = if self.signed_wind > 0.2 {
            1
        } else if self.signed_wind < -0.2 {
            -1
        } else {
            0
        };
        for fl in &self.flakes {
            let draw_x =
                fl.x + (self.sim_time_s * (0.3 + fl.f * 0.04) + fl.f).sin() * (7.0 + fl.u * 12.0);
            let fx = (draw_x / 4.0).round() as i32;
            let fy = (fl.y / 4.0).round() as i32;
            let luma = ((165.0 + fl.u * 85.0) * size).clamp(130.0, 252.0) as u8;
            push_px(
                out,
                sw,
                sh,
                y_min,
                fx,
                fy,
                [luma, luma.saturating_add(3), 255],
                245,
            );
            // Foreground flakes in Heavy/Blizzard or high wind render a 2-dot directional streak.
            if windy_streaks && fl.u > 0.58 {
                let tail = luma.saturating_sub(28);
                push_px(
                    out,
                    sw,
                    sh,
                    y_min,
                    fx - wind_dx,
                    fy - 1,
                    [tail, tail.saturating_add(4), 245],
                    215,
                );
            }
        }
        for c in &self.drift.crumbs {
            push_px(
                out,
                sw,
                sh,
                y_min,
                (c.x / 4.0).round() as i32,
                ((self.ref_h - c.z) / 4.0).round() as i32,
                [235, 240, 248],
                255,
            );
        }
        for w in &self.wisps {
            let v = (206.0 + w.seed * 32.0).round() as u8;
            push_px(
                out,
                sw,
                sh,
                y_min,
                (w.x / 4.0).round() as i32,
                ((self.ref_h - w.z) / 4.0).round() as i32,
                [v, v.saturating_add(6), 244],
                235,
            );
        }
        for g in &self.piles.grains {
            push_px(
                out,
                sw,
                sh,
                y_min,
                (g.x / 4.0).round() as i32,
                (g.y / 4.0).round() as i32,
                [232, 236, 242],
                240,
            );
        }

        // 2. Ground snowbank contour (`visible_height`), drawn behind standing snowmen.
        if self.drift.width > 0 {
            for x in 0..(sw as usize) {
                let sc = (x * 4 + 2).min(self.drift.width - 1);
                let pile = if self.piles.ground.depth[sc] > self.piles.on_box.depth[sc] {
                    &self.piles.ground
                } else {
                    &self.piles.on_box
                };
                let h = visible_height(&self.drift, &self.hand.bank.depth, pile, sc);
                let dots = (h / 4.0).ceil() as u32;
                if dots == 0 {
                    continue;
                }
                let top = sh.saturating_sub(dots).max(y_min);
                for y in top..sh {
                    let d = y - top;
                    let rgb = match d {
                        0 => [244, 248, 255],
                        1 | 2 => [210, 222, 238],
                        _ => [168, 184, 206],
                    };
                    out.push(SubpixelSample {
                        x_px: x as u32,
                        y_px: y,
                        rgb,
                        alpha: 255,
                    });
                }
            }
        }

        // 3. Collapsing/slumping snowmen.
        for slump in &self.hand.balls.plops {
            let scale = 1.0 - 0.35 * slump.slumped;
            for b in &slump.balls {
                let r = (ball_radius_from_mass(b.mass) * scale / 4.0).ceil() as i32;
                let cx = (b.x / 4.0).round() as i32;
                let cy = ((self.ref_h - b.z) / 4.0).round() as i32;
                for dy in -r..=r {
                    for dx in -r..=r {
                        if dx * dx + dy * dy <= r * r {
                            push_px(out, sw, sh, y_min, cx + dx, cy + dy, [226, 232, 240], 255);
                        }
                    }
                }
            }
        }

        // 4. Standing snowballs & snowmen in two passes so facial cutouts, scarf, and arms
        // are NEVER overwritten by adjacent white spheres, ground snowbank, or falling flakes.
        let balls = &self.hand.balls.all;
        for b in balls {
            if b.mass <= 0.0 {
                continue;
            }
            let r = b.radius() / 4.0;
            let cx = (b.x / 4.0).round() as i32;
            let cy = ((self.ref_h - b.z) / 4.0).round() as i32;
            let ri = r.ceil() as i32;
            for dy in -ri..=ri {
                for dx in -ri..=ri {
                    if (dx * dx + dy * dy) as f64 <= r * r {
                        let v = (232.0 + (-dx as f64 * 0.3 - dy as f64 * 0.4) * 5.0)
                            .clamp(175.0, 250.0) as u8;
                        push_px(
                            out,
                            sw,
                            sh,
                            y_min,
                            cx + dx,
                            cy + dy,
                            [v, v, v.saturating_add(4)],
                            255,
                        );
                    }
                }
            }
        }
        for b in balls {
            if b.mass <= 0.0
                || !(b.on.is_some() || b.unstacked_head_s > 0.0)
                || b.seconds_as_head <= 0.15
            {
                continue;
            }
            let r = b.radius() / 4.0;
            let cx = (b.x / 4.0).round() as i32;
            let cy = ((self.ref_h - b.z) / 4.0).round() as i32;
            let ri = r.ceil() as i32;
            let parent =
                b.on.and_then(|pid| balls.iter().find(|p| p.id == pid))
                    .or_else(|| {
                        let br = b.radius();
                        balls
                            .iter()
                            .filter(|p| {
                                let sum_r = br + p.radius();
                                p.id != b.id
                                    && p.mass > 0.0
                                    && p.merging_into.is_none()
                                    && b.z > p.z
                                    && (b.x - p.x).abs() <= sum_r * 0.75
                                    && (b.z - p.z) <= sum_r + 6.0
                            })
                            .min_by(|a, c| (b.z - a.z).total_cmp(&(b.z - c.z)))
                    });
            let ex = (r * 0.42).round().max(1.0) as i32;
            let ey = cy - (r * 0.32).round().max(1.0) as i32;
            let gx = if self.wakes.has_anchor() {
                b.gaze.x.round() as i32
            } else {
                0
            };

            // Negative-space coal-eye cutouts (`alpha == 0` carves unlit Braille holes).
            push_px(out, sw, sh, y_min, cx - ex + gx, ey, [0, 0, 0], 0);
            push_px(out, sw, sh, y_min, cx + ex + gx, ey, [0, 0, 0], 0);
            if r >= 2.8 {
                push_px(out, sw, sh, y_min, cx - ex + gx, ey - 1, [0, 0, 0], 0);
                push_px(out, sw, sh, y_min, cx + ex + gx, ey - 1, [0, 0, 0], 0);
            }

            // Cell-aligned 1-row crimson-terracotta neck scarf (`chroma = 180`): strictly inside
            // ONE 4-subpixel terminal row (`dy = 1, 2`) so it never bleeds into the white torso row,
            // plus a hanging side tail outside the torso rim.
            let neck_y = cy + ri.max(2) - 1;
            let scarf_y = neck_y.div_euclid(4) * 4 + 1;
            let scarf_row_top = scarf_y - 1;
            // Protruding vivid orange carrot nose (`chroma = 219`) placed strictly above the neck
            // scarf cell row so nose orange and scarf red never collide in the same 2x4 cell.
            let nose_y = if b.has_scarf {
                cy.min(scarf_row_top - 1)
            } else {
                cy
            };
            let dir = if gx < 0 { -1 } else { 1 };
            let nose_start = (ri - 2).max(1);
            for step in nose_start..=(ri + 1) {
                push_px(
                    out,
                    sw,
                    sh,
                    y_min,
                    cx + gx + dir * step,
                    nose_y,
                    [255, 132, 36],
                    255,
                );
            }

            if b.has_scarf {
                let neck_hw = ri.max(2);
                for sx in -neck_hw..=neck_hw {
                    push_px(out, sw, sh, y_min, cx + sx, scarf_y, [232, 74, 52], 255);
                    push_px(out, sw, sh, y_min, cx + sx, scarf_y + 1, [220, 66, 46], 255);
                }
                let parent_r = parent.map_or(ri, |p| (p.radius() / 4.0).round() as i32);
                let tx = cx + parent_r.max(neck_hw) + 1;
                for dy in 1..=3 {
                    push_px(out, sw, sh, y_min, tx, scarf_y + 1 + dy, [212, 58, 40], 255);
                    push_px(
                        out,
                        sw,
                        sh,
                        y_min,
                        tx + 1,
                        scarf_y + 1 + dy,
                        [198, 52, 36],
                        255,
                    );
                }
            }

            // Warm bark twig arms extending 5 subpixels outside torso on both sides (`chroma = 114`).
            if let Some(p) = parent {
                let pcx = (p.x / 4.0).round() as i32;
                let pcy = ((self.ref_h - p.z) / 4.0).round() as i32;
                let pr = (p.radius() / 4.0).round() as i32;
                let wave = ((b.seconds_as_head / 1.9).min(1.0) * PI).sin();
                let arm_dy = (wave * 2.0).round() as i32;
                let right_start = if b.has_scarf { 2 } else { 1 };
                for s in 1..=5 {
                    push_px(
                        out,
                        sw,
                        sh,
                        y_min,
                        pcx - pr - s,
                        pcy - s / 2,
                        [186, 128, 72],
                        255,
                    );
                    push_px(
                        out,
                        sw,
                        sh,
                        y_min,
                        pcx + pr + right_start + s,
                        pcy - arm_dy - s / 3,
                        [186, 128, 72],
                        255,
                    );
                }
            }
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
