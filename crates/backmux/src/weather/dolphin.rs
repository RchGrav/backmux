//! A dolphin in deep storm water. Its tail drives it, it needs air, and it
//! grows restless. It leaves the water only when it swims fast enough, and
//! above the surface nothing but gravity acts on it.
mod body;
use super::Pool;
use std::f32::consts::{PI, TAU};

const WFX_DOLPHIN: u8 = 9;
const GRAVITY: f32 = 0.034;
/// A dot is on or off. Light it when the body covers this much of it.
const COVERED: u8 = 112;
const ARRIVAL_DEPTH: f32 = 30.;
const LEAP_DEPTH: f32 = 26.;
const LEAST_DEPTH: f32 = 15.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Wish {
    #[default]
    Cruise,
    Dive,
    Rush,
    Leave,
}

#[derive(Default)]
pub(super) struct Dolphin {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    heading: f32,
    turn: f32,
    spin: f32,
    daze: f32,
    phase: f32,
    mirrored: bool,
    roll: u8,
    wish: Wish,
    age: u32,
    side: f32,
    level: f32,
    angle: f32,
    breath: f32,
    zest: f32,
    stay: u32,
    wet: bool,
    rng: u32,
}

fn wrap(a: f32) -> f32 {
    (a + PI).rem_euclid(TAU) - PI
}

impl Pool {
    /// The top of the open water around a column, in dots. Text does not
    /// interrupt it: the dolphin swims behind the letters. Air caught under
    /// a line hides the surface in its own columns, so ask the neighbors.
    fn waterline(&self, solid: &[u8], x: f32) -> f32 {
        let mut top = self.h * 4;
        let mut line = top as f32;
        for near in [0., -9., 9., -4., 4.] {
            let ix = (x + near).clamp(0., self.w as f32 - 1.) as usize;
            for y in (0..self.h).rev() {
                let i = y * self.w + ix;
                if solid[i / 2] != 0 {
                    continue;
                }
                let d = self.depth[i];
                if d > 0.05 && y * 4 < top {
                    top = y * 4;
                    line = line.min((y * 4) as f32 + 4. - d.min(4.));
                }
                if d < 3.8 {
                    break;
                }
            }
        }
        line
    }

    /// It swims in from beyond the edge of the window. The scene clock
    /// decides when, so a pool without a dolphin draws the same rain.
    fn arrival(&self, solid: &[u8]) -> Option<Dolphin> {
        if self.draining || self.hostile() || self.w < 90 || self.h < 10 || !self.tick.is_multiple_of(240) {
            return None;
        }
        let mut d = Dolphin {
            rng: (self.tick ^ 0x5bd1_e995).wrapping_mul(0x9e37_79b9) | 1,
            breath: 1.,
            zest: 0.55,
            wet: true,
            ..Dolphin::default()
        };
        if d.chance() < 0.5 {
            return None;
        }
        d.side = if d.chance() < 0.5 { 1. } else { -1. };
        let edge = if d.side > 0. { 0. } else { self.w as f32 - 1. };
        let floor = (self.h * 4) as f32;
        for x in [edge, edge + 40. * d.side] {
            if floor - self.waterline(solid, x) < ARRIVAL_DEPTH {
                return None;
            }
        }
        let line = self.waterline(solid, edge);
        d.x = edge - 10. * d.side;
        d.y = line + 0.5 * (floor - line);
        d.vx = 0.6 * d.side;
        d.mirrored = d.side < 0.;
        d.heading = if d.mirrored { PI } else { 0. };
        d.level = 0.4;
        d.stay = 9_000 + (d.chance() * 9_000.) as u32;
        Some(d)
    }

    fn hostile(&self) -> bool {
        matches!(self.air, 6 | 7 | 8 | 10 | 11)
    }

    pub(super) fn step_dolphin(&mut self, solid: &[u8]) {
        if !self.life_enabled || self.w < 40 || self.h < 6 {
            self.dolphin = None;
            return;
        }
        let Some(mut d) = self.dolphin.take().or_else(|| self.arrival(solid)) else {
            return;
        };
        if d.step(self, solid) {
            d.draw(self);
            self.dolphin = Some(d);
        }
    }

