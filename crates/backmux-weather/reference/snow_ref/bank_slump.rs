//! Transient plow bank ridge (§8.2–8.3), collapsing snowman slump (§10),
//! and base tug constraint (§10).
use super::math::{approach, edge, mix, round_js, sat, smooth, RefVec2, SnowRng};
use super::piles::StagedPile;
use super::terrain::LooseDrift;

#[inline]
pub fn ball_radius_from_mass(mass: f64) -> f64 {
    (mass.max(0.0) / 1.6 / std::f64::consts::PI).sqrt()
}

/// Transient snow ridge pushed in front of the hand (§8.2–8.3).
#[derive(Clone, Debug)]
pub struct PlowBank {
    pub mass: f64,
    pub way: f64,
    pub back: f64,
    pub half_width: f64,
    pub height: f64,
    pub depth_ahead: f64,
    pub lump_shift: f64,
    pub strain: f64,
    pub jolt: f64,
    pub squash: f64,
    pub depth: Vec<f64>,
}

impl PlowBank {
    pub fn new(width: usize) -> Self {
        Self {
            mass: 0.0,
            way: 1.0,
            back: 0.0,
            half_width: 0.0,
            height: 0.0,
            depth_ahead: 0.0,
            lump_shift: 0.0,
            strain: 0.0,
            jolt: 0.0,
            squash: 0.0,
            depth: vec![0.0; width],
        }
    }

    pub fn clear(&mut self) {
        self.depth.fill(0.0);
        self.mass = 0.0;
        self.height = 0.0;
        self.half_width = 0.0;
    }

    pub fn let_go(&mut self, drift: &mut LooseDrift) {
        if self.mass == 0.0 {
            return;
        }
        for (i, &bd) in self.depth.iter().enumerate() {
            if i < drift.width {
                let extra = (bd - drift.depth[i]).max(0.0);
                drift.add(i, extra, 1.2);
            }
        }
        self.clear();
    }

    pub fn touch(
        &mut self,
        drift: &mut LooseDrift,
        pos: RefVec2,
        delta: RefVec2,
        speed: f64,
        rng: &mut dyn SnowRng,
    ) {
        let heavy = self.mass > 40.0;
        let z_min = if heavy { -20.0 } else { -9.0 };
        if pos.z < z_min || pos.z > 38.0 {
            self.let_go(drift);
            return;
        }
        if !heavy && -delta.z > delta.x.abs() * 1.5 {
            self.dent(drift, pos, rng);
            return;
        }
        if (pos.x - self.back) * self.way < -5.0 {
            self.let_go(drift);
        }
        if self.mass == 0.0 {
            self.way = if delta.x < 0.0 { -1.0 } else { 1.0 };
            self.back = pos.x - delta.x;
            self.depth_ahead = drift.depth_at(pos.x + self.way * 8.0).min(8.0);
        }
        let travel = (pos.x - self.back) * self.way;
        if travel > 0.0 {
            self.plow(drift, pos, travel, speed.min(1100.0), rng);
        }
    }

    fn dent(&mut self, drift: &mut LooseDrift, pos: RefVec2, rng: &mut dyn SnowRng) {
        let mut strain_add = 0.0;
        drift.around(pos.x, 11.0, |d, i| {
            let u = (i as f64 - pos.x) / 5.6;
            let u2 = u * u;
            strain_add += 2.5 * d.pack(i, pos.z + u2 * u2 - d.floor[i]);
        });
        self.strain += strain_add;
        if self.strain > 80.0 {
            self.strain = 0.0;
            drift.spray(7.0, pos.x, pos.z + 7.0, 0.0, 70.0, 6.0, 40.0, rng);
        }
    }

