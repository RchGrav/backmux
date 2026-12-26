//! Snowball data types and `BallSystem` lifecycle + substep orchestrator.
use super::bank_and_slump::{ball_radius_from_mass, BaseTug, SnowmanSlump};
use super::math::{mix, round_js, SnowRng, Vec2};
use super::piles::StagedPile;
use super::terrain::LooseDrift;

pub type BallId = u64;
pub(crate) const MAX_BALL_MASS: f64 = 5300.0;

#[derive(Clone, Copy, Debug)]
pub struct CarryingState {
    pub held: bool,
    pub seconds_down: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct CarriedState {
    pub lean: f64,
    pub spin: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct RidingState {
    pub lean: f64,
    pub seconds: f64,
}

#[derive(Clone, Debug)]
pub struct SnowBall {
    pub id: BallId,
    pub x: f64,
    pub z: f64,
    pub vx: f64,
    pub vz: f64,
    pub mass: f64,
    pub angle: f64,
    pub flatness: f64,
    pub grounded: bool,
    pub wedged: bool,
    pub settled: f64,
    pub on: Option<BallId>,
    pub merging_into: Option<BallId>,
    pub carrying: Option<CarryingState>,
    pub carried: Option<CarriedState>,
    pub riding: Option<RidingState>,
    pub seconds_as_head: f64,
    pub seconds_faceless: f64,
    pub has_scarf: bool,
    pub counted: bool,
    pub gaze: Vec2,
}

impl SnowBall {
    #[inline]
    pub fn radius(&self) -> f64 {
        ball_radius_from_mass(self.mass)
    }

    #[inline]
    pub fn is_rolling(&self) -> bool {
        self.carrying.is_none() && self.vx.abs() > 25.0
    }
}

#[inline]
pub fn contact_spacing(a: &SnowBall, b: &SnowBall) -> f64 {
    let settled = if a.z > b.z { a.settled } else { b.settled };
    (a.radius() + b.radius()) * mix(0.88, 0.81, settled)
}

#[derive(Clone, Debug)]
pub struct BallSystem {
    next_id: BallId,
    pub all: Vec<SnowBall>,
    pub plops: Vec<SnowmanSlump>,
    pub held: Option<BallId>,
    pub pushed: Option<BallId>,
    pub push_way: f64,
    pub tug: Option<BaseTug>,
    pub plopped_in_hand: bool,
}

impl Default for BallSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl BallSystem {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            all: Vec::new(),
            plops: Vec::new(),
            held: None,
            pushed: None,
            push_way: 1.0,
            tug: None,
            plopped_in_hand: false,
        }
    }

    pub fn index_of(&self, id: BallId) -> Option<usize> {
        self.all.iter().position(|b| b.id == id)
    }

    pub fn get(&self, id: BallId) -> Option<&SnowBall> {
        self.all.iter().find(|b| b.id == id)
    }

    pub fn chain_ids(&self, id: BallId) -> Vec<BallId> {
        let mut chain = vec![id];
        let mut cur = self.get(id).and_then(|b| b.on);
        while let Some(pid) = cur {
            if chain.contains(&pid) {
                break;
            }
            chain.insert(0, pid);
            cur = self.get(pid).and_then(|b| b.on);
        }
        chain
    }

    pub(crate) fn chain_contact_sum(&self, id: BallId) -> f64 {
        let chain = self.chain_ids(id);
        let mut sum = 0.0;
        for &cid in &chain {
            if let (Some(c), Some(p)) = (
                self.get(cid),
                self.get(cid).and_then(|b| b.on).and_then(|pid| self.get(pid)),
            ) {
                sum += contact_spacing(c, p);
            }
        }
        sum
    }

    #[allow(clippy::too_many_arguments)]
    pub fn make(
        &mut self,
        x: f64,
        z: f64,
        vx: f64,
        vz: f64,
        mass: f64,
        flatness: f64,
        drift: &mut LooseDrift,
        rng: &mut dyn SnowRng,
    ) -> BallId {
        let id = self.next_id;
        self.next_id += 1;
        let ball = SnowBall {
            id, x, z, vx, vz, mass,
            angle: rng.next_f64() * 6.0,
            flatness,
            grounded: false,
            wedged: false,
            settled: 0.0,
            on: None,
            merging_into: None,
            carrying: None,
            carried: None,
            riding: None,
            seconds_as_head: 0.0,
            seconds_faceless: 0.0,
            has_scarf: false,
            counted: false,
            gaze: Vec2::new(0.0, 0.0),
        };
        self.all.push(ball);
        if self.all.len() > 12 {
            let oldest = self.all[0].id;
            self.burst_idx(0, 0.0, drift, rng);
            if self.held == Some(oldest) {
                self.held = None;
            }
        }
        id
    }

    pub fn near(&self, pos: Vec2, pad: f64) -> Option<BallId> {
        self.all
            .iter()
            .rev()
            .find(|b| (b.x - pos.x).hypot(b.z - pos.z) < b.radius() + pad)
            .map(|b| b.id)
    }

