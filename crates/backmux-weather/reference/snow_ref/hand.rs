//! Pointer hand lag, plowing sweeps, distance gathering, mass curling,
//! and `(x, z)`-aware grabbing/dropping controller (§8–9).
use super::balls::{BallId, BallSystem};
use super::bank_slump::{ball_radius_from_mass, PlowBank};
use super::math::{approach, round_js, RefVec2, SnowRng};
use super::piles::{visible_height, StagedPile};
use super::terrain::LooseDrift;

#[derive(Clone, Debug)]
pub struct HandController {
    pub pointer: RefVec2,
    pub last_pointer: RefVec2,
    pub hand: RefVec2,
    pub speed: f64,
    pub gathered: f64,
    pub bank: PlowBank,
    pub balls: BallSystem,
}

impl HandController {
    pub fn new(width: usize) -> Self {
        let start = RefVec2::new(0.0, 1000.0);
        Self {
            pointer: start,
            last_pointer: start,
            hand: start,
            speed: 0.0,
            gathered: 0.0,
            bank: PlowBank::new(width),
            balls: BallSystem::new(),
        }
    }

    pub fn point(&mut self, pos: RefVec2, entry_reset: bool, drift: &mut LooseDrift) {
        self.pointer = pos;
        if entry_reset {
            self.bank.let_go(drift);
            self.balls.pushed = None;
            self.hand = pos;
            self.last_pointer = pos;
        }
    }

    /// Resolve overlapping ball hits by smallest nonnegative edge distance `< 14 p`, then highest `z`.
    pub fn ball_under_finger(&self) -> Option<BallId> {
        let p = self.pointer;
        let edge_dist =
            |x: f64, z: f64, m: f64| ((x - p.x).hypot(z - p.z) - ball_radius_from_mass(m)).max(0.0);
        let mut best: Option<(f64, f64, BallId)> = None;
        for b in &self.balls.all {
            let d = edge_dist(b.x, b.z, b.mass);
            if d >= 14.0 {
                continue;
            }
            let replace = match best {
                None => true,
                Some((bd, bz, _)) => d < bd || (d == bd && b.z > bz),
            };
            if replace {
                best = Some((d, b.z, b.id));
            }
        }
        best.map(|(_, _, id)| id)
    }

    /// Accurate `(x, z)`-aware target acquisition (§9.1): clicking in empty sky returns `false`.
    pub fn can_grab(&self, drift: &LooseDrift) -> bool {
        self.can_grab_at_pos(self.pointer, drift)
    }

    /// Read-only `(x, z)`-aware grab check at `pos` without mutating `self.pointer`.
    pub fn can_grab_at_pos(&self, pos: RefVec2, drift: &LooseDrift) -> bool {
        if self.balls.near(pos, 5.0).is_some() || self.balls.pushed.is_some() {
            return true;
        }
        if pos.z <= -4.0 {
            return false;
        }
        let thresh = 1.5f64.max(pos.z - 12.0);
        [-20.0, 0.0, 20.0]
            .iter()
            .any(|&off| drift.depth_at(pos.x + off) > thresh)
    }

    /// Surface-aware `(x, z)` grab check against combined visible snow (`drift + bank + piles`),
    /// permitting scooping on both early drifts and deep staged piles while still rejecting empty sky.
    pub fn can_grab_surface(
        &self,
        drift: &LooseDrift,
        on_box: &StagedPile,
        ground: &StagedPile,
    ) -> bool {
        self.can_grab_surface_at(self.pointer, drift, on_box, ground)
    }

    /// Read-only surface-aware `(x, z)` grab check at `pos` without mutating `self.pointer`
    /// or cloning `HandController`.
    pub fn can_grab_surface_at(
        &self,
        pos: RefVec2,
        drift: &LooseDrift,
        on_box: &StagedPile,
        ground: &StagedPile,
    ) -> bool {
        if self.can_grab_at_pos(pos, drift) {
            return true;
        }
        if pos.z <= -4.0 || drift.width == 0 {
            return false;
        }
        let thresh = 0.4f64.max(pos.z - 12.0);
        [-20.0, 0.0, 20.0].iter().any(|&off| {
            let x = (pos.x + off).clamp(0.0, (drift.width - 1) as f64) as usize;
            let pile = if ground.depth.get(x).copied().unwrap_or(0.0)
                > on_box.depth.get(x).copied().unwrap_or(0.0)
            {
                ground
            } else {
                on_box
            };
            visible_height(drift, &self.bank.depth, pile, x) > thresh
        })
    }

    pub fn grab(&mut self, drift: &mut LooseDrift, rng: &mut dyn SnowRng) {
        self.bank.let_go(drift);
        let hit = self
            .balls
            .near(self.pointer, 5.0)
            .and_then(|_| self.ball_under_finger())
            .or(self.balls.pushed);
        let id = match hit {
            Some(existing) => existing,
            None => self.balls.make(
                self.pointer.x,
                self.pointer.z,
                0.0,
                0.0,
                0.01,
                0.0,
                drift,
                rng,
            ),
        };
        self.balls.hold(id);
    }

    pub fn drop(&mut self, drift: &mut LooseDrift, rng: &mut dyn SnowRng) {
        self.balls.drop(drift, rng);
    }

