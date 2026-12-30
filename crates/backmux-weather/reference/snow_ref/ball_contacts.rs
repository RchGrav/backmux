//! Snowball spring/gravity integration, visible-surface floor & edge contacts,
//! ball-to-ball collisions, merging, shoving, and bursting (§9.2–9.4).
use super::balls::{contact_spacing, BallSystem, SnowBall};
use super::math::{round_js, RefVec2, SnowRng};
use super::piles::{visible_height, StagedPile};
use super::terrain::LooseDrift;

#[inline]
fn project_normal(ball: &mut SnowBall, target: RefVec2, min_dist: f64) -> f64 {
    let dx = ball.x - target.x;
    let dz = ball.z - target.z;
    let r = dx.hypot(dz);
    if r == 0.0 || r >= min_dist {
        return 0.0;
    }
    let nx = dx / r;
    let nz = dz / r;
    let inward = (-ball.vx * nx - ball.vz * nz).max(0.0);
    ball.x = target.x + nx * min_dist;
    ball.z = target.z + nz * min_dist;
    ball.vx += inward * nx;
    ball.vz += inward * nz;
    inward
}

impl BallSystem {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn move_ball(
        &mut self,
        i: usize,
        h: f64,
        target: RefVec2,
        support_h: f64,
        drift: &mut LooseDrift,
        pile: &mut StagedPile,
        rng: &mut dyn SnowRng,
    ) {
        let id = self.all[i].id;
        let ox = self.all[i].x;
        let oz = self.all[i].z;
        let r = self.all[i].radius();
        let is_held = self.held == Some(id);
        let is_pushed = self.pushed == Some(id);
        self.all[i].grounded = false;

        if is_held {
            let k = 1700.0 / (1.0 + self.all[i].mass / 600.0);
            let damp = 1.7 * k.sqrt();
            let b = &mut self.all[i];
            b.vx += ((target.x - b.x) * k - b.vx * damp) * h;
            b.vz += ((target.z - b.z) * k - b.vz * damp) * h;
        } else if is_pushed {
            let k = 1500.0 / (1.0 + self.all[i].mass / 1500.0);
            let gap = ((target.x - self.all[i].x) * self.push_way + r + 3.0).max(0.0);
            let b = &mut self.all[i];
            b.vx += (self.push_way * gap * k - b.vx * 1.8 * k.sqrt()) * h;
        } else {
            self.all[i].vx -= self.all[i].vx * 0.5 * h;
        }

        let b = &mut self.all[i];
        b.vz -= 1500.0 * h;
        b.x += b.vx * h;
        b.z += b.vz * h;
        b.flatness *= 1.0 - 7.0 * h;

        if is_held && b.mass < 230.0 && b.z.abs() < 26.0 {
            let bx = b.x;
            let mut gained = 0.0;
            drift.around(bx, 22.0, |d, col| {
                let u = (col as f64 - bx) / 22.0;
                gained += d.cut(col, d.depth[col] - 60.0 * h * (1.0 - u * u), 0.4);
            });
            self.all[i].mass += gained;
        }

        let col = round_js(self.all[i].x) as isize;
        if drift.has_idx(col) && oz > drift.floor[col as usize] - 3.0 {
            self.meet_drift(i, col as usize, h, ox, oz, drift, pile, rng);
        } else {
            let extra_h = self.reach_above(id) - r;
            let w = drift.width as f64;
            let clamp_pt = |px: f64, pz: f64| {
                RefVec2::new(
                    px.clamp(11.0, (w - 12.0).max(11.0)),
                    pz.clamp((14.0 - support_h - extra_h).min(-14.0), -14.0),
                )
            };
            let cur = RefVec2::new(self.all[i].x, self.all[i].z);
            let cur_c = clamp_pt(cur.x, cur.z);
            let old_c = clamp_pt(ox, oz);
            let cur_in = cur_c.x == cur.x && cur_c.z == cur.z;
            let old_in = old_c.x == ox && old_c.z == oz;
            if is_held && cur_in && !old_in {
                let b = &mut self.all[i];
                b.x = ox;
                b.z = oz;
                b.vx = 0.0;
                b.vz = 0.0;
            }
            let clamped = clamp_pt(self.all[i].x, self.all[i].z);
            let inward = project_normal(&mut self.all[i], clamped, r + 13.0);
            if inward > 470.0 && !is_held && self.all[i].carrying.is_none() {
                self.burst_idx(i, 0.0, drift, rng);
            }
        }

        self.meet_others(i, ox, h, drift, rng);
        if self.all[i].carrying.is_none() {
            let mult = if self.all[i].grounded { 1.0 } else { 0.15 };
            self.all[i].angle += (self.all[i].x - ox) / r.max(6.0) * mult;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn meet_drift(
        &mut self,
        i: usize,
        col: usize,
        h: f64,
        ox: f64,
        oz: f64,
        drift: &mut LooseDrift,
        pile: &mut StagedPile,
        rng: &mut dyn SnowRng,
    ) {
        let r = self.all[i].radius();
        let unheld = self.held != Some(self.all[i].id);
        let travel = (self.all[i].x - ox).abs();
        let base = drift.floor[col] + drift.packed_depth(col) + r - 1.0;
        let pile_col = pile.depth.get(col).copied().unwrap_or(0.0);
        let extra = pile_col.min((oz - base).max(0.0) + travel * 1.2);
        let mut support = base + if self.all[i].on.is_some() { 0.0 } else { extra };
        // Ride on the visible contour across deep drifts so rolling balls never sink.
        if self.all[i].on.is_none() && pile_col >= 30.0 {
            let x = self.all[i].x;
            drift.around(x, r, |d, c| {
                let contour = visible_height(d, &[], pile, c);
                let arc = (r * r - (c as f64 - x).powi(2)).max(0.0).sqrt();
                support = support.max(contour + arc - 1.0);
            });
        }

        if self.pushed == Some(self.all[i].id) {
            let ahead = (drift.depth_at(self.all[i].x + self.push_way * (r + 2.0)) / 7.0).min(1.0);
            let m = self.all[i].mass;
            self.all[i].mass += travel * (3.0 - 2.2 * ahead) * (1.0 - m / 2500.0).max(0.0);
        }

        if self.all[i].z < support {
            self.all[i].z = support;
            self.all[i].grounded = true;
            if self.all[i].is_rolling() {
                let bx = self.all[i].x;
                let e = travel * 4.0 / r.max(1e-6) * (1.0 - self.all[i].mass / 6000.0).max(0.0);
                let mut gained = 0.0;
                drift.around(bx, r, |_, c| {
                    let u = (c as f64 - bx) / r.max(1e-6);
                    gained += pile.take(c, e * (1.0 - u * u));
                });
                self.all[i].mass += gained;
            }
            if unheld && self.all[i].carrying.is_none() && self.all[i].vz < -470.0 {
                self.burst_idx(i, 0.45, drift, rng);
                return;
            }
            self.all[i].vz = 0.0;
            if unheld && drift.width > 0 {
                let right = (col + 1).min(drift.width - 1);
                let left = col.saturating_sub(1);
                let slope = drift.floor[right] - drift.floor[left];
                self.all[i].vx -= self.all[i].vx.clamp(-90.0 * h, 90.0 * h) + slope * 400.0 * h;
            }
        }

        let rolling = self.all[i].is_rolling();
        let bx = self.all[i].x;
        let bz = self.all[i].z;
        let mut gained = 0.0;
        drift.around(bx, r, |d, c| {
            let dx = c as f64 - bx;
            let clearance = bz - (r * r - dx * dx).max(0.0).sqrt() - d.floor[c];
            if rolling {
                gained += d.cut(c, (clearance - 1.0).max(0.25), 0.5);
            } else {
                d.pack(c, clearance + 1.5);
            }
        });
        let m = self.all[i].mass;
        if m + gained > 0.0 {
            self.all[i].vx *= m / (m + gained);
        }
        self.all[i].mass += gained;
    }

    fn meet_others(
        &mut self,
        i: usize,
        ox: f64,
        h: f64,
        drift: &mut LooseDrift,
        rng: &mut dyn SnowRng,
    ) {
        let id = self.all[i].id;
        let unheld = self.held != Some(id);
        let prev_on = self.all[i].on;
        let skip_held = prev_on.filter(|pid| self.held != Some(*pid)).and(self.held);
        self.all[i].on = None;
        let mut any_above = false;
        let n = self.all.len();
        for j in 0..n {
            if j == i {
                continue;
            }
            let oid = self.all[j].id;
            if Some(oid) == skip_held
                || self.all[i].mass == 0.0
                || self.all[j].mass == 0.0
                || self.all[j].carried.is_some()
                || self.all[j].carrying.is_some_and(|c| c.held)
                || self.all[j].merging_into.is_some()
            {
                continue;
            }
            let dx = self.all[i].x - self.all[j].x;
            let dz = self.all[i].z - self.all[j].z;
            let dist = dx.hypot(dz);
            let min_d = contact_spacing(&self.all[i], &self.all[j]);
            if dist >= min_d {
                if unheld
                    && self.all[i].on.is_none()
                    && Some(oid) == prev_on
                    && self.held != Some(oid)
                    && !self.carries(oid)
                    && !self.all[j].wedged
                    && dz > 0.6 * dist
                    && dist <= min_d + 0.75
                    && (self.all[i].vx - self.all[j].vx).hypot(self.all[i].vz - self.all[j].vz)
                        <= 45.0
                {
                    self.all[i].on = Some(oid);
                }
                continue;
            }
            if dz < -dist * 0.5 {
                continue;
            }
            if unheld
                && self.held != Some(oid)
                && self.all[i].carrying.is_none()
                && self.all[j].carrying.is_none()
                && (self.all[i].vx - self.all[j].vx).hypot(self.all[i].vz - self.all[j].vz) > 470.0
            {
                self.burst_idx(j, 0.0, drift, rng);
                self.burst_idx(i, 0.0, drift, rng);
                return;
            }
            if !self.shove(i, j, min_d - dist, drift, rng) {
                let target = RefVec2::new(self.all[j].x, self.all[j].z);
                project_normal(&mut self.all[i], target, min_d);
                if unheld && dz > 0.0 {
                    any_above = true;
                }
                if unheld && dz > 0.6 * dist && !self.carries(oid) && !self.all[j].wedged {
                    self.all[i].x = ox - dx * 6.0 * h;
                    self.all[i].vx = 0.0;
                    self.all[i].vz = 0.0;
                    self.all[i].on = Some(oid);
                }
            }
        }
        self.all[i].wedged = any_above && self.all[i].on.is_none() && !self.all[i].grounded;
    }

    fn shove(
        &mut self,
        i: usize,
        j: usize,
        overlap: f64,
        drift: &mut LooseDrift,
        rng: &mut dyn SnowRng,
    ) -> bool {
        let ri = self.all[i].radius();
        let rj = self.all[j].radius();
        let dz_bot = (self.all[i].z - ri) - (self.all[j].z - rj);
        if dz_bot.abs() >= ri.min(rj) * 0.9 || (!self.all[i].grounded && !self.all[j].grounded) {
            return false;
        }
        let sign = if self.all[i].x < self.all[j].x {
            -1.0
        } else {
            1.0
        };
        let i_big = self.all[i].mass > self.all[j].mass * 3.0;
        let i_ctrl = self.held == Some(self.all[i].id) || self.pushed == Some(self.all[i].id);
        let j_planted = self.is_planted(self.all[j].id);
        if j_planted && self.pushed == Some(self.all[i].id) {
            self.pushed = None;
        }
        let thresh = if i_ctrl { -20.0 } else { -90.0 };
        if i_big
            && self.all[i].carrying.is_none()
            && !j_planted
            && self.held != Some(self.all[j].id)
            && self.all[i].vx * sign < thresh
        {
            self.all[j].merging_into = Some(self.all[i].id);
            self.all[j].on = None;
            drift.spray(
                14.0,
                self.all[j].x,
                self.all[j].z + 4.0,
                self.all[i].vx * 0.6,
                80.0,
                4.0,
                45.0,
                rng,
            );
            return true;
        }
        let base_share = if self.all[j].mass > self.all[i].mass * 3.0 {
            1.0
        } else {
            self.all[j].mass / (self.all[i].mass + self.all[j].mass).max(1e-6)
        };
        let share = if i_big { 0.0 } else { base_share };
        let i_planted = self.is_planted(self.all[i].id);
        let p = if j_planted == i_planted {
            share
        } else {
            f64::from(u8::from(j_planted))
        };
        let inward = ((self.all[i].vx - self.all[j].vx) * sign).min(0.0);
        self.all[i].x += sign * overlap * p;
        self.all[j].x -= sign * overlap * (1.0 - p);
        self.all[i].vx -= sign * inward * p;
        self.all[j].vx += sign * inward * (1.0 - p);
        true
    }

    pub fn burst_idx(
        &mut self,
        idx: usize,
        heap_frac: f64,
        drift: &mut LooseDrift,
        rng: &mut dyn SnowRng,
    ) {
        let Some(b) = self.all.get_mut(idx) else {
            return;
        };
        let r = b.radius();
        if heap_frac != 0.0 {
            drift.heap(b.mass * heap_frac, b.x, r * 2.1, 1.2);
        }
        drift.spray(
            b.mass * (1.0 - heap_frac),
            b.x,
            b.z + 2.0,
            b.vx * 0.5,
            110.0,
            r,
            170.0,
            rng,
        );
        b.mass = 0.0;
    }
}
