//! Retained generation-stamped rasterizer for `SnowSceneEffect`.
//!
//! Retains the opaque snowbank contour separately from moving sprite stamps,
//! repairs only changed contour columns and vacated pixels, and avoids per-frame
//! temporary `Vec` allocations across flakes, balls, crumbs, wisps, and grains.
use super::balls::SnowBall;
use super::bank_and_slump::ball_radius_from_mass;
use super::piles::visible_height;
use super::SnowSceneEffect;
use crate::pixel_art::PixelSurface;
use crate::vt::Rgb;
use std::f64::consts::PI;

#[inline]
fn bank_color(depth: usize) -> Rgb {
    match depth {
        0 => Rgb::new(244, 248, 255),
        1 | 2 => Rgb::new(210, 222, 238),
        _ => Rgb::new(168, 184, 206),
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn plot_buf(
    scratch_rgb: &mut [Rgb],
    stamped: &mut [u32],
    next_pixels: &mut Vec<(usize, usize)>,
    sw: usize,
    sh: usize,
    px: isize,
    py: isize,
    color: Rgb,
    gen: u32,
) {
    if px < 0 || py < 0 {
        return;
    }
    let (x, y) = (px as usize, py as usize);
    if x < sw && y < sh {
        let idx = y * sw + x;
        scratch_rgb[idx] = color;
        if stamped[idx] != gen {
            stamped[idx] = gen;
            next_pixels.push((x, y));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_ball_buf(
    scratch_rgb: &mut [Rgb],
    stamped: &mut [u32],
    next_pixels: &mut Vec<(usize, usize)>,
    sw: usize,
    sh: usize,
    ref_h: f64,
    b: &SnowBall,
    parent: Option<&SnowBall>,
    gen: u32,
) {
    let r_ref = b.radius();
    let r = r_ref / 4.0;
    let cx = b.x / 4.0;
    let cy = (ref_h - b.z) / 4.0;
    let settled = b.settled;
    let squash_y = 1.0 - 0.1 * b.flatness;
    let stretch_x = 1.0 + 0.14 * b.flatness;
    let ri = r.ceil() as isize + 1;
    let r_in2 = (r * 0.956_999).powi(2);
    let r_out2 = (r * 1.043_001).powi(2);
    let inv_r = 1.0 / r.max(1.0);
    for dy in -ri..=ri {
        let fy = dy as f64 / squash_y;
        let fy2 = fy * fy;
        for dx in -ri..=ri {
            let fx = dx as f64 / stretch_x;
            let d2 = fx * fx + fy2;
            if d2 > r_out2 {
                continue;
            }
            if d2 > r_in2 {
                let ang = fy.atan2(fx);
                let rim = r
                    * (1.0
                        + 0.025 * (3.0 * (ang + b.angle)).sin()
                        + 0.018 * (5.0 * (ang + b.angle) + 1.0).sin());
                if d2 > rim * rim {
                    continue;
                }
            }
            let shade = (0.72
                + 0.28 * (-dx as f64 * inv_r * 0.4 - dy as f64 * inv_r * 0.5).clamp(0.0, 1.0))
                * (1.0 - 0.08 * settled * (dy as f64 * inv_r).max(0.0));
            let v = (242.0 * shade).clamp(155.0, 248.0) as u8;
            plot_buf(
                scratch_rgb,
                stamped,
                next_pixels,
                sw,
                sh,
                (cx + dx as f64).round() as isize,
                (cy + dy as f64).round() as isize,
                Rgb::new(v, v, v.saturating_add(4)),
                gen,
            );
        }
    }
    if b.seconds_as_head > 0.25 {
        let ex_off = (r_ref * 0.32 / 4.0).round() as isize;
        let gx = b.gaze.x.round() as isize;
        let ey = (cy - r_ref * 0.30 / 4.0).round() as isize;
        let eye_c = Rgb::new(50, 52, 56);
        plot_buf(scratch_rgb, stamped, next_pixels, sw, sh, cx.round() as isize - ex_off + gx, ey, eye_c, gen);
        plot_buf(scratch_rgb, stamped, next_pixels, sw, sh, cx.round() as isize + ex_off + gx, ey, eye_c, gen);
        let ny = (cy - r_ref * 0.02 / 4.0).round() as isize;
        let nose_c = Rgb::new(235, 128, 82);
        plot_buf(scratch_rgb, stamped, next_pixels, sw, sh, cx.round() as isize + gx, ny, nose_c, gen);
        plot_buf(
            scratch_rgb,
            stamped,
            next_pixels,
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
                plot_buf(scratch_rgb, stamped, next_pixels, sw, sh, cx.round() as isize + sx, scarf_y, sc_c, gen);
            }
            let tail_x = cx.round() as isize + sc_w.saturating_sub(1);
            plot_buf(scratch_rgb, stamped, next_pixels, sw, sh, tail_x, scarf_y + 1, Rgb::new(198, 97, 70), gen);
            plot_buf(scratch_rgb, stamped, next_pixels, sw, sh, tail_x, scarf_y + 2, Rgb::new(198, 97, 70), gen);
        }
        if let Some(p) = parent {
            let pr = p.radius() / 4.0;
            let pcx = (p.x / 4.0).round() as isize;
            let pcy = ((ref_h - p.z) / 4.0).round() as isize;
            let arm_c = Rgb::new(138, 108, 84);
            let t = b.seconds_as_head - 0.25;
            let wave = ((t / 1.9).min(1.0) * PI).sin() * (0.3 + 0.27 * (t * 15.0).sin());
            for side in [-1.0f64, 1.0] {
                let ang = 0.52 + if side > 0.0 { wave } else { 0.0 };
                for step in 1..=3 {
                    let s = step as f64;
                    let ax = pcx + (side * (pr * 0.9 + s * 1.1 * ang.cos())).round() as isize;
                    let ay = pcy - (s * 1.1 * ang.sin()).round() as isize;
                    plot_buf(scratch_rgb, stamped, next_pixels, sw, sh, ax, ay, arm_c, gen);
                }
            }
        }
    }
}

impl SnowSceneEffect {
    pub(crate) fn rasterize_retained(&mut self, surface: &mut PixelSurface) {
        let sw = surface.width();
        let total_h = surface.height();
        let sh = self.scene_px_h.min(total_h);
        let total = sw * total_h;
        if self.painted != (surface.id(), surface.generation()) {
            if self.painted.0 != surface.id() {
                self.prev_pixels.clear();
            }
            self.bank_top.clear();
            self.bank_top.resize(sw, sh);
        }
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
        let sim_t = self.sim_time_s;
        let scratch = &mut self.scratch_rgb;
        let stamped = &mut self.stamped;
        let next = &mut self.next_pixels;

        // Caps share the same damage history as every other sprite. Erasing
        // an old cap separately would punch a hole through the bank below it.
        self.ledges.caps(|x, y, color| {
            plot_buf(scratch, stamped, next, sw, sh, x as isize, y as isize, color, gen);
        });
        for (x, y) in self.workspace.particles() {
            plot_buf(scratch, stamped, next, sw, sh, (x / 4.) as isize, (y / 4.) as isize, Rgb::new(212,228,252), gen);
        }
        // 1. Falling airborne flakes with depth-cued tone (zero-alloc).
        let size = self.severity.coeffs().2;
        for fl in &self.flakes {
            let draw_x = fl.x + (sim_t * (0.3 + fl.f * 0.04) + fl.f).sin() * (7.0 + fl.u * 12.0);
            let luma = ((155.0 + fl.u * 95.0) * size).round() as u8;
            plot_buf(
                scratch,
                stamped,
                next,
                sw,
                sh,
                (draw_x / 4.0).round() as isize,
                (fl.y / 4.0).round() as isize,
                Rgb::new(luma, luma.saturating_add(3), 255),
                gen,
            );
        }

        // 2. Collapsing snowman slumps.
        for p in &self.hand.balls.plops {
            let scale = 1.0 - 0.35 * p.slumped;
            for b in &p.balls {
                let r = ball_radius_from_mass(b.mass) * scale;
                let cx = (b.x / 4.0).round() as isize;
                let cy = ((rh - b.z) / 4.0).round() as isize;
                let ri = (r / 4.0).ceil() as isize;
                for dy in -ri..=ri {
                    for dx in -ri..=ri {
                        if dx * dx + dy * dy <= ri * ri {
                            plot_buf(scratch, stamped, next, sw, sh, cx + dx, cy + dy, Rgb::new(226, 232, 240), gen);
                        }
                    }
                }
            }
        }

        // 3. Live snowballs sorted by ascending height (stack array — max 12 balls).
        let balls = &self.hand.balls.all;
        let nb = balls.len();
        if nb > 0 {
            let mut order = [0usize; 16];
            for (k, slot) in order.iter_mut().enumerate().take(nb.min(16)) {
                *slot = k;
            }
            let slice = &mut order[..nb.min(16)];
            slice.sort_by(|&a, &b| balls[a].z.total_cmp(&balls[b].z));
            for &idx in slice.iter() {
                let b = &balls[idx];
                let parent = b.on.and_then(|pid| balls.iter().find(|p| p.id == pid));
                draw_ball_buf(scratch, stamped, next, sw, sh, rh, b, parent, gen);
            }
        }

        // 4. Incremental snowbank contour repair (only columns whose top changed).
        let cols = self.drift.width;
        if cols > 0 {
            for x in 0..sw {
                let sc = (x * 4 + 2).min(cols - 1);
                let pile = if self.piles.ground.depth[sc] > self.piles.on_box.depth[sc] {
                    &self.piles.ground
                } else {
                    &self.piles.on_box
                };
                let h = visible_height(&self.drift, &self.hand.bank.depth, pile, sc);
                let top = sh.saturating_sub((h / 4.0).ceil() as usize);
                let old = self.bank_top[x];
                if old == top {
                    continue;
                }
                self.bank_top[x] = top;
                for y in old.min(top)..(old.max(top) + 3).min(sh) {
                    if y < top {
                        surface.set(x, y, Rgb::BLACK, 0);
                    } else {
                        surface.set(x, y, bank_color(y - top), 255);
                    }
                }
            }
            for &(x, y) in next.iter() {
                let top = self.bank_top[x];
                if y >= top {
                    scratch[y * sw + x] = bank_color(y - top);
                }
            }
        }

        // 5. Crumbs, wisps, and excavation grains drawn in front of the snowbank.
        for c in &self.drift.crumbs {
            plot_buf(
                scratch,
                stamped,
                next,
                sw,
                sh,
                (c.x / 4.0).round() as isize,
                ((rh - c.z) / 4.0).round() as isize,
                Rgb::new(235, 240, 248),
                gen,
            );
        }
        for w in &self.wisps {
            let v = (206.0 + w.seed * 32.0).round() as u8;
            plot_buf(
                scratch,
                stamped,
                next,
                sw,
                sh,
                (w.x / 4.0).round() as isize,
                ((rh - w.z) / 4.0).round() as isize,
                Rgb::new(v, v.saturating_add(6), 244),
                gen,
            );
        }
        for g in &self.piles.grains {
            plot_buf(
                scratch,
                stamped,
                next,
                sw,
                sh,
                (g.x / 4.0).round() as isize,
                (g.y / 4.0).round() as isize,
                Rgb::new(232, 236, 242),
                gen,
            );
        }

        // Flush final pixel colors ONCE (unchanged stationary pixels emit zero damage).
        for &(x, y) in next.iter() {
            surface.set(x, y, scratch[y * sw + x], 255);
        }
        // Restore bank color or clear pixels vacated since the previous frame.
        for &(x, y) in &self.prev_pixels {
            if stamped[y * sw + x] != gen {
                let top = self.bank_top[x];
                if y >= top {
                    surface.set(x, y, bank_color(y - top), 255);
                } else {
                    surface.set(x, y, Rgb::BLACK, 0);
                }
            }
        }
        self.painted = (surface.id(), surface.generation());
        std::mem::swap(&mut self.prev_pixels, &mut self.next_pixels);
    }
}