    pub fn is_slumping_at(&self, x: f64) -> bool {
        self.plops.iter().any(|p| (p.middle - x).abs() < p.radius * 4.0)
    }

    pub fn carries(&self, id: BallId) -> bool {
        self.all.iter().any(|b| b.on == Some(id))
    }

    pub fn is_planted(&self, id: BallId) -> bool {
        self.held != Some(id) && self.carries(id)
    }

    pub fn push(&mut self, id: Option<BallId>, way: f64) {
        self.pushed = id;
        self.push_way = way;
    }

    pub fn hold(&mut self, id: BallId) {
        self.tug = self.tug_on(id);
        self.held = Some(id);
        self.update_carrying(0.0, 0.0);
    }

    /// Release the held ball WITHOUT modifying its position or velocity.
    pub fn drop(&mut self, drift: &mut LooseDrift, rng: &mut dyn SnowRng) {
        self.plopped_in_hand = false;
        if let Some(hid) = self.held.take() {
            if let Some(idx) = self.index_of(hid) {
                if self.all[idx].mass < 20.0 {
                    self.burst_idx(idx, 0.0, drift, rng);
                }
            }
        }
    }

    pub fn take_from(&mut self, old: &mut Self, new_width: f64, old_width: f64) {
        self.all = std::mem::take(&mut old.all);
        let delta = new_width - old_width;
        let span = (old_width - 80.0).max(1.0);
        for b in &mut self.all {
            b.x += delta * ((b.x - 40.0) / span).clamp(0.0, 1.0);
        }
    }

    pub fn sink_with_pile(&mut self, old_pile: &[f64], drift: &LooseDrift, pile: &StagedPile) {
        let sinks: Vec<f64> = self
            .all
            .iter()
            .map(|b| {
                let root_id = self.chain_ids(b.id)[0];
                let Some(root) = self.get(root_id) else { return 0.0 };
                let col = round_js(root.x) as isize;
                if !root.grounded || !drift.has_idx(col) {
                    return 0.0;
                }
                let ci = col as usize;
                let base_z = (root.z - root.radius()).min(old_pile.get(ci).copied().unwrap_or(0.0));
                (base_z - pile.depth.get(ci).copied().unwrap_or(0.0)).max(0.0)
            })
            .collect();
        for (b, s) in self.all.iter_mut().zip(sinks) {
            b.z -= s;
        }
    }

    pub fn wobble_heads(&mut self, dir: f64) {
        for b in &mut self.all {
            if b.seconds_as_head > 0.0 && b.carried.is_none() && b.riding.is_none() {
                b.riding = Some(RidingState { lean: dir * 0.1, seconds: -0.36 });
            }
        }
    }

    pub fn follow_hand(&mut self, pointer: Vec2, hand: Vec2, delta: Vec2) {
        if let Some(pid) = self.pushed {
            let keep = self.get(pid).is_some_and(|p| {
                let r = p.radius();
                let z_ok = pointer.z > -20.0 && pointer.z < p.z + r + 40.0;
                let x_ok = ((p.x - pointer.x) * self.push_way + 10.0).abs() < r + 32.0;
                self.held.is_none() && p.mass > 0.0 && p.z > -6.0 && z_ok && x_ok
            });
            if keep {
                return;
            }
            self.pushed = None;
        }
        if self.held.is_some() || delta.x.abs() <= delta.z.abs() || pointer.z < -9.0 {
            return;
        }
        let way = if delta.x < 0.0 { -1.0 } else { 1.0 };
        let hit = self
            .all
            .iter()
            .find(|b| {
                let r = b.radius();
                let dist = (b.x - hand.x) * way;
                b.on.is_none()
                    && !self.carries(b.id)
                    && b.grounded
                    && pointer.z > b.z - r - 20.0
                    && pointer.z < b.z + r
                    && dist > 0.0
                    && dist < r + 3.0 + delta.x.abs()
            })
            .map(|b| b.id);
        self.push(hit, way);
    }

    pub fn snowmen(&self) -> Vec<Vec<BallId>> {
        self.all
            .iter()
            .filter(|b| b.on.is_some() && b.seconds_as_head > 0.0)
            .map(|b| self.chain_ids(b.id))
            .collect()
    }

    fn tug_on(&self, id: BallId) -> Option<BaseTug> {
        let stack = self
            .snowmen()
            .into_iter()
            .find(|s| s.len() > 1 && s[..s.len() - 1].contains(&id))?;
        let b = self.get(id)?;
        Some(BaseTug::new(stack, Vec2::new(b.x, b.z), b.mass))
    }

