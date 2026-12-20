//! Gestures and trajectories in Braille dot coordinates. One tick is a
//! simulation step, so pausing or changing speed keeps props in sync.
use super::{Pool, ANGLER, ROD, SAND};

const GLASS: u8 = 17;
const BALL: u8 = 18;
const PACE: u32 = 42;
const SCAN: u32 = PACE + 170;
const THROW: u32 = SCAN + 164;
const DIG: u32 = THROW + 152;
const DIVE: u32 = DIG + 192;
const SIT: u32 = DIVE + 285;
const NAP: u32 = SIT + 133;
const RISE: u32 = NAP + 190;
const PICKUP: u32 = RISE + 58;

#[derive(Default)]
pub(super) struct Routine {
    casts: u8,
    time: u32,
    bottle: Option<f32>,
    aim: (f32, f32),
    struck: bool,
}
type Point = (i32, i32);

pub(super) fn line(p: &mut Pool, a: Point, b: Point, kind: u8) {
    p.plot_wfx_line(a.0 as f32, a.1 as f32, b.0 as f32, b.1 as f32, kind, 231);
}
pub(super) fn head(p: &mut Pool, (x, y): Point) {
    for i in 0..2 {
        for j in 0..2 {
            p.plot_wfx(x + i, y + j, ANGLER, 250);
        }
    }
}

pub(super) fn body(p: &mut Pool, (x, y): Point, lean: i32, stride: i32) -> Point {
    let shoulder = (x + lean, y - 4);
    head(p, (x + lean, y - 7));
    line(p, (x, y - 2), (x + lean, y - 5), ANGLER);
    for d in [-1, 1] {
        line(p, (x, y - 2), (x + d * stride, y), ANGLER);
    }
    shoulder
}

// Displace existing water. Each ejected bead returns its own volume on landing.
pub(super) fn splash(p: &mut Pool, x: usize, y: f32, strength: f32) {
    let row = ((y / 4.) as usize).min(p.h - 1);
    p.disturb(row, x / 2, strength, strength > 1.);
    for dir in [-1., 1.] {
        let i = row * p.w + x;
        let share = p.depth[i].min(0.11);
        if p.spawn_parcel(x as f32, y - 0.6, dir * 0.48, -0.7 - 0.55 * strength, share) {
            p.depth[i] -= share;
        }
    }
}

// Keep both cells clear of the palm and the resting rod.
pub(super) fn ball(p: &mut Pool, x: i32, y: i32) {
    for (i, cell) in "⢾⡷".chars().enumerate() {
        for (bit, mask) in super::super::scene::DOT.iter().enumerate() {
            if cell as u8 & mask != 0 {
                p.plot_wfx(
                    x + (2 * i + bit % 2) as i32,
                    y + (bit / 2) as i32,
                    BALL,
                    255,
                );
            }
        }
    }
}

pub(super) fn volleyball(p: &mut Pool, x: i32, y: i32) {
    ball(p, x, y);
    // Raise the sloping edge of the beach to meet the ball.
    for dx in 1..=4 {
        p.plot_wfx(x + dx, y + 4, SAND, 235);
        p.plot_wfx(x + dx, y + 5, SAND, 220);
    }
}

impl Routine {
    pub(super) fn advance(&mut self, reeled: bool, active: bool) -> bool {
        if !active {
            *self = Self::default();
            return false;
        }
        if self.time > 0 {
            self.time += 1;
            if self.time >= PICKUP {
                *self = Self::default();
            }
        } else if reeled {
            self.casts += 1;
            if self.casts == 2 {
                self.time = 1;
            }
        }
        self.time > 0
    }

    pub(super) fn hole(&self, dx: i32, dy: i32) -> bool {
        if self.time < DIG + 30 {
            return false;
        }
        let scoops = (1 + (self.time - DIG - 30) / 64).min(3);
        let refill = self.time.saturating_sub(SIT) / 40;
        let size = scoops.saturating_sub(refill) as i32;
        size > 0 && (dx - 19).abs() < size && dy < 13 + size
    }

