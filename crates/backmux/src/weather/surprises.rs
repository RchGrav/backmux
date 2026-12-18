//! Weather-reactive water surprises: puddle-leaping frogs that arc off dry
//! ledges into standing water with real wave/bubble splashes, and rare origami
//! paper boats drifting with wind and surface waves across calm post-storm pools.
use super::waterfall::{WFX_BOAT, WFX_FROG};
use super::{Pool, FULL};

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Frog {
    pub active: bool,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub dir: f32,
    pub leaping: bool,
    pub swimming: bool,
    pub timer: u16,
    pub croak_ticks: u8,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PaperBoat {
    pub active: bool,
    pub x: f32,
    pub vx: f32,
    pub stay_ticks: u16,
}

impl Pool {
    /// Locate any liquid surface `(dot_y, col_depth)` at half-column `ix` (`>= min_depth`).
    pub(super) fn puddle_surface(&self, solid: &[u8], ix: usize, min_depth: f32) -> Option<(f32, f32)> {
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
            if col >= min_depth {
                let sy = (y * 4) as f32 + (FULL - amt.min(FULL));
                return Some((sy, col));
            }
            break;
        }
        None
    }

    /// Find a dry bank cell `(bank_x, bank_dot_y, dir_toward_puddle)` adjacent to a puddle.
    fn find_puddle_bank(&mut self, solid: &[u8]) -> Option<(f32, f32, f32)> {
        let (w, h) = (self.w, self.h);
        if w < 24 || h < 5 {
            return None;
        }
        let start = (self.next_rand() as usize) % (w - 16) + 8;
        for step in 0..(w - 16) {
            let bx = 8 + (start - 8 + step) % (w - 16);
            // Locate dry supported floor or text ledge at `bx`.
            let mut bank_y = None;
            for r in 1..h {
                let i = r * w + bx;
                if solid[i / 2] != 0 {
                    if solid[((r - 1) * w + bx) / 2] == 0 && self.depth[(r - 1) * w + bx] < 0.85 {
                        bank_y = Some((r * 4) as f32 - 1.0);
                    }
                    break;
                }
                if r + 1 == h && self.depth[i] < 0.45 {
                    bank_y = Some((h * 4) as f32 - 1.2);
                }
            }
            let Some(by) = bank_y else {
                continue;
            };
            // Check 5..=9 half-columns left or right for a standing puddle near the same elevation!
            for dist in [5_isize, 8_isize] {
                for dir in [1_isize, -1_isize] {
                    let px_i = bx as isize + dir * dist;
                    if px_i < 2 || px_i >= w as isize - 2 {
                        continue;
                    }
                    if let Some((sy, col)) = self.puddle_surface(solid, px_i as usize, 2.5) {
                        if col <= 26.0 && (sy - by).abs() <= 10.0 {
                            return Some((bx as f32 + 0.5, by, dir as f32));
                        }
                    }
                }
            }
        }
        None
    }

    pub(super) fn startle_surprises(&mut self, dot_x: f32, dot_y: f32) {
        if self.frog.active && !self.frog.leaping {
            let dx = self.frog.x - dot_x;
            let dy = self.frog.y - dot_y;
            if dx * dx + dy * dy < 28.0 * 28.0 {
                let away = if dx >= 0. { 1.0 } else { -1.0 };
                self.frog.dir = away;
                self.frog.leaping = true;
                self.frog.swimming = false;
                self.frog.vx = away * 0.78;
                self.frog.vy = -1.18;
            }
        }
        if self.boat.active && (self.boat.x - dot_x).abs() < 18.0 {
            let push = if self.boat.x >= dot_x { 0.18 } else { -0.18 };
            self.boat.vx = (self.boat.vx + push).clamp(-0.32, 0.32);
        }
    }

    pub(super) fn step_surprises(&mut self, solid: &[u8]) {
        if !self.life_enabled || self.ice_cover > 0.08 || matches!(self.air, 6 | 7 | 8 | 10 | 11) {
            self.frog.active = false;
            self.boat.active = false;
            return;
        }
        self.step_frog(solid);
        self.step_paper_boat(solid);
    }

    fn step_frog(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if self.draining || (self.raining && !self.frog.active) || w < 24 || h < 5 {
            if self.draining || w < 24 || h < 5 {
                self.frog.active = false;
            }
            return;
        }
        if !self.frog.active {
            if self.tick < 60 || !self.tick.is_multiple_of(130) || (self.next_rand() & 3) != 0 {
                return;
            }
            if let Some((bx, by, dir)) = self.find_puddle_bank(solid) {
                self.frog = Frog {
                    active: true,
                    x: bx,
                    y: by,
                    dir,
                    timer: 28 + (self.next_rand() & 31) as u16,
                    ..Frog::default()
                };
            }
            return;
        }

        let mut f = self.frog;
        if f.leaping {
            f.x += f.vx;
            f.y += f.vy;
            f.vy = (f.vy + 0.11).min(2.1);
            if f.x < 3.0 || f.x >= w as f32 - 3.0 || f.y >= (h * 4) as f32 + 1.0 {
                self.frog.active = false;
                return;
            }
            let ix = (f.x.round() as usize).min(w - 1);
            if f.vy > 0.0 {
                if let Some((sy, _col)) = self.puddle_surface(solid, ix, 2.2) {
                    if f.y >= sy - 0.3 {
                        // Frog splashed down into the puddle: generate real surface waves & bubbles!
                        f.y = sy - 0.5;
                        f.vx *= 0.25;
                        f.vy = 0.0;
                        f.leaping = false;
                        f.swimming = true;
                        f.timer = 90 + (self.next_rand() & 63) as u16;
                        if ix > 0 {
                            self.add_impulse(ix - 1, -0.58);
                        }
                        if ix + 1 < w {
                            self.add_impulse(ix, 0.58);
                        }
                        let row = ((sy / 4.0) as usize).min(h - 1);
                        self.add_foam(row, ix, 0.42);
                        self.spawn_bubble(f.x, (sy + 1.5).min((h * 4 - 1) as f32));
                    }
                } else {
                    let row = ((f.y / 4.0) as usize).min(h - 1);
                    let hit_ground = f.y >= (h * 4) as f32 - 1.2
                        || (row + 1 < h && solid[((row + 1) * w + ix) / 2] != 0 && f.y >= ((row + 1) * 4) as f32 - 1.0);
                    if hit_ground {
                        f.leaping = false;
                        f.vx = 0.0;
                        f.vy = 0.0;
                        f.timer = 45;
                    }
                }
            }
        } else if f.swimming {
            let ix = (f.x.round() as usize).clamp(1, w - 2);
            let Some((sy, _)) = self.puddle_surface(solid, ix, 1.8) else {
                self.frog.active = false;
                return;
            };
            f.y = sy - 0.4;
            f.x = (f.x + f.dir * 0.06).clamp(3.0, w as f32 - 4.0);
            if (self.tick & 7) == 0 {
                self.add_impulse(ix - 1, -0.06 * f.dir);
            }
            if f.timer > 0 {
                f.timer -= 1;
            } else {
                self.frog.active = false;
                return;
            }
        } else {
            if f.croak_ticks > 0 {
                f.croak_ticks -= 1;
            }
            if f.timer > 0 {
                f.timer -= 1;
            } else if (self.next_rand() & 3) == 0 && f.croak_ticks == 0 {
                f.croak_ticks = 16;
                f.timer = 30;
            } else {
                // Launch parabolic leap toward the puddle!
                f.leaping = true;
                f.vx = f.dir * 0.66;
                f.vy = -1.14;
            }
        }

        let cx = f.x.round() as i32;
        let cy = f.y.round() as i32;
        let d = if f.dir >= 0. { 1 } else { -1 };
        self.plot_wfx(cx, cy, WFX_FROG, 225);
        if f.leaping {
            self.plot_wfx(cx + d, cy - 1, WFX_FROG, 240);
            self.plot_wfx(cx - d, cy + 1, WFX_FROG, 195);
            self.plot_wfx(cx - 2 * d, cy + 2, WFX_FROG, 175);
        } else if f.swimming {
            let kick = if (self.tick & 4) == 0 { 1 } else { 2 };
            self.plot_wfx(cx + d, cy, WFX_FROG, 240);
            self.plot_wfx(cx - kick * d, cy + 1, WFX_FROG, 190);
        } else {
            self.plot_wfx(cx - d, cy, WFX_FROG, 200);
            self.plot_wfx(cx + d, cy - 1, WFX_FROG, 245);
            if f.croak_ticks > 0 && (f.croak_ticks & 2) != 0 {
                self.plot_wfx(cx + 2 * d, cy - 1, WFX_FROG, 255);
            }
        }
        self.frog = f;
    }

    fn step_paper_boat(&mut self, solid: &[u8]) {
        let (w, _h) = (self.w, self.h);
        let calm_post_storm =
            !self.draining && !self.raining && !self.fowl.active && self.wind.abs() < 0.65 && w >= 48;
        if !self.boat.active {
            if !calm_post_storm || self.tick < 220 || !self.tick.is_multiple_of(320) {
                return;
            }
            if (self.next_rand() & 3) != 0 {
                return;
            }
            let probe = (self.next_rand() as usize) % (w - 20) + 10;
            let clear_span = (probe.saturating_sub(8)..=(probe + 8).min(w - 1)).all(|x| {
                self.puddle_surface(solid, x, 7.5)
                    .is_some_and(|(sy, _)| sy >= 8.0 && solid[((((sy / 4.) as usize).saturating_sub(1)) * w + x) / 2] == 0)
            });
            if clear_span {
                let drift = if self.wind.abs() > 0.04 {
                    self.wind.signum() * 0.05
                } else {
                    0.04
                };
                self.boat = PaperBoat {
                    active: true,
                    x: probe as f32,
                    vx: drift,
                    stay_ticks: 640,
                };
            }
            return;
        }

        if self.draining || self.boat.stay_ticks == 0 {
            self.boat.active = false;
            return;
        }
        self.boat.stay_ticks -= 1;

        let ix = (self.boat.x.round() as usize).clamp(3, w - 4);
        let Some((sy, col)) = self.puddle_surface(solid, ix, 5.5) else {
            self.boat.active = false;
            return;
        };
        if sy < 6.0 || col < 5.5 {
            self.boat.active = false;
            return;
        }
        let air_row = ((sy / 4.) as usize).saturating_sub(1);
        if solid[(air_row * w + ix) / 2] != 0 {
            self.boat.vx = -self.boat.vx;
        }

        let wave_flow = self.surface.get(ix).map_or(0.0, |s| s.flow);
        let wind_push = if self.wind.abs() > 0.03 {
            self.wind * 0.09
        } else {
            0.035 * self.boat.vx.signum()
        };
        self.boat.vx = (0.92 * self.boat.vx + 0.08 * (wind_push + 0.30 * wave_flow)).clamp(-0.24, 0.24);
        self.boat.x += self.boat.vx;
        if self.boat.x < 4.5 || self.boat.x > w as f32 - 5.5 {
            self.boat.vx = -self.boat.vx;
            self.boat.x = self.boat.x.clamp(4.5, w as f32 - 5.5);
        }

        if (self.tick & 7) == 0 && self.boat.vx.abs() > 0.03 {
            self.add_impulse(ix - 1, -self.boat.vx * 0.25);
        }

        // Crisp origami paper boat: 3-dot waterline hull + folded triangular center peak sail!
        let cx = self.boat.x.round() as i32;
        let cy = sy.round() as i32 - 1;
        self.plot_wfx(cx - 1, cy, WFX_BOAT, 230);
        self.plot_wfx(cx, cy, WFX_BOAT, 245);
        self.plot_wfx(cx + 1, cy, WFX_BOAT, 230);
        self.plot_wfx(cx, cy - 1, WFX_BOAT, 255);
        if cy >= 2 {
            self.plot_wfx(cx, cy - 2, WFX_BOAT, 240);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frog_leaps_off_bank_into_puddle_with_real_splash_and_boat_drifts() {
        // 1. Build a raised dry shelf on cols 0..12 next to a standing puddle on cols 12..32.
        let (cols, h) = (32, 8);
        let w = cols * 2;
        let mut solid = vec![0_u8; cols * h];
        for c in 0..12 {
            solid[(h - 1) * cols + c] = 2;
        }
        let mut p = Pool::default();
        p.step(w, h, &solid);
        for x in 24..w {
            p.add(h - 1, x, 3.6);
        }
        let mut saw_frog = false;
        let mut saw_swim_splash = false;
        for _ in 0..1000 {
            p.step(w, h, &solid);
            if p.fx_kind.contains(&WFX_FROG) {
                saw_frog = true;
            }
            if p.frog.active && p.frog.swimming {
                saw_swim_splash = true;
                break;
            }
        }
        assert!(saw_frog, "expected frog on puddle bank");
        assert!(saw_swim_splash, "expected frog to leap into puddle and swim");

        // 2. Calm post-storm deep pool spawns drifting origami paper boat riding wind.
        let open = vec![0_u8; 40 * 10];
        let mut calm = Pool {
            wind: 0.35,
            raining: false,
            ..Pool::default()
        };
        calm.step(80, 10, &open);
        for x in 0..80 {
            calm.add(9, x, 10.0);
        }
        let mut boat_start: Option<f32> = None;
        let mut boat_later: Option<f32> = None;
        for _ in 0..1400 {
            // Keep duck inactive so paper boat slot can sail across the calm pool.
            calm.fowl.active = false;
            calm.step(80, 10, &open);
            if calm.boat.active && calm.fx_kind.contains(&WFX_BOAT) {
                if let Some(start) = boat_start {
                    boat_later = Some(calm.boat.x);
                    if (calm.boat.x - start).abs() > 1.5 {
                        break;
                    }
                } else {
                    boat_start = Some(calm.boat.x);
                }
            }
        }
        assert!(boat_start.is_some(), "expected rare paper boat on calm post-storm pool");
        assert!(
            boat_later.unwrap_or(0.0) > boat_start.unwrap() + 1.0,
            "paper boat should drift downwind"
        );
    }
}