    pub fn step(
        &mut self,
        dt: f64,
        pointer: Vec2,
        support_h: f64,
        drift: &mut LooseDrift,
        pile: &mut StagedPile,
        rng: &mut dyn SnowRng,
    ) -> bool {
        let old_pos: Vec<(BallId, f64, f64)> = self.all.iter().map(|b| (b.id, b.x, b.z)).collect();
        if self.held.is_none() && self.tug.as_ref().is_some_and(|t| t.seconds == 0.0) {
            self.tug = None;
        }
        if self.tug.is_none() {
            if let Some(hid) = self.held {
                self.tug = self.tug_on(hid);
            }
        }
        let target = if let Some(tug) = &mut self.tug {
            tug.step(dt, pointer, drift.width as f64)
        } else {
            pointer
        };
        let substeps = (dt * 240.0).ceil().max(1.0) as usize;
        let h = dt / substeps as f64;
        for _ in 0..substeps {
            let n = self.all.len();
            for i in 0..n {
                if let Some(mid) = self.all[i].merging_into {
                    if let Some(mi) = self.index_of(mid) {
                        if self.all[mi].mass > 0.0 {
                            let dm = if self.all[i].mass < 30.0 {
                                self.all[i].mass
                            } else {
                                self.all[i].mass * 11.0 * h
                            };
                            self.all[i].mass -= dm;
                            self.all[mi].mass += dm;
                            let dx = (self.all[mi].vx * 0.6 + (self.all[mi].x - self.all[i].x) * 2.0) * h;
                            self.all[i].x += dx;
                            continue;
                        }
                    }
                    self.all[i].merging_into = None;
                }
                let active = self.all[i].mass > 0.0
                    && (self.held == Some(self.all[i].id)
                        || (self.all[i].carried.is_none() && self.all[i].riding.is_none()));
                if active {
                    self.all[i].merging_into = None;
                    self.move_ball(i, h, target, support_h, drift, pile, rng);
                }
            }
        }

        self.step_plops(dt, drift, pile, rng);

        let mut changed = self.all.iter().any(|b| {
            let moved = old_pos
                .iter()
                .find(|&&(id, _, _)| id == b.id)
                .is_some_and(|&(_, ox, oz)| (b.x - ox).hypot(b.z - oz) > dt);
            b.flatness > 0.01 || b.merging_into.is_some() || b.carrying.is_some() || b.riding.is_some() || moved
        });

        let held_id = self.held;
        let ids_keep: Vec<bool> = self
            .all
            .iter()
            .map(|b| b.mass > 0.0 && (b.z > -1200.0 || Some(self.chain_ids(b.id)[0]) == held_id))
            .collect();
        let mut idx = 0;
        self.all.retain(|_| {
            let k = ids_keep[idx];
            idx += 1;
            k
        });

        self.update_settled(dt);
        self.update_riding(dt);
        let tug_lean = self.tug.as_ref().map_or(0.0, |t| t.lean);
        self.update_carrying(dt, tug_lean);

        let planted: Vec<(f64, f64, f64)> = self
            .all
            .iter()
            .filter(|b| b.grounded && self.is_planted(b.id))
            .map(|b| (b.x, b.radius() + 8.0, b.z - b.radius() - 1.0))
            .collect();
        for (x, r, min_h) in planted {
            pile.spare(x, r, min_h);
        }

        let n = self.all.len();
        for i in 0..n {
            let id = self.all[i].id;
            let on_id = self.all[i].on;
            let is_top = on_id.is_some() && !self.carries(id);
            let root_id = self.chain_ids(id)[0];
            let root_r = self.get(root_id).map_or(0.0, |r| r.radius());
            let prev_head = self.all[i].seconds_as_head;
            let next_head = if is_top && (prev_head > 0.0 || root_r >= 10.5) {
                (prev_head + dt).min(2.2)
            } else {
                0.0
            };
            changed |= next_head != prev_head;
            self.all[i].seconds_as_head = next_head;

            let faceless = (self.all[i].wedged && self.all[i].vx.hypot(self.all[i].vz) < 25.0)
                || (is_top && next_head == 0.0);
            self.all[i].seconds_faceless = if faceless {
                self.all[i].seconds_faceless + dt
            } else {
                0.0
            };

            let parent_on = on_id.and_then(|pid| self.get(pid)).and_then(|p| p.on).is_some();
            self.all[i].has_scarf = next_head > 0.0 && (parent_on || self.all[i].has_scarf);

            if next_head > 0.0 {
                if let Some(pid) = on_id {
                    let parent_mass = self.get(pid).map_or(0.0, |p| p.mass);
                    let b = &mut self.all[i];
                    b.mass += (parent_mass * 0.45 - b.mass).max(0.0) * 7.0 * dt;
                    let eye_z = b.z + b.radius() / 4.0;
                    let gx = ((pointer.x - b.x) / 60.0).clamp(-1.0, 1.0) - b.gaze.x;
                    let gz = ((pointer.z - eye_z) / 70.0).clamp(-1.0, 1.0) - b.gaze.z;
                    changed |= gx.hypot(gz) > 0.02;
                    b.gaze.x += gx * 9.0 * dt;
                    b.gaze.z += gz * 9.0 * dt;
                }
            }
        }
        changed || !self.plops.is_empty()
    }
}