    fn plow(
        &mut self,
        drift: &mut LooseDrift,
        pos: RefVec2,
        travel: f64,
        speed: f64,
        rng: &mut dyn SnowRng,
    ) {
        let cut_base = (pos.z - 7.0).min(30.0 - self.mass * 0.4).max(0.0);
        let mut removed = 0.0;
        drift.around(pos.x, 12.0, |d, i| {
            let dx = i as f64 - pos.x;
            let h = (cut_base - d.floor[i]).max(0.9) + dx * dx * 0.22;
            removed += d.cut(i, h, 0.0);
        });
        self.back = pos.x;
        self.lump_shift += travel * 0.16;
        self.mass += removed * (1.0 - self.mass / 1100.0).max(0.0);
        if self.mass == 0.0 {
            return;
        }
        let front = pos.x + self.way * self.half_width * 1.8;
        let target_ahead = drift.depth_at(front + self.way * 4.0).min(8.0);
        self.depth_ahead += (target_ahead - self.depth_ahead) * travel * 0.03;

        let t = sat((speed - 450.0) / 650.0);
        let shed = self.mass * travel * 0.035 * t * t;
        self.mass -= shed;
        drift.spray(
            shed,
            pos.x + self.way * self.half_width,
            self.height,
            self.way * speed * 0.6,
            70.0 + speed * 0.2,
            4.0,
            40.0,
            rng,
        );

        let w = drift.width as f64;
        if if self.way > 0.0 {
            front > w
        } else {
            front < 0.0
        } {
            let edge_x = if self.way > 0.0 { w } else { 0.0 };
            let dist = ((edge_x - pos.x) * self.way).max(8.0);
            let spill = self.mass.min(travel * (3.0 + self.mass / dist));
            self.mass -= spill;
            drift.spray(
                spill,
                edge_x + self.way * 10.0,
                self.height * 0.35,
                self.way * (30.0 + speed * 0.5).min(150.0),
                0.0,
                6.0,
                14.0,
                rng,
            );
        }

        self.strain += removed + travel * self.mass / 250.0;
        if self.strain > 80.0 {
            let n = 0.3 + (self.mass / 900.0).min(0.7);
            self.strain = rng.next_f64() * 45.0;
            self.jolt = 1.0;
            drift.spray(
                5.0 + n * 12.0,
                pos.x + self.way * self.half_width * 1.4,
                self.height * 0.9 + 1.0,
                self.way * (speed * 1.15 + 30.0),
                75.0,
                3.0,
                25.0,
                rng,
            );
        }
        if self.mass < 0.01 {
            self.clear();
        }
    }