    /// Throw surface water into the air and push waves outward. Every drop
    /// comes out of the pool and falls back into it.
    fn splash(&mut self, solid: &[u8], x: f32, line: f32, vx: f32, power: f32, d: &mut Dolphin) {
        let center = x.round() as i32;
        for k in -6_i32..=6 {
            let col = center + k;
            if col < 0 || col >= self.w as i32 {
                continue;
            }
            let row = (line / 4.) as usize;
            let Some(i) = (row.saturating_sub(1)..(row + 3).min(self.h))
                .map(|y| y * self.w + col as usize)
                .find(|&i| solid[i / 2] == 0 && self.depth[i] > 0.4)
            else {
                continue;
            };
            let near = 1. - k.abs() as f32 / 8.;
            let take = (self.depth[i] * 0.5).min(0.9 * power * near);
            let up = -(0.7 + 1.25 * power) * near * (0.55 + 0.45 * d.chance());
            if take > 0.08
                && self.spawn_parcel(col as f32 + 0.5, line - 1., 0.13 * k as f32 * power + 0.3 * vx, up, take)
            {
                self.depth[i] -= take;
            }
            self.add_foam(i / self.w, col as usize, 0.5 * power * near);
        }
        for (k, push) in [(-5, -1.5), (-2, -0.8), (2, 0.8), (5, 1.5)] {
            if center + k >= 0 {
                self.add_impulse((center + k) as usize, push * power);
            }
        }
    }
}