    pub(super) fn beach(&mut self, p: &mut Pool, solid: &[u8], left: i32, top: i32) {
        let t = self.time;
        let x = left + 15;
        let y = top + 11;
        let foot = (x, y);
        // Tilt the rod onto the sand, then lift it again for the next cast.
        let f = (t.min(PICKUP - t) as f32 / 40.).min(1.);
        let angle = 1.46 * (1. - f);
        let grip = (x - 1, y - (5. * (1. - f)) as i32);
        line(
            p,
            grip,
            (
                grip.0 - (8. * angle.cos()) as i32,
                grip.1 - (8. * angle.sin()) as i32,
            ),
            ROD,
        );

        if t >= THROW {
            self.float_bottle(p, solid);
        }
        match t {
            0..PACE | RISE.. => {
                let hand = body(p, foot, -1, 2);
                line(p, hand, grip, ANGLER);
                line(p, hand, (x + 2, y - 2), ANGLER);
            }
            PACE..SCAN => {
                let wave = (t - PACE) as f32 * std::f32::consts::TAU / 85.;
                let at = x + (3. * (wave.cos() - 1.)).round() as i32;
                let step = (wave * 4.).sin();
                let hand = body(p, (at, y), 0, if step.abs() < 0.4 { 0 } else { 2 });
                line(p, hand, (at + (step * 2.).round() as i32, y - 2), ANGLER);
            }
            SCAN..THROW => {
                let dir = if (t - SCAN) % 122 < 82 { 1 } else { -1 };
                let hand = body(p, foot, dir, 2);
                let elbow = (x + dir * 4, y - 5);
                line(p, hand, elbow, ANGLER);
                line(p, elbow, (x + dir, y - 7), ANGLER);
                line(p, (x + dir, y - 7), (x + dir * 4, y - 7), ANGLER);
                line(p, hand, (x - dir * 2, y - 2), ANGLER);
            }
            THROW..DIG => self.throw(p, solid, foot, t - THROW),
            DIG..DIVE => {
                let phase = (t - DIG) % 64;
                let bend = if phase < 24 { 2 } else { 0 };
                let hand = body(p, foot, bend, 2);
                let scoop = (
                    x + 4,
                    y + 2 + ((t - DIG) / 64) as i32 - (phase.saturating_sub(18).min(14) / 2) as i32,
                );
                line(p, hand, scoop, ROD);
                line(p, scoop, (scoop.0 + 1, scoop.1), SAND);
                if phase >= 32 {
                    for grain in 0..4 {
                        let u = (phase - 32) as f32 / 30.;
                        let dx = x + 4 + (u * (13. + grain as f32 * 2.)) as i32;
                        let dy = y - 4
                            + (u * 13. - (19. + grain as f32 * 2.) * u * (1. - u)).round() as i32;
                        if let Some((sy, _)) = p.surface_dot_y(solid, dx as usize) {
                            if dy < sy as i32 {
                                p.plot_wfx(dx, dy, SAND, 225);
                            } else if phase == 61 && grain == 0 {
                                splash(p, dx as usize, sy, 0.25);
                            }
                        }
                    }
                }
            }
            DIVE..SIT => self.dive(p, solid, foot, t - DIVE),
            SIT..NAP => {
                head(p, (x, y - 5));
                line(p, (x, y - 3), (x, y), ANGLER);
                line(p, (x, y), (x + 4, y), ANGLER);
                line(p, (x, y - 2), (x + 2, y - 1), ANGLER);
                p.plot_wfx(x + 5, y + i32::from(t % 28 < 14), ANGLER, 244);
            }
            NAP..RISE => {
                let breath = i32::from((t - NAP) % 66 < 28);
                head(p, (x - 4, y - 1));
                line(p, (x - 2, y), (x, y - breath), ANGLER);
                line(p, (x, y - breath), (x + 2, y - 2), ANGLER);
                line(p, (x + 2, y - 2), (x + 4, y), ANGLER);
                let z = ((t - NAP) % 84 / 10) as i32;
                for (dx, dy) in [(0, 0), (1, 0), (2, 0), (1, 1), (0, 2), (1, 2), (2, 2)] {
                    p.plot_wfx(x - 4 + dx + z / 3, y - 5 + dy - z, ANGLER, 170);
                }
            }
        }
    }

