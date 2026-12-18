//! Flocking in Braille dot coordinates. All neighbors are sampled at
//! the start of the step so turns propagate independently of draw order.
use super::Scene;

const MAX: usize = 64;
const SIGHT: f32 = 42.;
const GROUP_RANGE: f32 = 21.;
const CRUISE: f32 = 0.39;

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(super) struct Boid {
    x: f32,
    y: f32,
    // Unit heading and distance per simulation step.
    dx: f32,
    dy: f32,
    speed: f32,
    phase: f32,
    tempo: f32,
}

impl Boid {
    fn steer(mut self, index: usize, flock: &[Self], w: f32, h: f32) -> Self {
        let (mut separate_x, mut separate_y) = (0., 0.);
        let (mut align_x, mut align_y) = (0., 0.);
        let (mut center_x, mut center_y) = (0., 0.);
        let mut weight = 0.;
        let mut closest = SIGHT;
        let clearance = 12. + self.tempo * 10.;
        for (i, b) in flock.iter().enumerate() {
            if i == index {
                continue;
            }
            let (x, y) = (b.x - self.x, b.y - self.y);
            let d2 = x * x + y * y;
            if d2 >= SIGHT * SIGHT {
                continue;
            }
            let d = d2.sqrt();
            // Look ahead along relative velocity. A neighbor flying
            // alongside can stay close, but a crossing path needs room.
            let vx = b.dx * b.speed - self.dx * self.speed;
            let vy = b.dy * b.speed - self.dy * self.speed;
            let ahead = (-(x * vx + y * vy) / (vx * vx + vy * vy).max(0.001)).clamp(0., 7.);
            let rx = x + vx * ahead;
            let ry = y + vy * ahead;
            let near = rx * rx + ry * ry;
            if near < clearance * clearance {
                let gap = near.sqrt();
                let push = (1. - gap / clearance).powi(2) / gap.max(1.);
                separate_x -= rx * push;
                separate_y -= ry * push;
                // On a head-on course the projected gap has no lateral
                // component. Both birds bank right to pass each other.
                if self.dx * b.dx + self.dy * b.dy < -0.85
                    && x * self.dx + y * self.dy > 0.
                    && (self.dx * ry - self.dy * rx).abs() < 0.5
                {
                    separate_x -= self.dy * 0.12;
                    separate_y += self.dx * 0.12;
                }
            }
            // Side and forward neighbors influence heading. Inside the
            // group there is no force pulling every pair to one distance.
            let along = x * self.dx + y * self.dy;
            if along < -0.55 * d {
                continue;
            }
            closest = closest.min(d);
            let influence = (1. - d / SIGHT).powi(2);
            weight += influence;
            align_x += b.dx * influence;
            align_y += b.dy * influence;
            let pull = (d - GROUP_RANGE).max(0.) / d.max(1.) * influence;
            center_x += x * pull;
            center_y += y * pull;
        }
        let norm = 1. / weight.max(0.18);
        let gather = ((closest - GROUP_RANGE) / 14.).clamp(0., 1.);
        let ax = separate_x * 9.5 + norm * (align_x * 0.85 + center_x * 0.052 * gather);
        let ay = separate_y * 9.5 + norm * (align_y * 0.85 + center_y * 0.052 * gather);

        // Vary speed and banking continuously so neighbors can overtake
        // and regroup without jitter from random changes each step.
        let (bank, pulse) = self.phase.sin_cos();
        let cruise = CRUISE * (0.95 + self.tempo * 0.1 + 0.14 * pulse);
        let mut turn = self.dx * ay - self.dy * ax + 0.31 * bank;
        let brake = self.dx * separate_x + self.dy * separate_y;
        let catch_up = (self.dx * center_x + self.dy * center_y) * norm;
        let desired = cruise * (1. + (3.8 * brake + 0.026 * catch_up * gather).clamp(-0.65, 0.35));
        self.speed += 0.19 * (desired - self.speed);

        // Leave enough space to bank before reaching the wall. Combine
        // both wall normals at a corner so the bird takes a single turn.
        let radius = (w.min(h) * 0.125).clamp(1., 6.2);
        let edge = |pos: f32, size: f32| {
            let margin = (5. + radius * 2.2).min(size * 0.48);
            ((margin - pos).max(0.) - (pos + margin - (size - 1.)).max(0.)) / radius
        };
        let ex = edge(self.x, w);
        let ey = edge(self.y, h);
        if ex != 0. || ey != 0. {
            let side = self.dx * ey - self.dy * ex;
            let away = self.dx * ex + self.dy * ey;
            let bank = if side < 0. { -1. } else { 1. };
            turn += 1.6 * side - 1.5 * bank * away.min(0.);
        }
        let angle = turn.clamp(-1., 1.) * cruise / radius;
        let (sin, cos) = angle.sin_cos();
        let dx = self.dx * cos - self.dy * sin;
        let dy = self.dx * sin + self.dy * cos;
        let inv = 1. / (dx * dx + dy * dy).sqrt();
        self.dx = dx * inv;
        self.dy = dy * inv;
        // Keep the four-dot nose inside the pane even after a resize.
        let limit = |pos: f32, size: f32| {
            let pad = 4_f32.min((size - 1.) * 0.25);
            pos.clamp(pad, size - 1. - pad)
        };
        self.x = limit(self.x + self.dx * self.speed, w);
        self.y = limit(self.y + self.dy * self.speed, h);
        self
    }