    pub fn step(
        &mut self,
        dt: f64,
        support_h: f64,
        drift: &mut LooseDrift,
        pile: &mut StagedPile,
        rng: &mut dyn SnowRng,
    ) -> bool {
        if !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let t = dt.clamp(1e-5, 1.0 / 30.0);
        let l = self.pointer.x - self.hand.x;
        let lag = if self.bank.mass > 0.0 && l * self.bank.way > 0.0 {
            approach(t, 0.008 + self.bank.mass / 16_000.0)
        } else {
            1.0
        };
        let delta = RefVec2::new(l * lag, self.pointer.z - self.hand.z);
        let raw_speed =
            (self.pointer.x - self.last_pointer.x).hypot(self.pointer.z - self.last_pointer.z) / t;
        self.speed += (raw_speed.min(1500.0) - self.speed) * 20.0 * t;
        self.last_pointer = self.pointer;

        self.balls.follow_hand(self.pointer, self.hand, delta);

        if self.balls.held.is_some()
            || self.balls.pushed.is_some()
            || self.balls.plopped_in_hand
            || self.balls.is_slumping_at(self.pointer.x)
        {
            self.bank.let_go(drift);
        } else if self.balls.near(self.pointer, 8.0).is_none() {
            let steps = (delta.x.hypot(delta.z) / 2.0).ceil() as usize;
            for k in 1..=steps {
                let d = RefVec2::new(delta.x / steps as f64, delta.z / steps as f64);
                let p = RefVec2::new(self.hand.x + d.x * k as f64, self.hand.z + d.z * k as f64);
                self.bank.touch(drift, p, d, self.speed, rng);
            }
        }

        self.gather(delta, drift, pile, rng);
        self.hand = RefVec2::new(self.hand.x + delta.x, self.pointer.z);
        if self.bank.mass > 300.0 && self.speed < 600.0 {
            self.curl(drift, rng);
        }

        let b_changed = self
            .balls
            .step(t, self.pointer, support_h, drift, pile, rng);
        drift.step_crumbs(
            t,
            self.hand.x,
            self.hand.z,
            (delta.x / t).clamp(-900.0, 900.0),
            (delta.z / t).clamp(-900.0, 900.0),
        );
        let bank_changed = self.bank.shape(drift, t);
        let rounded = drift.round(t);
        let bank_moving = self.bank.mass > 0.0 && l.abs() > 0.05;
        b_changed || bank_changed || rounded || bank_moving || !drift.crumbs.is_empty()
    }

    fn gather(
        &mut self,
        delta: RefVec2,
        drift: &mut LooseDrift,
        pile: &StagedPile,
        rng: &mut dyn SnowRng,
    ) {
        if delta.x.abs() < 0.05 {
            return;
        }
        let way = if delta.x < 0.0 { -1.0 } else { 1.0 };
        let c_depth = |off: f64| {
            if pile.width == 0 {
                return 0.0;
            }
            let idx = (round_js(self.pointer.x + way * off) as isize)
                .clamp(0, pile.width as isize - 1) as usize;
            pile.depth[idx]
        };
        let on_drift = drift.has(self.pointer.x)
            && self.pointer.z > -10.0
            && c_depth(12.0).max(c_depth(40.0)) > self.pointer.z - 22.0;
        let blocked = self.balls.pushed.is_some()
            || self.balls.held.is_some()
            || self.balls.near(self.pointer, 30.0).is_some();
        let planted_ahead = self.balls.all.iter().any(|b| {
            let d = (b.x - self.pointer.x) * way;
            d > 0.0 && d < 110.0 && self.balls.is_planted(b.id)
        });
        if blocked
            || self.balls.plopped_in_hand
            || self.balls.is_slumping_at(self.pointer.x)
            || planted_ahead
            || !on_drift
            || self.speed > 600.0
            || self.gathered * way < 0.0
        {
            self.gathered = 0.0;
            return;
        }
        if delta.z.abs() <= delta.x.abs() * 1.5 {
            self.gathered += delta.x;
        }
        if self.gathered.abs() >= 44.0 {
            let mass = (self.bank.mass + 40.0).max(90.0 + (c_depth(40.0) * 10.0).min(110.0));
            let bx = self.pointer.x + way * 10.0;
            let bz = c_depth(10.0) + ball_radius_from_mass(mass) + 1.0;
            let id = self
                .balls
                .make(bx, bz, way * self.speed, 0.0, mass, 1.0, drift, rng);
            self.balls.push(Some(id), way);
            self.bank.clear();
            self.gathered = 0.0;
        }
    }

    fn curl(&mut self, drift: &mut LooseDrift, rng: &mut dyn SnowRng) {
        let r = 2.0 + self.bank.half_width;
        let bx = self.bank.back + self.bank.way * r;
        let mass = self.bank.mass + 90.0;
        let id = self.balls.make(
            bx,
            7.5,
            self.bank.way * self.speed,
            0.0,
            mass,
            1.0,
            drift,
            rng,
        );
        self.balls.push(Some(id), self.bank.way);
        let cx = self.bank.back + self.bank.way * (r - 6.0) * 0.5;
        drift.around(cx, (r + 6.0) * 0.5, |d, col| {
            d.cut(col, 0.9, 0.0);
        });
        self.bank.clear();
    }
}