    pub fn shape(&mut self, drift: &LooseDrift, dt: f64) -> bool {
        self.jolt *= (-14.0 * dt).exp();
        self.squash += (self.jolt - self.squash) * approach(dt, 1.0 / 30.0);
        if self.mass == 0.0 || drift.width == 0 {
            return false;
        }
        let e = (self.mass / 30.0).min(1.0);
        let r = (self.mass * 0.2).sqrt();
        self.height = (self.depth_ahead * 0.75 * e + r) * (1.0 - 0.1 * self.squash);
        self.half_width = (4.0 * e + r * 1.25) * (1.0 + 0.08 * self.squash);
        let center = self.back + self.way * (2.0 + self.half_width);
        self.depth.fill(0.0);
        let w = drift.width;
        let hi = (w as f64).min(center + self.half_width);
        let mut i = (center - self.half_width).ceil().max(0.0) as isize;
        while (i as f64) < hi {
            let idx = i as usize;
            let a = (1.0 - ((i as f64 - center) / self.half_width).abs().powf(2.3))
                .max(0.0)
                .powf(0.6);
            let o = (i as f64 - center) * self.way - self.lump_shift;
            let s1 = (o / 3.7 + (o / 7.3).sin()).sin().abs();
            let s2 = (o / 1.45 + 1.7 * (o / 4.1).sin()).sin().abs();
            let tex = (1.9 * s1 + 0.8 * s2 - 1.5) * (r / 7.0).min(1.0);
            let d = idx.min(w - 1 - idx) as f64;
            if let Some(slot) = self.depth.get_mut(idx) {
                *slot = (self.height * a + tex * a.sqrt()) * edge(d, 12.0);
            }
            i += 1;
        }
        self.squash > 0.01
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SlumpBall {
    pub x: f64,
    pub z: f64,
    pub vx: f64,
    pub mass: f64,
    pub seconds_as_head: f64,
    pub has_scarf: bool,
    pub gaze: RefVec2,
}

/// Timed snowman collapse transferring bodies into pile + loose snow (§10).
#[derive(Clone, Debug)]
pub struct SnowmanSlump {
    pub balls: Vec<SlumpBall>,
    pub middle: f64,
    pub radius: f64,
    pub reach: f64,
    pub ground: f64,
    pub slumped: f64,
    pub seconds_landed: f64,
    pub fall_speed: f64,
}

impl SnowmanSlump {
    pub fn new(balls: Vec<SlumpBall>, drift: &LooseDrift, pile: &StagedPile) -> Self {
        let first_x = balls.first().map_or(0.0, |b| b.x);
        let last_x = balls.last().map_or(first_x, |b| b.x);
        let first_vx = balls.first().map_or(0.0, |b| b.vx);
        let span = last_x - first_x;
        let drift_v = first_vx.clamp(-300.0, 300.0) / 9.0;
        let max_mid = (drift.width as f64 - 44.0).max(44.0);
        let middle = (first_x + span + drift_v).clamp(44.0, max_mid);
        let radius = balls
            .iter()
            .map(|b| ball_radius_from_mass(b.mass))
            .fold(0.0f64, f64::max);
        let reach = radius * 3.2;
        let ground = top_at(drift, pile, middle);
        Self {
            balls,
            middle,
            radius,
            reach,
            ground,
            slumped: 0.0,
            seconds_landed: 0.0,
            fall_speed: 0.0,
        }
    }

    pub fn step(
        &mut self,
        dt: f64,
        drift: &mut LooseDrift,
        pile: &mut StagedPile,
        rng: &mut dyn SnowRng,
    ) -> bool {
        if self.balls.is_empty() {
            return false;
        }
        if self.seconds_landed == 0.0 {
            let r0 = ball_radius_from_mass(self.balls[0].mass);
            if self.balls[0].z - r0 > top_at(drift, pile, self.balls[0].x) + 2.0 {
                self.fall_speed += 1100.0 * dt;
                for b in &mut self.balls {
                    b.z -= self.fall_speed * dt;
                }
                return true;
            }
            let g = top_at(drift, pile, self.middle);
            for side in [-1.0f64, 1.0] {
                drift.spray(
                    self.radius * 26.0,
                    self.middle + side * self.radius * 1.3,
                    g + self.radius * 0.8,
                    side * 520.0,
                    560.0,
                    8.0,
                    170.0,
                    rng,
                );
            }
        }
        self.seconds_landed += dt;
        let e = self.seconds_landed;
        let frac = 1.0 - (1.0 + 7.8 * e) * (-9.0 * e).exp();
        let sum_r: f64 = self
            .balls
            .iter()
            .enumerate()
            .map(|(j, b)| ball_radius_from_mass(b.mass) * 0.85f64.powi(j as i32))
            .sum();
        let inc = sum_r * (frac - self.slumped);
        let mid = self.middle;
        let reach = self.reach;
        let w = drift.width;
        drift.around(mid, reach, |d, i| {
            let u = (i as f64 - mid) / reach.max(1e-6);
            let k = 1.0 - u * u;
            let ed = i.min(w - 1 - i) as f64;
            let s = inc * k * k * edge(ed, 40.0);
            let p_depth = pile.depth.get(i).copied().unwrap_or(0.0);
            let c = s * smooth(8.0, 22.0, p_depth);
            let l = 1.0 - smooth(38.0, 60.0, d.depth[i]);
            pile.add(i, c);
            d.add(i, (s - c) * l, 0.6);
        });
        self.slumped = frac;
        e < 1.0
    }
}

pub fn top_at(drift: &LooseDrift, pile: &StagedPile, x: f64) -> f64 {
    let idx = round_js(x) as isize;
    let p = if idx >= 0 && (idx as usize) < pile.depth.len() {
        pile.depth[idx as usize]
    } else {
        0.0
    };
    p + mix(drift.depth_at(x), 7.0, sat(p / 30.0))
}

/// Base tug constraint when grabbing below a snowman head (§10, 0.06 s collapse).
#[derive(Clone, Debug)]
pub struct BaseTug {
    pub stack_ids: Vec<u64>,
    pub from: RefVec2,
    pub pointer_from: Option<RefVec2>,
    pub give_x: f64,
    pub seconds: f64,
    pub lean: f64,
    pub at_end: bool,
}

impl BaseTug {
    pub fn new(stack_ids: Vec<u64>, pos: RefVec2, mass: f64) -> Self {
        Self {
            stack_ids,
            from: pos,
            pointer_from: None,
            give_x: 1.5f64.min(ball_radius_from_mass(mass) * 0.5),
            seconds: 0.0,
            lean: 0.0,
            at_end: false,
        }
    }

    pub fn is_over(&self) -> bool {
        self.at_end || self.seconds > 0.06
    }

    pub fn step(&mut self, dt: f64, pointer: RefVec2, width: f64) -> RefVec2 {
        let pf = *self.pointer_from.get_or_insert(pointer);
        let dx = pointer.x - pf.x;
        let dz = pointer.z - pf.z;
        if self.seconds > 0.0 || dx.abs() > 2.0 || dz.abs() > 2.0 {
            self.seconds += dt;
        }
        let t = (dx / 2.0).tanh();
        let x = self.from.x + t * self.give_x;
        self.lean = -t * 0.26;
        self.at_end = self.seconds > 0.0 && x.min(width - x) < 70.0;
        RefVec2::new(x, self.from.z + dz.clamp(-2.0, 2.0))
    }
}