    fn paint(self, scene: &mut Scene, tone: u8) {
        // Project each dot onto the heading and its perpendicular. The
        // outer edges meet at the nose, the inner edges cut out the tail.
        let (cx, cy) = (self.x.round() as i32, self.y.round() as i32);
        for y in -4..=4 {
            for x in -4..=4 {
                let along = x as f32 * self.dx + y as f32 * self.dy;
                let across = (y as f32 * self.dx - x as f32 * self.dy).abs();
                if (-3.3..=4.35).contains(&along)
                    && across <= (2.07 - 0.5 * along).max(0.50)
                    && across >= -along - 0.55
                {
                    scene.dot(cx + x, cy + y, tone);
                }
            }
        }
    }
}

impl Scene {
    pub(super) fn resize_flock(&mut self, w: usize, h: usize) {
        let count = (w * h / 880).clamp(2, MAX);
        self.birds.truncate(count);
        for b in &mut self.birds {
            b.x *= w as f32 / self.w as f32;
            b.y *= h as f32 / self.h as f32;
        }
        while self.birds.len() < count {
            let mut space = -1.;
            let (mut x, mut y) = (0., 0.);
            // Bound placement work when resizing a crowded pane.
            for _ in 0..5 {
                let mut place = |axis: usize| {
                    let inset = 14.min(axis / 4);
                    (inset + self.random() % (axis - 2 * inset)) as f32
                };
                let (px, py) = (place(w), place(h));
                let nearest = self
                    .birds
                    .iter()
                    .map(|b| (b.x - px).powi(2) + (b.y - py).powi(2))
                    .fold(f32::INFINITY, f32::min);
                if nearest > space {
                    (space, x, y) = (nearest, px, py);
                }
                if space >= 10. * 10. {
                    break;
                }
            }
            let mut unit = || self.random() as f32 / u32::MAX as f32;
            let angle = unit() * std::f32::consts::TAU;
            let phase = unit() * std::f32::consts::TAU;
            let tempo = unit();
            let (dy, dx) = angle.sin_cos();
            self.birds.push(Boid {
                x,
                y,
                dx,
                dy,
                speed: CRUISE,
                tempo,
                phase,
            });
        }
    }

