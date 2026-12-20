//! Natural aquatic inhabitants (schooling minnows and calm-water waterfowl)
//! and freezing-weather surface ice crystals.
use super::waterfall::{WFX_FISH, WFX_FOWL, WFX_ICE};
use super::{Pool, FULL};

const MAX_FISH: usize = 5;

#[derive(Clone, Copy, Default)]
pub(super) struct Fish {
    pub x: f32,
    pub y: f32,
    pub dx: f32,
    pub dy: f32,
    pub speed: f32,
    pub phase: f32,
    pub cooldown: u16,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Waterfowl {
    pub active: bool,
    pub x: f32,
    pub dir: f32,
    pub speed: f32,
    pub dip_timer: u16,
    pub stay_ticks: u16,
}

impl Pool {
    pub(super) fn startle_aquatic(&mut self, dot_x: f32, dot_y: f32) {
        for f in &mut self.fish {
            let rx = f.x - dot_x;
            let ry = f.y - dot_y;
            let d2 = rx * rx + ry * ry;
            if d2 < 36. * 36. {
                let d = d2.sqrt().max(0.5);
                f.dx = rx / d;
                f.dy = (ry / d) * 0.45;
                let norm = (f.dx * f.dx + f.dy * f.dy).sqrt().max(0.1);
                f.dx /= norm;
                f.dy /= norm;
                f.speed = 0.92;
                f.cooldown = 28;
            }
        }
        if self.fowl.active && (self.fowl.x - dot_x).abs() < 28. {
            self.fowl.dir = if self.fowl.x >= dot_x { 1. } else { -1. };
            self.fowl.speed = 0.28;
            self.fowl.stay_ticks = self.fowl.stay_ticks.min(35);
        }
    }

    pub(super) fn surface_dot_y(&self, solid: &[u8], ix: usize) -> Option<(f32, f32)> {
        let (w, h) = (self.w, self.h);
        if ix >= w || self.first >= h {
            return None;
        }
        for y in self.first..h {
            let i = y * w + ix;
            if solid[i / 2] != 0 {
                continue;
            }
            let amt = self.depth[i];
            if amt <= 0.1 {
                continue;
            }
            // Measure contiguous liquid depth beneath this surface row.
            let mut col = amt;
            let mut by = y + 1;
            while by < h {
                let bi = by * w + ix;
                if solid[bi / 2] != 0 || self.depth[bi] < FULL - 0.2 {
                    break;
                }
                col += self.depth[bi];
                by += 1;
            }
            if col >= 6.0 {
                let sy = (y * 4) as f32 + (FULL - amt.min(FULL));
                return Some((sy, col));
            }
            // A falling bead or a puddle on text can sit above the pool.
        }
        None
    }

    pub(super) fn advance_aquatic(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if w < 16 || h < 4 || self.first >= h {
            self.fish.clear();
            self.fowl.active = false;
            self.octopus = None;
            return;
        }

        // 1. Freezing weather (`BM_COLD == 6` or `BM_ICE == 8`) forms delicate surface ice rime.
        if matches!(self.air, 6 | 8) {
            for x in 0..w {
                if let Some((sy, col)) = self.surface_dot_y(solid, x) {
                    let flow = self.surface.get(x).map_or(0., |s| s.flow.abs());
                    if col >= 4.0 && flow < 0.09 && ((x as u32 ^ (self.tick / 24)) & 3) != 3 {
                        self.plot_wfx(x as i32, sy.round() as i32, WFX_ICE, 225);
                    }
                }
            }
        }

        self.island(solid);
        if !self.life_enabled || matches!(self.air, 6 | 7 | 8 | 10 | 11) {
            self.fish.clear();
            self.fowl.active = false;
            self.octopus = None;
            return;
        }

        self.step_minnows(solid);
        if self.ocean.is_none() { self.step_waterfowl(solid); }
        self.step_octopus(solid);
    }