    fn throw(&mut self, p: &mut Pool, solid: &[u8], (x, y): Point, t: u32) {
        let hand = body(p, (x, y), if t < 19 { -1 } else { 1 }, 2);
        let reach = ((t as f32 - 10.) / 11.).clamp(0., 1.);
        let palm = (
            x - 3 + (7. * reach) as i32,
            y - 6 + (t.saturating_sub(30).min(16) / 4) as i32,
        );
        line(p, hand, palm, ANGLER);
        if self.bottle.is_some() || t > 90 {
            return;
        }
        let f = t.saturating_sub(21) as f32;
        let bx = palm.0 + (f * 0.56) as i32;
        let by = y - 6 + (-0.91 * f + 0.020 * f * f).round() as i32;
        let Some((surface, _)) = p.surface_dot_y(solid, bx as usize) else {
            return;
        };
        if by as f32 >= surface {
            self.bottle = Some(bx as f32);
            splash(p, bx as usize, surface, 1.25);
        } else {
            let dir = if t < 21 || t % 14 < 7 { 1 } else { -1 };
            line(p, (bx, by), (bx + dir, by - 2), GLASS);
            p.plot_wfx(bx + dir, by, GLASS, 255);
        }
    }

    fn float_bottle(&mut self, p: &mut Pool, solid: &[u8]) {
        let Some(bx) = self.bottle.as_mut() else {
            return;
        };
        *bx += (0.15 + p.wind * 0.1).max(0.06);
        let ix = *bx as usize;
        if let Some((sy, _)) = p.surface_dot_y(solid, ix) {
            let y = sy.round() as i32 - 2;
            line(p, (ix as i32, y), (ix as i32 + 2, y - 1), GLASS);
            p.plot_wfx(ix as i32, y - 1, GLASS, 222);
            p.plot_wfx(ix as i32 + 3, y - 2, ROD, 224);
        }
    }

