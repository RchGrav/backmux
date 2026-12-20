//! Ocean's fictional squall and beach game. Poses follow the scene clock.
//! Ball motion follows drop impulses, drag, the local surface and contact.
use super::castaway::{ball, body, head, line, splash};
use super::{Pool, ANGLER, PALM, TRUNK};

const FIRE: u8 = 19;
const SMOKE: u8 = 20;
const RAIN: u32 = 105;
const CLIMB: u32 = 235;
const BUILD: u32 = 406;
const GUST: u32 = 530;
const CLEAR: u32 = 880;
const SCAN: u32 = 971;
const SWIM: u32 = 1160;

#[derive(Default)]
pub(crate) struct Rescue {
    casts: u8,
    tick: u32,
    kick: bool,
    pub(super) visible: bool,
    left: i32,
    x: f32,
    vx: f32,
    wet: f32,
    smoke: Option<u32>,
    afloat: Option<u32>,
    bumps: u16,
    last_touch: u32,
    swimmer: f32,
    turn: bool,
    returning: bool,
    home: u32,
    pub(crate) pursuit: Option<(f32, f32)>,
    pub(crate) startled: bool,
}

impl Rescue {
    pub(super) fn advance(&mut self, reeled: bool, active: bool, left: i32) -> bool {
        if !active {
            *self = Self::default();
            return false;
        }
        self.left = left;
        self.visible = true;
        self.pursuit = None;
        if self.tick == 0 {
            self.casts += u8::from(reeled);
            if self.casts < 3 {
                return false;
            }
            self.x = 4.;
            self.swimmer = 16.;
        }
        self.tick += 1;
        if self.home >= 100 || self.tick > SWIM + 1200 {
            *self = Self {
                kick: !self.kick,
                ..Self::default()
            };
            return false;
        }
        true
    }

    pub(crate) fn rain(&self) -> f32 {
        if !self.visible || self.kick {
            return 0.;
        }
        let t = self.tick;
        match t {
            RAIN..GUST => 0.12 + 0.12 * (t - RAIN) as f32 / (GUST - RAIN) as f32,
            GUST..CLEAR => (0.24 + (t - GUST) as f32 / 150.).min(1.),
            CLEAR..SCAN => (SCAN - t) as f32 / (SCAN - CLEAR) as f32,
            _ => 0.,
        }
    }

    // Raindrops cross the narrow island strip on their way into the sea.
    // Count their momentum only once, at the water solver's impact event.
    pub(crate) fn hit(&mut self, x: usize, impulse: f32) {
        if self.rain() <= 0. {
            return;
        }
        let dx = x as f32 - self.left as f32;
        if (dx - 19.).abs() <= 2. && self.smoke.is_none() {
            self.smoke = Some(self.tick);
        }
        if (dx - self.x).abs() <= 2.5 {
            self.wet += impulse;
            // Static friction falls as the sand gets wet. Weak impacts
            // lodge the ball in the sand until the first strong gust.
            if self.wet > 3. {
                let transfer = if self.afloat.is_some() { 0.01 } else { 0.074 };
                self.vx += impulse * (self.rain() - 0.26).max(0.) * transfer;
            }
        }
    }

    pub(super) fn paint(&mut self, p: &mut Pool, solid: &[u8], top: i32) {
        let y = top + 11;
        let left = self.left;
        let t = self.tick;
        let launch = if self.kick { 255 } else { SWIM };
        if self.kick && t == 87 {
            self.vx = 0.64;
        }
        let last = ((p.w as i32 - left - 6) as f32).min(76.);
        let edge = 22.;
        if self.home == 0 {
            if self.afloat.is_none() {
                self.vx *= if self.kick { 0.98 } else { 0.93 };
                self.x += self.vx;
                if self.x >= edge {
                    self.afloat = Some(t);
                }
            } else {
                let col = (left as f32 + self.x) as usize;
                let current = p.surface.get(col).map_or(0., |s| s.flow.clamp(-1., 1.));
                self.vx += 0.003 * current + 0.002 * p.wind.clamp(-1., 1.);
                self.vx *= 0.957;
                self.x += self.vx;
                if self.x > last {
                    self.x = last;
                    self.vx *= -0.25;
                }
                if self.x < edge {
                    self.x = edge;
                    self.vx *= -0.15;
                }
            }
        }

        let ix = left + self.x.round() as i32;
        let mut by = y - 3;
        if let Some(landed) = self.afloat {
            if let Some((surface, _)) = p.surface_dot_y(solid, ix as usize) {
                let age = t - landed;
                let water = surface.round() as i32 - 3;
                by = water.min(by + (age * age.min(10) / 14) as i32);
                if age == 9 {
                    splash(p, ix as usize, surface, 0.85);
                }
            }
        } else if self.kick && t >= 87 {
            let a = ((t - 87) as f32 / 43.).min(1.);
            by -= (31. * a * (1. - a)).round() as i32;
        }
        if self.home == 0 && t >= launch && self.afloat.is_some() {
            self.swim(p, solid, y, t - launch, last);
        } else if self.home > 0 {
            self.home += 1;
            let a = (self.home as f32 / 90.).min(1.);
            self.x = 22. - 18. * a;
            self.afloat = None;
            let at = left + 18 - (11. * a).round() as i32;
            let hand = body(p, (at, y), -1, 2);
            line(p, hand, (at - 3, y - 3), ANGLER);
            by = y - 4;
        } else if self.kick {
            let x = left + 15 - ((t.min(74) as f32 / 74.) * 14.).round() as i32
                + ((t.saturating_sub(105).min(126) as f32 / 126.) * 14.).round() as i32;
            let hand = body(p, (x, y), -1, 1);
            line(p, hand, (x - 3, y - 3), ANGLER);
            if (82..102).contains(&t) {
                line(p, (x, y - 2), (x + 4, y - 3), ANGLER);
            }
        } else {
            self.shelter(p, y);
            if t > launch + 48 {
                self.home = 100;
            }
        }
        ball(p, ix - 2, by);
    }

