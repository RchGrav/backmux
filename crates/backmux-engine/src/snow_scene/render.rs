//! Retained generation-stamped rasterizer for `SnowSceneEffect`.
//!
//! Writes every frame's final composited color into a reusable scratch buffer
//! and calls `PixelSurface::set` once per touched pixel plus clears only
//! vacated pixels from the previous frame. Stationary snowbank and snowman
//! pixels produce zero false `TileDamage` and zero downstream composition work.
use super::balls::SnowBall;
use super::bank_and_slump::ball_radius_from_mass;
use super::piles::visible_height;
use super::SnowSceneEffect;
use crate::pixel_art::PixelSurface;
use crate::vt::Rgb;
use std::f64::consts::PI;

impl SnowSceneEffect {
    #[inline]
    fn plot_scratch(&mut self, sw: usize, sh: usize, px: isize, py: isize, color: Rgb, gen: u32) {
        if px < 0 || py < 0 {
            return;
        }
        let (x, y) = (px as usize, py as usize);
        if x < sw && y < sh {
            let idx = y * sw + x;
            self.scratch_rgb[idx] = color;
            if self.stamped[idx] != gen {
                self.stamped[idx] = gen;
                self.next_pixels.push((x, y));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_ball_scratch(
        &mut self,
        sw: usize,
        sh: usize,
        b: &SnowBall,
        parent: Option<&SnowBall>,
        gen: u32,
    ) {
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
                let rim = r
                    * (1.0
                        + 0.025 * (3.0 * (ang + b.angle)).sin()
                        + 0.018 * (5.0 * (ang + b.angle) + 1.0).sin());
                if fx.hypot(fy) <= rim {
                    let shade = (0.72
                        + 0.28
                            * (-dx as f64 / r.max(1.0) * 0.4 - dy as f64 / r.max(1.0) * 0.5)
                                .clamp(0.0, 1.0))
                        * (1.0 - 0.08 * settled * (dy as f64 / r.max(1.0)).max(0.0));
                    let v = (242.0 * shade).clamp(155.0, 248.0) as u8;
                    self.plot_scratch(
                        sw,
                        sh,
                        (cx + dx as f64).round() as isize,
                        (cy + dy as f64).round() as isize,
                        Rgb::new(v, v, v.saturating_add(4)),
                        gen,
                    );
                }
            }
        }
        // Snowman face, carrot nose, scarf, and twig arms.
        if b.seconds_as_head > 0.25 {
            let ex_off = (r_ref * 0.32 / 4.0).round() as isize;
            let gx = b.gaze.x.round() as isize;
            let ey = (cy - r_ref * 0.30 / 4.0).round() as isize;
            let eye_c = Rgb::new(50, 52, 56);
            self.plot_scratch(sw, sh, cx.round() as isize - ex_off + gx, ey, eye_c, gen);
            self.plot_scratch(sw, sh, cx.round() as isize + ex_off + gx, ey, eye_c, gen);
            let ny = (cy - r_ref * 0.02 / 4.0).round() as isize;
            let nose_c = Rgb::new(235, 128, 82);
            self.plot_scratch(sw, sh, cx.round() as isize + gx, ny, nose_c, gen);
            self.plot_scratch(
                sw,
                sh,
                cx.round() as isize + gx + if b.gaze.x < 0.0 { -1 } else { 1 },
                ny,
                nose_c,
                gen,
            );
            if b.has_scarf {
                let scarf_y = (cy + r * 0.85).round() as isize;
                let sc_w = (r * 0.95).round() as isize;
                let sc_c = Rgb::new(217, 119, 87);
                for sx in -sc_w..=sc_w {
                    self.plot_scratch(sw, sh, cx.round() as isize + sx, scarf_y, sc_c, gen);
                }
                let tail_x = cx.round() as isize + sc_w.saturating_sub(1);
                self.plot_scratch(sw, sh, tail_x, scarf_y + 1, Rgb::new(198, 97, 70), gen);
                self.plot_scratch(sw, sh, tail_x, scarf_y + 2, Rgb::new(198, 97, 70), gen);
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
                        self.plot_scratch(sw, sh, ax, ay, arm_c, gen);
                    }
                }
            }
        }
    }

    pub(crate) fn rasterize_retained(&mut self, surface: &mut PixelSurface) {
        let sw = surface.width();
        let total_h = surface.height();
        let sh = self.scene_px_h.min(total_h);
        let total = sw * total_h;
        if self.stamped.len() != total {
            self.stamped.clear();
            self.stamped.resize(total, 0);
            self.scratch_rgb.clear();
            self.scratch_rgb.resize(total, Rgb::BLACK);
            self.stamp_gen = 0;
        }
        if self.stamp_gen == u32::MAX {
            self.stamped.fill(0);
            self.stamp_gen = 0;
        }
        self.stamp_gen += 1;
        let gen = self.stamp_gen;
        self.next_pixels.clear();

        let rh = self.ref_h;

        // 1. Falling airborne flakes with depth-cued tone.
        let flakes: Vec<(isize, isize, Rgb)> = self
            .flakes
            .iter()
            .map(|fl| {
                let draw_x = fl.x
                    + (self.sim_time_s * (0.3 + fl.f * 0.04) + fl.f).sin() * (7.0 + fl.u * 12.0);
                let luma = (155.0 + fl.u * 95.0).round() as u8;
                (
                    (draw_x / 4.0).round() as isize,
                    (fl.y / 4.0).round() as isize,
                    Rgb::new(luma, luma.saturating_add(3), 255),
                )
            })
            .collect();
        for (px, py, c) in flakes {
            self.plot_scratch(sw, sh, px, py, c, gen);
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
                        self.plot_scratch(sw, sh, cx + dx, cy + dy, Rgb::new(226, 232, 240), gen);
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
            self.draw_ball_scratch(sw, sh, b, parent, gen);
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
                    self.plot_scratch(sw, sh, x as isize, y as isize, c, gen);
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
            self.plot_scratch(sw, sh, px, py, Rgb::new(235, 240, 248), gen);
        }
        let wisps: Vec<(isize, isize, f64)> = self
            .wisps
            .iter()
            .map(|w| ((w.x / 4.0).round() as isize, ((rh - w.z) / 4.0).round() as isize, w.seed))
            .collect();
        for (px, py, seed) in wisps {
            let v = (206.0 + seed * 32.0).round() as u8;
            self.plot_scratch(sw, sh, px, py, Rgb::new(v, v.saturating_add(6), 244), gen);
        }
        let grains: Vec<(isize, isize)> = self
            .piles
            .grains
            .iter()
            .map(|g| ((g.x / 4.0).round() as isize, (g.y / 4.0).round() as isize))
            .collect();
        for (px, py) in grains {
            self.plot_scratch(sw, sh, px, py, Rgb::new(232, 236, 242), gen);
        }

        // Flush final pixel colors ONCE (unchanged stationary pixels emit zero damage).
        for &(x, y) in &self.next_pixels {
            surface.set(x, y, self.scratch_rgb[y * sw + x], 255);
        }
        // Clear strictly pixels vacated since the previous frame.
        for &(x, y) in &self.prev_pixels {
            if self.stamped[y * sw + x] != gen {
                surface.set(x, y, Rgb::BLACK, 0);
            }
        }
        std::mem::swap(&mut self.prev_pixels, &mut self.next_pixels);
    }
}
