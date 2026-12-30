//! Snowman stack settling, wobble riding, carried-chain dynamics, and collapse slump (§10).
use super::balls::{
    contact_spacing, BallId, BallSystem, CarriedState, CarryingState, MAX_BALL_MASS,
};
use super::bank_slump::{SlumpBall, SnowmanSlump};
use super::math::{round_js, SnowRng};
use super::piles::StagedPile;
use super::terrain::LooseDrift;
use std::collections::HashSet;

impl BallSystem {
    pub(crate) fn update_settled(&mut self, dt: f64) {
        let before: Vec<f64> = self
            .all
            .iter()
            .map(|b| self.chain_contact_sum(b.id))
            .collect();
        for b in &mut self.all {
            let target = if b.on.is_some() || b.carrying.is_some() {
                1.0
            } else {
                0.0
            };
            b.settled += (target - b.settled) * 14.0 * dt;
        }
        let after: Vec<f64> = self
            .all
            .iter()
            .map(|b| self.chain_contact_sum(b.id))
            .collect();
        for ((b, &b0), &b1) in self.all.iter_mut().zip(&before).zip(&after) {
            b.z += b1 - b0;
        }
    }

    pub(crate) fn update_riding(&mut self, dt: f64) {
        let n = self.all.len();
        for i in 0..n {
            let id = self.all[i].id;
            let (riding, on_id) = (self.all[i].riding, self.all[i].on);
            if let (Some(mut r), Some(pid)) = (riding, on_id) {
                let p_alive = self.get(pid).is_some_and(|p| p.mass > 0.0);
                if p_alive && self.held != Some(id) && r.seconds < 1.3 {
                    r.seconds += dt;
                    let lean =
                        r.lean * (-2.6 * r.seconds).exp() * (12.0 * r.seconds * r.seconds).cos();
                    self.all[i].riding = Some(r);
                    if let Some(p) = self.get(pid).cloned() {
                        let c = contact_spacing(&self.all[i], &p);
                        self.all[i].x = p.x + lean.sin() * c;
                        self.all[i].z = p.z + lean.cos() * c;
                        self.all[i].vx = 0.0;
                        self.all[i].vz = 0.0;
                    }
                    continue;
                }
            }
            self.all[i].riding = None;
        }
    }

    pub(crate) fn update_carrying(&mut self, dt: f64, tug_lean: f64) {
        let held_id = self.held;
        if let Some(hid) = held_id {
            let has_child = self.all.iter().any(|b| b.on == Some(hid) && b.id != hid);
            if has_child {
                if let Some(idx) = self.index_of(hid) {
                    self.all[idx].carrying = Some(CarryingState {
                        held: true,
                        seconds_down: 0.0,
                    });
                }
            }
        }
        let mut visited: HashSet<BallId> = HashSet::new();
        let n = self.all.len();
        for i in 0..n {
            let Some(mut car) = self.all[i].carrying else {
                continue;
            };
            let id = self.all[i].id;
            let is_held = held_id == Some(id);
            let fast_drop = car.held && !is_held && self.all[i].vx.hypot(self.all[i].vz) > 1000.0;
            let down = !is_held
                && (self.all[i].on.is_some() || self.all[i].wedged || self.all[i].grounded);
            car.held = is_held;
            car.seconds_down = if down { car.seconds_down + dt } else { 0.0 };
            if down {
                self.all[i].vx *= (-22.0 * dt).exp();
            }
            let has_child = self
                .all
                .iter()
                .any(|b| b.on == Some(id) && Some(b.id) != held_id);
            if fast_drop || car.seconds_down > 0.7 || !has_child || self.all[i].riding.is_some() {
                self.all[i].carrying = None;
            } else {
                self.all[i].carrying = Some(car);
                let base_lean = (-self.all[i].vx / 900.0).clamp(-0.2, 0.2)
                    + if is_held { tug_lean } else { 0.0 };
                self.propagate_carried(id, base_lean, dt, held_id, &mut visited);
            }
        }
        for b in &mut self.all {
            if !visited.contains(&b.id) {
                b.carried = None;
            }
        }
    }