    pub(super) fn fly(&mut self, depth: &[f32], draw: bool) {
        let mut snapshot = [Boid::default(); MAX];
        let n = self.birds.len();
        snapshot[..n].copy_from_slice(&self.birds);
        for i in 0..n {
            let mut b = snapshot[i];
            b.phase += 0.014 + b.tempo * 0.022;
            if b.phase > std::f32::consts::TAU {
                b.phase -= std::f32::consts::TAU;
            }
            let ahead = (b.x + b.dx * 8.) as usize;
            let ceiling = self
                .surface(depth, ahead)
                .min(self.surface(depth, b.x as usize));
            let mut b = b.steer(i, &snapshot[..n], self.w as f32, ceiling.max(1.));
            b.x = (b.x + self.sky.wind * 0.085).clamp(0., (self.w - 1) as f32);
            self.birds[i] = b;
            if draw {
                let tone = 130 + (i * 37 % 120) as u8;
                b.paint(self, tone);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{bm_scene_create, DOT, FLOCK};
    use super::*;

    fn east() -> Boid {
        Boid {
            x: 100.,
            y: 100.,
            dx: 1.,
            dy: 0.,
            speed: 0.32,
            ..Boid::default()
        }
    }

    #[test]
    fn local_separation_alignment_and_cohesion() {
        let b = east();
        let turn = |other| b.steer(0, &[b, other], 200., 200.);
        assert!(turn(Boid { y: 108., ..b }).dy < 0.);
        assert!(turn(Boid { y: 124., ..b }).dy > 0.);
        assert!(
            turn(Boid {
                x: 124.,
                dx: 0.,
                dy: 1.,
                ..b
            })
            .dy > 0.
        );
        assert!(turn(Boid { x: 108., ..b }).speed < b.speed);
        let alone = b.steer(0, &[b], 200., 200.);
        assert_eq!(turn(Boid { y: 160., ..b }), alone);
        assert_eq!((alone.dx, alone.dy), (1., 0.));
        // A pair already moving together can keep different gaps.
        for gap in [13., 16., 19.] {
            assert_eq!(turn(Boid { y: b.y + gap, ..b }), alone);
        }
    }

    #[test]
    fn head_on_birds_bank_in_opposite_directions() {
        let a = east();
        let b = Boid {
            x: 114.,
            dx: -1.,
            ..a
        };
        let pair = [a, b];
        assert!(a.steer(0, &pair, 200., 200.).dy > 0.);
        assert!(b.steer(1, &pair, 200., 200.).dy < 0.);
    }

    #[test]
    fn neighbors_follow_each_other_without_settling_into_rows() {
        let mut s = unsafe { Box::from_raw(bm_scene_create(FLOCK, 42)) };
        s.size(272, 144);
        let mut samples = 0;
        let mut close = 0;
        let mut together = 0;
        let mut spread = 0.;
        for step in 0..1800 {
            s.fly(&[], false);
            if step < 300 || step % 30 != 0 {
                continue;
            }
            let mut sum = 0.;
            let mut squares = 0.;
            for (i, b) in s.birds.iter().enumerate() {
                // Cap distances so isolated birds cannot mask a uniform group.
                let mut gap = 30.;
                let mut heading = 0.;
                for (j, other) in s.birds.iter().enumerate() {
                    let d = (other.x - b.x).hypot(other.y - b.y);
                    if i != j && d < gap {
                        gap = d;
                        heading = other.dx * b.dx + other.dy * b.dy;
                    }
                }
                sum += gap;
                squares += gap * gap;
                close += usize::from(gap < 7.);
                together += usize::from(heading > 0.5);
            }
            let count = s.birds.len() as f32;
            spread += (squares / count - (sum / count).powi(2)).max(0.).sqrt();
            samples += 1;
        }
        assert!(spread / samples as f32 > 2.);
        assert!(close * 20 < samples * s.birds.len());
        assert!(together * 3 > 2 * samples * s.birds.len());
    }

    #[test]
    fn arrows_follow_the_heading_and_keep_an_open_tail() {
        let mut scene = unsafe { Box::from_raw(bm_scene_create(FLOCK, 42)) };
        scene.size(16, 16);
        let up = Boid {
            x: 3.,
            y: 4.,
            dx: 0.,
            dy: -1.,
            ..east()
        };
        up.paint(&mut scene, 255);
        let row = |y: usize| {
            scene.cells[8 * y..8 * y + 4]
                .iter()
                .map(|c| char::from_u32(0x2800 + c.dots as u32).unwrap())
                .collect::<String>()
        };
        assert_eq!(row(0), "⠀⣼⡄⠀");
        assert_eq!(row(1), "⡼⠋⠻⡄");

        for (x, y) in [
            (4, 0),
            (3, 3),
            (0, 4),
            (-3, 3),
            (-4, 0),
            (-3, -3),
            (0, -4),
            (3, -3),
        ] {
            scene.cells.fill(Default::default());
            let length = (x as f32).hypot(y as f32);
            Boid {
                x: 8.,
                y: 8.,
                dx: x as f32 / length,
                dy: y as f32 / length,
                ..east()
            }
            .paint(&mut scene, 255);
            let has_dot = |x: usize, y: usize| {
                scene.cells[y / 4 * 8 + x / 2].dots & DOT[(y % 4) * 2 + x % 2] != 0
            };
            assert!(has_dot((8 + x) as usize, (8 + y) as usize));
            assert!(!has_dot((8 - x) as usize, (8 - y) as usize));
        }
    }

    #[test]
    fn turns_at_a_wall_are_continuous() {
        let mut b = east();
        let mut turned = false;
        for _ in 0..440 {
            let next = b.steer(0, &[b], 200., 200.);
            assert!(next.dx * b.dx + next.dy * b.dy > 0.99);
            assert!(next.x < 196.);
            turned |= next.dx < 0.;
            b = next;
        }
        assert!(turned);
    }
}