    fn step_minnows(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if self.draining || w < 36 || h < 7 {
            // Disperse gracefully when draining or in tiny panes.
            if self.draining && !self.fish.is_empty() && (self.tick & 7) == 0 {
                self.fish.pop();
            } else if w < 36 || h < 7 {
                self.fish.clear();
            }
        } else if self.fish.len() < MAX_FISH && self.tick > 90 && self.tick.is_multiple_of(95) {
            // Look for a deep, unobstructed underwater habitat (`>= 15` dots deep).
            let target_count = (w / 56).clamp(2, MAX_FISH);
            if self.fish.len() < target_count {
                let probe = (self.next_rand() as usize) % (w - 12) + 6;
                if let Some((sy, col)) = self.surface_dot_y(solid, probe) {
                    if col >= 15.0 {
                        let fy = sy + (col * 0.55).clamp(6.0, col - 3.5);
                        let iy = ((fy / 4.) as usize).min(h - 1);
                        if solid[(iy * w + probe) / 2] == 0 {
                            let dir = if (self.next_rand() & 1) == 0 { 1. } else { -1. };
                            let phase = (self.next_rand() & 255) as f32 * 0.025;
                            self.fish.push(Fish {
                                x: probe as f32 + 0.5,
                                y: fy,
                                dx: dir,
                                dy: 0.,
                                speed: 0.22,
                                phase,
                                cooldown: 20,
                            });
                        }
                    }
                }
            }
        }

        if self.fish.is_empty() {
            return;
        }

        let mut snap = [Fish::default(); MAX_FISH];
        let count = self.fish.len();
        snap[..count].copy_from_slice(&self.fish);
        self.fish.clear();
        for (idx, mut f) in snap[..count].iter().copied().enumerate() {
            let ix = (f.x as usize).min(w - 1);
            let iy = ((f.y / 4.) as usize).min(h - 1);
            if solid[(iy * w + ix) / 2] != 0 || self.depth[iy * w + ix] < 2.2 {
                continue;
            }
            let Some((sy, col)) = self.surface_dot_y(solid, ix) else {
                continue;
            };
            if col < 10.0 {
                continue;
            }
            let floor_y = (sy + col - 2.0).min((h * 4) as f32 - 1.5);
            let ceil_y = sy + 4.2;

            // Schooling forces + burst-and-coast tail flicks.
            let (mut ax, mut ay) = (0_f32, 0_f32);
            for (j, other) in snap[..count].iter().enumerate() {
                if j == idx {
                    continue;
                }
                let rx = other.x - f.x;
                let ry = other.y - f.y;
                let d2 = rx * rx + ry * ry;
                if d2 < 26. * 26. && d2 > 0.01 {
                    let d = d2.sqrt();
                    if d < 5.5 {
                        ax -= (rx / d) * 0.14;
                        ay -= (ry / d) * 0.14;
                    } else {
                        ax += other.dx * 0.045 + (rx / d) * 0.018;
                        ay += other.dy * 0.035 + (ry / d) * 0.015;
                    }
                }
            }

            // Follow nearby surface motion once the initial startle has
            // passed. Update only the few fish, never scan the entire pool.
            if !self.draining && f.cooldown < 16 && self.surface.len() == w {
                let mut best = 0.18;
                for (x, &wave) in self
                    .surface
                    .iter()
                    .enumerate()
                    .take((ix + 19).min(w))
                    .skip(ix.saturating_sub(18))
                {
                    let activity = wave.flow.abs() / (1. + 0.07 * ix.abs_diff(x) as f32);
                    if wave.col_depth > 10. && activity > best {
                        best = activity;
                        ax = (x as f32 - f.x) * 0.021;
                        ay += (sy + 5. - f.y).clamp(-4., 4.) * 0.018;
                    }
                }
            }

            if let Some((x, y)) = self.fishing_spot() {
                let (rx, ry) = (x - f.x, y - f.y);
                let d = rx.hypot(ry);
                if d < 44. && d > 0.1 && !self.draining {
                    // Slow on approach. Only a fish facing the bait can
                    // take a nip. Its retreat pulls the line sideways.
                    let facing = f.dx * rx + f.dy * ry > 0.;
                    let side = if rx > 0. { -1. } else { 1. };
                    if facing && d < 2.8 && self.ocean.as_mut().is_some_and(|o| o.bite(side)) {
                        self.spawn_bubble(f.x, f.y - 1.);
                        self.spawn_bubble(f.x + side * 2., f.y);
                        f.dx = side;
                        f.dy = 0.3;
                        f.speed = 0.76;
                        f.cooldown = 32;
                    } else if facing && d < 12. {
                        let approach = (d / 12.).max(0.25);
                        f.speed = f.speed.min(0.28 * approach);
                        f.dx = f.dx * 0.72 + 0.28 * rx / d;
                        f.dy = f.dy * 0.72 + 0.28 * ry / d;
                    } else if d >= 12. {
                        ax += 0.12 * rx / d;
                        ay += 0.12 * ry / d;
                    }
                }
            }
            // Look ahead for solid text obstacles or pane edges.
            let look_x = (f.x + f.dx * 6.0).clamp(1.0, w as f32 - 2.0) as usize;
            let look_y = ((f.y + f.dy * 4.0).clamp(1.0, (h * 4) as f32 - 2.0) / 4.) as usize;
            if f.x < 6.0 {
                ax += 0.22;
            } else if f.x > w as f32 - 6.0 {
                ax -= 0.22;
            }
            if solid[(look_y * w + look_x) / 2] != 0 || self.depth[look_y * w + look_x] < 3.0 {
                ax -= f.dx * 0.32;
                ay -= f.dy * 0.20;
            }
            if f.y < ceil_y {
                ay += 0.16;
            } else if f.y > floor_y {
                ay -= 0.18;
            }

            // Swim away from any active vortex axis!
            if self.vortex.axis() != 0 {
                let vx_dist = f.x - self.vortex.axis() as f32;
                if vx_dist.abs() < 26. {
                    ax += vx_dist.signum() * 0.25;
                }
            }

            f.phase += 0.18 + f.speed * 0.45;
            if f.cooldown > 0 {
                f.cooldown -= 1;
            } else {
                // Burst-and-coast tail flick!
                let rand = self.next_rand();
                f.speed = 0.28 + ((rand & 63) as f32 / 63.) * 0.22;
                f.cooldown = 18 + ((rand >> 8) & 31) as u16;
                ay += (((rand >> 14) & 31) as f32 / 15.5 - 1.0) * 0.06;
                // Rare surface nip in calm deep water!
                if (rand & 511) == 0 && self.parcels.is_empty() && f.y - sy < 9.0 {
                    if ix > 0 {
                        self.add_impulse(ix - 1, -0.18);
                    }
                    if ix + 1 < w {
                        self.add_impulse(ix, 0.18);
                    }
                }
            }

            // Normalizing a small inward push every step can leave the
            // heading permanently outward. Turn before reaching the wall.
            if (f.x < 5. && f.dx < 0.) || (f.x > w as f32 - 5. && f.dx > 0.) {
                f.dx = -f.dx;
                f.dy += if f.y < sy + col * 0.5 { 0.3 } else { -0.3 };
            }
            f.dx += ax;
            f.dy = (f.dy + ay).clamp(-0.42, 0.42);
            if f.dx.abs() < 0.15 {
                f.dx = if f.dx >= 0. { 0.35 } else { -0.35 };
            }
            let norm = (f.dx * f.dx + f.dy * f.dy).sqrt().max(0.01);
            f.dx /= norm;
            f.dy /= norm;
            f.speed = (f.speed * 0.955).max(0.08);

            let nx = (f.x + f.dx * f.speed).clamp(2.0, w as f32 - 3.0);
            let ny = (f.y + f.dy * f.speed).clamp(sy + 3.0, floor_y + 0.5);
            let nix = (nx as usize).min(w - 1);
            let niy = ((ny / 4.) as usize).min(h - 1);
            if solid[(niy * w + nix) / 2] == 0 && self.depth[niy * w + nix] >= 3.2 {
                f.x = nx;
                f.y = ny;
            } else {
                f.dx = -f.dx;
            }

            // Paint sleek 4-dot Braille minnow (nose, body, oscillating tail) in open water.
            let cx = f.x.round() as i32;
            let cy = f.y.round() as i32;
            let dir = if f.dx >= 0. { 1 } else { -1 };
            let tail_wag = if f.phase.sin() > 0.25 {
                1
            } else if f.phase.sin() < -0.25 {
                -1
            } else {
                0
            };
            self.plot_wfx(cx + dir, cy, WFX_FISH, 220);
            self.plot_wfx(cx, cy, WFX_FISH, 200);
            self.plot_wfx(cx - dir, cy + tail_wag, WFX_FISH, 165);
            self.fish.push(f);
        }
    }