    fn propagate_carried(
        &mut self,
        parent_id: BallId,
        target_lean: f64,
        dt: f64,
        held_id: Option<BallId>,
        visited: &mut HashSet<BallId>,
    ) {
        let child_ids: Vec<BallId> = self
            .all
            .iter()
            .filter(|b| {
                b.on == Some(parent_id) && Some(b.id) != held_id && !visited.contains(&b.id)
            })
            .map(|b| b.id)
            .collect();
        for cid in child_ids {
            visited.insert(cid);
            let (Some(pi), Some(ci)) = (self.index_of(parent_id), self.index_of(cid)) else {
                continue;
            };
            let parent = self.all[pi].clone();
            let c_pos = (self.all[ci].x, self.all[ci].z);
            let mut cs = self.all[ci].carried.unwrap_or(CarriedState {
                lean: (c_pos.0 - parent.x).atan2(c_pos.1 - parent.z),
                spin: 0.0,
            });
            let goal = target_lean + parent.carried.map_or(0.0, |pc| pc.lean) * 0.55;
            cs.spin += ((goal - cs.lean) * 170.0 - cs.spin * 8.0) * dt;
            cs.lean = (cs.lean + cs.spin * dt).clamp(-0.55, 0.55);
            let dist = contact_spacing(&self.all[ci], &parent);
            self.all[ci].carried = Some(cs);
            self.all[ci].x = parent.x + cs.lean.sin() * dist;
            self.all[ci].z = parent.z + cs.lean.cos() * dist;
            self.all[ci].vx = parent.vx * 0.9;
            self.all[ci].vz = parent.vz;
            self.propagate_carried(cid, target_lean, dt, held_id, visited);
        }
    }

    pub(crate) fn step_plops(
        &mut self,
        dt: f64,
        drift: &mut LooseDrift,
        pile: &mut StagedPile,
        rng: &mut dyn SnowRng,
    ) {
        if self.tug.as_ref().is_some_and(|t| t.is_over()) {
            if let Some(tug) = self.tug.take() {
                self.plop(&tug.stack_ids, drift, pile);
            }
        }
        let mut to_plop: Vec<Vec<BallId>> = Vec::new();
        for b in &self.all {
            if self.carries(b.id) {
                continue;
            }
            let chain = self.chain_ids(b.id);
            let top_heavy = b.on.is_some_and(|pid| {
                self.held != Some(pid)
                    && self
                        .get(pid)
                        .is_some_and(|p| p.mass > 0.0 && b.radius() > p.radius() * 1.2)
            });
            if chain.len() > 3 || top_heavy || b.seconds_faceless > 0.1 {
                to_plop.push(chain);
            }
        }
        for s in self.snowmen() {
            if let Some(base) = self.get(s[0]) {
                if !drift.has_idx(round_js(base.x) as isize) {
                    to_plop.push(s);
                }
            }
        }
        let heavy_ids: Vec<BallId> = self
            .all
            .iter_mut()
            .filter_map(|b| {
                if b.mass >= MAX_BALL_MASS {
                    b.mass = MAX_BALL_MASS;
                    if b.grounded {
                        return Some(b.id);
                    }
                }
                None
            })
            .collect();
        for s in to_plop {
            self.plop(&s, drift, pile);
        }
        for hid in heavy_ids {
            if !self.carries(hid) {
                self.plop(&[hid], drift, pile);
            }
        }
        self.plops.retain_mut(|p| p.step(dt, drift, pile, rng));
    }

    fn plop(&mut self, ids: &[BallId], drift: &LooseDrift, pile: &StagedPile) {
        let snap: Vec<SlumpBall> = ids
            .iter()
            .filter_map(|&id| self.get(id))
            .filter(|b| b.mass > 0.0)
            .map(|b| SlumpBall {
                x: b.x,
                z: b.z,
                vx: b.vx,
                mass: b.mass,
                seconds_as_head: b.seconds_as_head,
                has_scarf: b.has_scarf,
                gaze: b.gaze,
            })
            .collect();
        if !snap.is_empty() {
            self.plops.push(SnowmanSlump::new(snap, drift, pile));
        }
        for &id in ids {
            if let Some(idx) = self.index_of(id) {
                self.all[idx].mass = 0.0;
                if self.held == Some(id) {
                    self.held = None;
                    self.plopped_in_hand = true;
                }
            }
        }
    }

    pub(crate) fn reach_above(&self, id: BallId) -> f64 {
        let Some(b) = self.get(id) else {
            return 0.0;
        };
        if let Some(child) = self
            .all
            .iter()
            .find(|c| c.carried.is_some() && c.on == Some(id))
        {
            contact_spacing(b, child) + self.reach_above(child.id)
        } else {
            b.radius()
        }
    }
}