    fn dive(&mut self, p: &mut Pool, solid: &[u8], (x, y): Point, t: u32) {
        let from = (x as f32, y as f32 - 3.);
        let target_x = (x + 24).min(p.w as i32 - 6) as usize;
        let Some((surface, depth)) = p.surface_dot_y(solid, target_x) else {
            return;
        };
        if t == 0 {
            self.struck = false;
            self.aim = (target_x as f32, surface + (depth * 0.55).min(17.));
        }
        if (62..146).contains(&t) {
            if let Some(fish) = p
                .fish
                .iter()
                .filter(|f| f.x > from.0 + 8. && f.x < from.0 + 52.)
                .min_by(|a, b| {
                    (a.x - self.aim.0)
                        .abs()
                        .total_cmp(&(b.x - self.aim.0).abs())
                })
            {
                self.aim.0 += (fish.x - self.aim.0).clamp(-0.31, 0.31);
                self.aim.1 += (fish.y - self.aim.1).clamp(-0.21, 0.21);
            }
        }
        let u = ((t as f32 - 62.) / 84.).clamp(0., 1.);
        let landing = target_x as f32;
        let (sx, sy) = if t < 62 {
            let a = t as f32 / 62.;
            (
                from.0 + (landing - from.0) * a,
                from.1 + (surface - from.1) * a - 36. * a * (1. - a),
            )
        } else if t < 170 {
            (
                landing + (self.aim.0 - landing - 7.) * u,
                surface + (self.aim.1 - surface) * u,
            )
        } else {
            let a = (t - 170) as f32 / 114.;
            (
                self.aim.0 - 7. + (from.0 - self.aim.0 + 7.) * a,
                self.aim.1 + (from.1 - self.aim.1) * a,
            )
        };
        if t == 62 {
            splash(p, target_x, surface, 1.8);
        }
        if (80..220).contains(&t) && t.is_multiple_of(39) {
            p.spawn_bubble(sx, sy);
        }
        let dir = if t < 170 { 1 } else { -1 };
        let at = (sx.round() as i32, sy.round() as i32);
        head(p, (at.0 + dir, at.1 - 1));
        line(p, at, (at.0 - 3 * dir, at.1), ANGLER);
        for sign in [-1, 1] {
            line(
                p,
                (at.0 - 3 * dir, at.1),
                (at.0 - 5 * dir, at.1 + sign * (1 + (t / 8 % 2) as i32)),
                ANGLER,
            );
        }
        let tip = (
            at.0 + dir * if (142..166).contains(&t) { 7 } else { 5 },
            at.1 + 1,
        );
        line(p, (at.0, at.1 + 1), tip, ROD);
        if !self.struck && (142..166).contains(&t) {
            if let Some(i) = p
                .fish
                .iter()
                .position(|f| (f.x - tip.0 as f32).hypot(f.y - tip.1 as f32) < 2.)
            {
                p.fish.remove(i);
                self.struck = true;
            }
        }
        if self.struck {
            line(p, (tip.0, tip.1 - 1), (tip.0, tip.1 + 1), GLASS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather::aquatic::Fish;

    #[test]
    fn volleyball_keeps_its_round_silhouette() {
        let mut p = Pool::default();
        super::super::bm_pool_ocean(&mut p);
        let solid = [0; 36 * 18];
        for _ in 0..1900 {
            p.step(72, 18, &solid);
            let start = p.fx_kind.iter().position(|v| *v == BALL).unwrap();
            assert_eq!(&p.fx_kind[start..start + 2], &[BALL, BALL]);
            assert_eq!(&p.fx_dots[start..start + 2], &[('⢾' as u32) as u8, ('⡷' as u32) as u8]);
            assert_ne!(p.fx_kind[start - 1], BALL);
            assert_ne!(p.fx_kind[start + 2], BALL);
        }
    }

    #[test]
    fn beach_break_returns_to_fishing_and_conserves_splash_water() {
        let mut p = Pool::default();
        super::super::bm_pool_ocean(&mut p);
        let solid = [0; 36 * 18];
        p.step(72, 18, &solid);
        let start = p.volume();
        let mut bottle = false;
        let mut hole = false;
        let mut diver = false;
        let mut break_over = false;
        for _ in 0..2300 {
            p.step(72, 18, &solid);
            let routine = &p.ocean.as_ref().unwrap().routine;
            bottle |= routine.bottle.is_some() && !p.parcels.is_empty();
            hole |= routine.hole(19, 14);
            diver |= routine.time == DIVE + 62 && !p.bubbles.is_empty();
            assert!((start - p.volume()).abs() < 0.001);
            if diver && p.fishing_spot().is_some() {
                break_over = true;
                break;
            }
        }
        assert!(bottle && hole && diver && break_over);
    }

    #[test]
    fn spear_needs_contact_and_cannot_take_two_fish() {
        let mut p = Pool::default();
        super::super::bm_pool_ocean(&mut p);
        let solid = [0; 50 * 25];
        p.step(100, 25, &solid);
        let mut r = Routine {
            aim: (50., 56.),
            ..Default::default()
        };
        p.fish.push(Fish {
            x: 76.,
            y: 57.,
            ..Default::default()
        });
        r.dive(&mut p, &solid, (20, 35), 150);
        assert!(!r.struck);
        assert_eq!(p.fish.len(), 1);
        for _ in 0..2 {
            p.fish.push(Fish {
                x: 50.,
                y: 57.,
                ..Default::default()
            });
        }
        r.dive(&mut p, &solid, (20, 35), 151);
        r.dive(&mut p, &solid, (20, 35), 152);
        assert!(r.struck);
        assert_eq!(p.fish.len(), 2);
    }
}