    fn shelter(&self, p: &mut Pool, y: i32) {
        let t = self.tick;
        let x = self.left + 14;
        if t < CLEAR {
            let pit = x + 5;
            line(p, (pit - 1, y), (pit + 1, y), TRUNK);
            if let Some(out) = self.smoke {
                let age = t - out;
                for i in 0..5 {
                    if !(21 * i..21 * i + 96).contains(&age) {
                        continue;
                    }
                    let a = (age - 21 * i) as f32 / 96.;
                    let dx = (a * 8. + (a * 12.).sin() * 1.8) as i32;
                    let dy = (a * 14.) as i32;
                    p.plot_wfx(pit + dx, y - 1 - dy, SMOKE, ((1. - a) * 204.) as u8);
                }
            } else {
                for i in -1_i32..=1 {
                    let height = 1 + ((t / 6 + (i + 1) as u32) % 3) as i32 + i32::from(i == 0);
                    line(p, (pit + i, y - 1), (pit + i, y - height), FIRE);
                }
            }
        }

        if t < CLIMB {
            let hand = body(p, (x, y), if t > 180 { -1 } else { 0 }, 2);
            let end = if t < RAIN {
                (x + 3, y - 2)
            } else if t < 180 {
                (x + 5, y - 5)
            } else {
                (x - 4, y - 8)
            };
            line(p, hand, end, ANGLER);
            return;
        }
        if t < BUILD {
            let a = (t - CLIMB) as f32;
            let climb = ((a - 28.) / 53.)
                .clamp(0., 1.)
                .min(((149. - a) / 50.).clamp(0., 1.));
            let walk = (a / 28.).min(1.).min(((171. - a) / 22.).min(1.));
            let at = (
                x - (walk * 5. + climb * 2.).round() as i32,
                y - (climb * 7.).round() as i32,
            );
            let hand = body(p, at, 0, 1 + ((t / 8) % 2) as i32);
            line(p, hand, (at.0 - 2, at.1 - 5 - (t / 10 % 2) as i32), ANGLER);
            if a >= 88. {
                let tip = (hand.0 + 9, hand.1 - 4);
                line(p, hand, tip, PALM);
                for k in 1..5 {
                    line(
                        p,
                        (tip.0 - 2 * k, tip.1 + k),
                        (tip.0 - 2 * k + 1, tip.1 + k + 2),
                        PALM,
                    );
                }
            }
            return;
        }
        if t < SCAN {
            let f = ((t - BUILD) as f32 / 52.)
                .min(1.)
                .min((SCAN - t) as f32 / 72.);
            let roof = (x - 4, y - (10. * f) as i32);
            let end = (x + 6, y - (5. * f) as i32);
            line(p, (x - 4, y), roof, TRUNK);
            line(p, roof, end, PALM);
            for k in 0..5 {
                let at = (roof.0 + k * 2, roof.1 + (k as f32 * f).round() as i32);
                line(p, at, (at.0 + 1, at.1 + 1 + (t / 13 % 2) as i32), PALM);
            }
            head(p, (x, y - 5));
            line(p, (x, y - 3), (x, y), ANGLER);
            line(p, (x, y), (x + 3, y), ANGLER);
            line(
                p,
                (x, y - 3),
                if f < 1. { end } else { (x + 2, y - 2) },
                ANGLER,
            );
            return;
        }
        let dir = if t < SCAN + 75 { -1 } else { 1 };
        let hand = body(p, (x, y), dir, 2);
        let elbow = (x + dir * 4, y - 5);
        if t < SWIM - 45 {
            line(p, hand, elbow, ANGLER);
            line(p, elbow, (x + dir, y - 7), ANGLER);
            line(p, (x + dir, y - 7), (x + dir * 4, y - 7), ANGLER);
        } else {
            line(p, hand, (x + 7, y - 4), ANGLER);
        }
    }