impl Dolphin {
    /// Its own dice. The rain keeps the pool's.
    fn chance(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1_u32 << 24) as f32
    }

    /// Keep its distance from the floor and its place across the window.
    pub(super) fn resized(mut self, w: usize, h: usize, new_w: usize, new_h: usize) -> Self {
        if w > 0 && new_w > 0 {
            self.x *= new_w as f32 / w as f32;
        }
        self.y += 4. * (new_h as f32 - h as f32);
        self
    }

    fn want(&mut self, wish: Wish) {
        if self.wish != wish {
            self.wish = wish;
            self.age = 0;
        }
    }

    /// One step of its life. False once it has swum out of the window.
    fn step(&mut self, p: &mut Pool, solid: &[u8]) -> bool {
        let (wide, floor) = (p.w as f32, (p.h * 4) as f32);
        let line = p.waterline(solid, self.x);
        self.age += 1;
        self.stay = self.stay.saturating_sub(1);
        let wet = self.y > line - 1. && line < floor;
        if wet != self.wet {
            self.wet = wet;
            let power = (self.vy.abs() * if wet { 1. } else { 0.55 }).min(1.6);
            if power > 0.2 {
                p.splash(solid, self.x, line, self.vx, power, self);
            }
            if wet && self.wish == Wish::Rush {
                for back in [3., 6., 9.] {
                    p.spawn_bubble(self.x - back * self.heading.cos(), line + back);
                }
                // One leap in three leads straight into another.
                self.zest = if self.chance() < 0.33 { 1. } else { 0.4 * self.chance() };
                self.want(Wish::Cruise);
            }
        }
        self.daze *= 0.987;
        self.spin *= if wet { 0.965 } else { 0.99 };
        if wet {
            self.swim(p, line, wide, floor);
        } else {
            self.fall(p, wide, floor);
        }
        self.heading = wrap(self.heading + self.spin);
        self.x += self.vx;
        self.y += self.vy;
        if self.y > floor - 4. {
            self.y = floor - 4.;
            self.vy = self.vy.min(0.);
        }
        if self.age.is_multiple_of(16) && wet {
            p.startle_aquatic(self.x, self.y);
        }
        self.wish != Wish::Leave || (-11. ..wide + 11.).contains(&self.x)
    }

    fn swim(&mut self, p: &mut Pool, line: f32, wide: f32, floor: f32) {
        let deep = floor - line;
        let axis = p.vortex.axis();
        self.breath -= 1. / 1_500.;
        self.zest = (self.zest + (1. + p.ground.rain) / 900.).min(1.);
        if self.y < line + 5. {
            if self.breath < 0.5 {
                p.add_foam((line / 4.) as usize, self.x.max(0.) as usize, 0.7);
            }
            self.breath = 1.;
        }

        let current = p.current(self.x, self.y);
        let caught = current.grip;
        if caught > 0.05 || (p.draining && deep < LEAP_DEPTH) || p.hostile() || deep < LEAST_DEPTH || self.stay == 0 {
            if self.wish != Wish::Leave {
                // Try to swim away from the throat. The current may overpower that stroke.
                let from = if axis != 0 { axis as f32 } else { wide / 2. };
                self.side = if self.x < from { -1. } else { 1. };
            }
            self.want(Wish::Leave);
        } else if self.wish == Wish::Leave {
            self.want(Wish::Cruise);
        }
        let (dx, dy, effort) = match self.wish {
            Wish::Cruise => {
                if self.x < 36. {
                    self.side = 1.;
                } else if self.x > wide - 36. {
                    self.side = -1.;
                }
                if self.age.is_multiple_of(170) {
                    self.level = 0.15 + 0.6 * self.chance();
                    if self.chance() < 0.2 {
                        self.side = -self.side;
                    }
                }
                if self.zest >= 1. && deep >= LEAP_DEPTH && self.breath > 0.2 {
                    self.side = if self.x < wide / 2. { 1. } else { -1. };
                    self.want(Wish::Dive);
                }
                let level = if self.breath < 0.25 { line + 3. } else { line + 5. + self.level * (deep - 11.) };
                (24. * self.side, level - self.y, 0.36)
            }
            Wish::Dive => {
                if floor - self.y < 9. || self.age > 240 {
                    // A leap covers ground. With little room ahead, go steeply.
                    let room = if self.side > 0. { wide - self.x } else { self.x };
                    let steep = if room < 190. { 0.38 } else { 0. };
                    self.angle = 0.85 + steep + (0.38 - 0.7 * steep) * self.chance();
                    self.want(Wish::Rush);
                }
                (16. * self.side, floor - 5. - self.y, 0.72)
            }
            Wish::Rush => {
                if self.age > 200 {
                    self.zest = 0.3;
                    self.want(Wish::Cruise);
                }
                (self.angle.cos() * self.side, -self.angle.sin(), 1.)
            }
            Wish::Leave => (24. * self.side, line + 0.55 * deep - self.y, 0.85),
        };

        // It can only turn as sharply as the water moving past it allows.
        let speed = self.vx.hypot(self.vy);
        // The body retains angular momentum. Once clear of the throat,
        // balance and steering recover more slowly than rotation decays.
        self.spin += 0.13 * caught * (0.32 - self.spin);
        self.daze = (self.daze + 0.045 * caught * self.spin.abs() / 0.24).min(1.);
        let control = 1. - 0.82 * self.daze;
        let limit = (0.014 + 0.05 * speed) * control;
        let bearing = wrap(dy.atan2(dx) - self.heading);
        self.turn += 0.2 * ((0.09 * bearing).clamp(-limit, limit) - self.turn);
        self.heading = wrap(self.heading + self.turn);
        self.phase += 0.008 + 0.034 * effort;
        let (sin, cos) = self.heading.sin_cos();
        let mut along = self.vx * cos + self.vy * sin;
        let slip = 0.86 * (self.vy * cos - self.vx * sin);
        along += 0.055 * control * effort * effort - 0.0244 * along * along.abs();
        self.vx = along * cos - slip * sin;
        self.vy = along * sin + slip * cos;
        self.vx += 0.23 * (current.vx - caught * self.vx);
        self.vy += 0.23 * (current.vy - caught * self.vy);
        if self.daze > 0.12 && self.age.is_multiple_of(10) {
            p.spawn_bubble(self.x + 4. * cos, self.y + 4. * sin);
        }
        // A back near the surface lifts it ahead and lowers it behind.
        let shallow = (1. - (self.y - line) / 9.).clamp(0., 1.);
        let ahead = self.x + 6. * cos;
        if shallow > 0. && ahead >= 0. {
            p.add_impulse(ahead as usize, 0.16 * shallow * self.vx);
        }

        // Swimming the other way, it rolls until its back is up again.
        let over = cos < 0.;
        self.roll = if over != self.mirrored && cos.abs() > 0.55 { self.roll.saturating_add(1) } else { 0 };
        if self.roll > 9 && self.spin < 0.05 {
            self.mirrored = over;
        }
    }

    fn fall(&mut self, p: &Pool, wide: f32, floor: f32) {
        self.vy += GRAVITY;
        let grounded = self.y >= floor - 4.1;
        if grounded {
            // Left without water, it works its way to the edge in hops.
            self.want(Wish::Leave);
            self.side = if self.x < wide / 2. { -1. } else { 1. };
            self.vx *= 0.8;
            if (self.age + p.tick).is_multiple_of(44) {
                self.vx = 0.5 * self.side;
                self.vy = -0.8;
            }
        }
        let facing = if grounded {
            if self.mirrored { PI } else { 0. }
        } else {
            self.vy.atan2(self.vx)
        };
        self.turn += 0.3 * ((0.11 * wrap(facing - self.heading)).clamp(-0.08, 0.08) - self.turn);
        self.heading = wrap(self.heading + self.turn);
        self.phase += if grounded { 0.03 } else { 0.006 };
    }

    /// Place the body on whole dots and hold each drawn pose. Between two
    /// dots or two poses its outline would swell by a dot and shrink back.
    fn draw(&self, p: &mut Pool) {
        let speed = self.vx.hypot(self.vy).max(0.4);
        let step = |v: f32, size: f32| (v / size).round() * size;
        body::Dolphin {
            x: self.x.round(),
            y: self.y.round(),
            heading: step(self.heading, TAU / 64.),
            phase: (self.phase * 8.).floor() / 8.,
            bend: step((7. * self.turn / speed).clamp(-0.9, 0.9), 0.15),
            mirrored: self.mirrored,
        }
        .paint(|x, y, coverage| {
            if coverage >= COVERED {
                p.plot_wfx(x, y, WFX_DOLPHIN, 225);
            }
        });
    }
}

#[cfg(test)]
mod tests;