    fn step_waterfowl(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        let calm = !self.draining && self.wind.abs() < 0.48 && self.air == 0 && w >= 64 && h >= 10;
        if !self.fowl.active {
            if !calm || self.tick < 180 || !self.tick.is_multiple_of(240) {
                return;
            }
            // Check for a wide clear calm water stretch (>= 32 half-cols, >= 12 dots deep, >= 2 air rows above).
            let from_left = (self.next_rand() & 1) == 0;
            let start_x = if from_left { 8 } else { w - 9 };
            if let Some((sy, col)) = self.surface_dot_y(solid, start_x) {
                if col >= 12.0 && sy >= 10.0 {
                    let air_row = ((sy / 4.) as usize).saturating_sub(1);
                    let clear = (start_x.saturating_sub(6)..=(start_x + 6).min(w - 1))
                        .all(|x| solid[(air_row * w + x) / 2] == 0);
                    if clear {
                        self.fowl = Waterfowl {
                            active: true,
                            x: start_x as f32,
                            dir: if from_left { 1. } else { -1. },
                            speed: 0.085,
                            dip_timer: 0,
                            stay_ticks: 420 + (self.next_rand() % 360) as u16,
                        };
                    }
                }
            }
            return;
        }

        if !calm || self.fowl.stay_ticks == 0 {
            self.fowl.speed = (self.fowl.speed + 0.012).min(0.28);
        } else {
            self.fowl.stay_ticks -= 1;
            self.fowl.speed += 0.04 * (0.085 - self.fowl.speed);
        }

        if self.fowl.dip_timer > 0 {
            self.fowl.dip_timer -= 1;
            self.fowl.x += self.fowl.dir * self.fowl.speed * 0.2;
        } else {
            self.fowl.x += self.fowl.dir * self.fowl.speed;
            if self.fowl.stay_ticks > 40 && (self.next_rand() & 255) == 0 {
                self.fowl.dip_timer = 22;
                let ix = (self.fowl.x as usize).clamp(1, w - 2);
                self.add_impulse(ix - 1, -0.14);
                self.add_impulse(ix, 0.14);
            }
        }

        if self.fowl.x < 4.0 || self.fowl.x > w as f32 - 5.0 {
            if self.fowl.stay_ticks > 60 && calm {
                self.fowl.dir = -self.fowl.dir;
                self.fowl.x = self.fowl.x.clamp(4.5, w as f32 - 5.5);
            } else {
                self.fowl.active = false;
                return;
            }
        }

        let ix = (self.fowl.x.round() as usize).clamp(2, w - 3);
        let Some((sy, col)) = self.surface_dot_y(solid, ix) else {
            self.fowl.active = false;
            return;
        };
        if col < 8.0 || sy < 6.0 {
            self.fowl.active = false;
            return;
        }
        let air_row = ((sy / 4.) as usize).saturating_sub(1);
        if solid[(air_row * w + ix) / 2] != 0 {
            self.fowl.dir = -self.fowl.dir;
            return;
        }

        // Subtle V-wake trailing behind the paddling duck!
        if (self.tick & 3) == 0 {
            let wake_x = if self.fowl.dir > 0. { ix - 1 } else { ix };
            self.add_impulse(wake_x, -self.fowl.dir * 0.055);
        }

        // Draw miniature Braille duck riding the live wave height `sy`!
        let cx = self.fowl.x.round() as i32;
        let cy = sy.round() as i32 - 1;
        let d = if self.fowl.dir >= 0. { 1 } else { -1 };
        let dipping = self.fowl.dip_timer > 6;
        // Body on the waterline:
        self.plot_wfx(cx - d, cy, WFX_FOWL, 230);
        self.plot_wfx(cx, cy, WFX_FOWL, 240);
        self.plot_wfx(cx + d, cy, WFX_FOWL, 235);
        // Tail & head/bill:
        self.plot_wfx(cx - 2 * d, cy - 1, WFX_FOWL, 210);
        if dipping {
            self.plot_wfx(cx + 2 * d, cy, WFX_FOWL, 225);
        } else {
            self.plot_wfx(cx + d, cy - 1, WFX_FOWL, 245);
            self.plot_wfx(cx + d, cy - 2, WFX_FOWL, 245);
            self.plot_wfx(cx + 2 * d, cy - 2, WFX_FOWL, 215);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fish_turn_back_from_both_edges_below_a_perched_drop() {
        let mut p = Pool::default();
        let mask = [0; 48 * 16];
        p.step(96, 16, &mask);
        p.depth[96 * 6..].fill(FULL);
        p.depth[96..192].fill(0.2);
        p.first = 1;
        for (x, dx) in [(2., -1.), (93., 1.)] {
            p.fish.push(Fish { x, dx, y: 45., speed: 0.36, ..Fish::default() });
        }
        for _ in 0..70 {
            p.step_minnows(&mask);
        }
        assert_eq!(p.fish.len(), 2);
        assert!(p.fish[0].x > 12. && p.fish[1].x < 84.);
        assert!(p.fish.iter().all(|f| f.y > 24.));
    }
}