    fn swim(&mut self, p: &mut Pool, solid: &[u8], y: i32, age: u32, last: f32) {
        let launch = (self.x - 7.).clamp(20., 29.);
        let dir = if self.returning { -1 } else { 1 };
        if age < 44 {
            self.swimmer = 15. + (launch - 15.) * age as f32 / 44.;
        } else {
            let speed = if self.startled { 0.37 } else { 0.185 };
            self.swimmer += dir as f32 * speed;
        }
        let ix = self.left + self.swimmer.round() as i32;
        let Some((sy, _)) = p.surface_dot_y(solid, ix as usize) else {
            return;
        };
        let water = sy.round() as i32;
        if age == 44 {
            splash(p, ix as usize, sy, 1.6);
        }
        if age >= 44 {
            self.pursuit = Some((ix as f32, sy));
            if age > self.last_touch + 14
                && !self.turn
                && (self.swimmer + dir as f32 * 4. - self.x).abs() < 1.3
            {
                self.bumps += 1;
                self.last_touch = age;
                self.vx = dir as f32 * if self.startled { 0.65 } else { 0.43 };
                splash(p, ix as usize, sy, 0.45);
                if !self.returning && (self.bumps >= 3 || self.x >= last - 6.) {
                    self.turn = true;
                }
            }
            if self.swimmer >= last + 3. || self.turn && self.swimmer > self.x + 4. {
                self.turn = false;
                self.returning = true;
            }
            if self.returning && self.swimmer <= 26. && self.x <= 24. {
                self.home = 1;
                self.pursuit = None;
            }
            if age.is_multiple_of(18) {
                p.spawn_bubble(ix as f32, sy + 3.);
            }
        }
        let a = (age as f32 / 44.).min(1.);
        let py = if age < 44 {
            (y as f32 - 3. + (sy - y as f32) * a - 32. * a * (1. - a)).round() as i32
        } else {
            water - 1 + i32::from(self.turn)
        };
        head(p, (ix, py - 2));
        line(p, (ix, py), (ix - 4 * dir, py + 1), ANGLER);
        let swing = age as f32 * if self.startled { 0.42 } else { 0.22 };
        line(
            p,
            (ix - dir, py),
            (
                ix + dir * (3. * swing.cos()).round() as i32,
                py - (3. * swing.sin()).round() as i32,
            ),
            ANGLER,
        );
        line(
            p,
            (ix - 4 * dir, py + 1),
            (ix - 6 * dir, py + 1 + (swing.sin() * 1.6) as i32),
            ANGLER,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gust_requires_local_impacts_and_fire_requires_a_hit() {
        let mut r = Rescue {
            visible: true,
            left: 10,
            x: 4.,
            tick: RAIN + 50,
            ..Default::default()
        };
        for _ in 0..30 {
            r.hit(14, 2.);
        }
        assert_eq!(r.vx, 0.);
        r.tick = CLEAR - 30;
        r.hit(50, 2.);
        assert_eq!(r.vx, 0.);
        assert!(r.smoke.is_none());
        r.hit(14, 2.);
        assert!(r.vx > 0.);
        r.hit(29, 2.);
        assert_eq!(r.smoke, Some(r.tick));
    }

    #[test]
    fn squall_and_kick_return_the_ball_without_flooding_the_island() {
        for kick in [false, true] {
            let mut p = Pool::default();
            super::super::bm_pool_ocean(&mut p);
            let solid = [0; 48 * 20];
            p.step(96, 20, &solid);
            let base = p.volume();
            let island = p.ocean.as_mut().unwrap();
            island.rescue.casts = 2;
            island.rescue.kick = kick;
            island.cast = 379;
            let mut smoke = false;
            let mut sea = false;
            let mut startled = false;
            let mut home = false;
            let mut bumps = 0;
            let mut seed = 42u32;
            let mut drops = 0.;
            for _ in 0..2450 {
                let rate = super::super::bm_pool_squall(&p);
                drops += rate * 2.1;
                while drops >= 1. {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let x = (seed >> 12) as usize % 96;
                    if let Some((sy, _)) = p.surface_dot_y(&solid, x) {
                        p.rain_impact((sy / 4.) as usize, x, 1., 1.8);
                    }
                    drops -= 1.;
                }
                p.step(96, 20, &solid);
                let r = &p.ocean.as_ref().unwrap().rescue;
                smoke |= r.smoke.is_some();
                sea |= r.afloat.is_some();
                bumps = bumps.max(r.bumps);
                startled |= r.startled;
                home |= r.home > 0 && r.bumps > 0;
                assert!((base - p.volume()).abs() < 0.01);
                if home && p.fishing_spot().is_some() {
                    break;
                }
            }
            assert!(
                sea && home
                    && startled
                    && bumps >= 2
                    && smoke != kick
                    && p.fishing_spot().is_some(),
                "kick={kick} sea={sea} home={home} startled={startled} bumps={bumps} smoke={smoke}"
            );
        }
    }
}
