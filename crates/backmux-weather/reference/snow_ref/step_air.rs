//! Airborne snow flakes, lifted saltation/scroll powder, wind wisps, and dual-pile
//! profile merge/split helpers for `SnowRefEngine` (§§3–6, `BM-123`).
use super::bank_slump::ball_radius_from_mass;
use super::math::{round_js, smooth, SnowRng};
use super::piles::visible_height;
use super::{Flake, LiftedPowder, SnowRefEngine, WindWisp};
use backmux_weather::SnowSeverity;

impl SnowRefEngine {
    pub fn spawn_snowman(&mut self, col_frac: f64) -> u32 {
        let x = (self.ref_w * col_frac.clamp(0.15, 0.85)).round();
        // Terminal 8x16 p proportioned 3-tier snowman (~6.5 rows tall, rows 22..28 on 100x30).
        let recipe = backmux_weather::recipes::SNOW_V1;
        let [base_m, mid_m, head_m] = recipe.tier_mass;
        let base_r = ball_radius_from_mass(base_m);
        let mid_r = ball_radius_from_mass(mid_m);
        let head_r = ball_radius_from_mass(head_m);
        let col = (round_js(x) as usize).min(self.drift.width.saturating_sub(1));
        let floor_z = self.drift.floor.get(col).copied().unwrap_or(1.0)
            + self.drift.depth.get(col).copied().unwrap_or(0.0)
            + self
                .piles
                .on_box
                .depth
                .get(col)
                .copied()
                .unwrap_or(0.0)
                .max(self.piles.ground.depth.get(col).copied().unwrap_or(0.0));
        let base_id = self.hand.balls.make(
            x,
            floor_z + base_r,
            0.0,
            0.0,
            base_m,
            0.0,
            &mut self.drift,
            &mut self.rng,
        );
        self.hand.balls.make(
            x,
            floor_z + base_r * 2.0 + mid_r + 2.0,
            0.0,
            0.0,
            mid_m,
            0.0,
            &mut self.drift,
            &mut self.rng,
        );
        for _ in 0..recipe.settle_steps[0] {
            self.hand.step(
                recipe.tick_s,
                self.ref_h,
                &mut self.drift,
                &mut self.piles.on_box,
                &mut self.rng,
            );
        }
        self.hand.balls.make(
            x,
            floor_z + base_r * 2.0 + mid_r * 2.0 + head_r + 4.0,
            0.0,
            0.0,
            head_m,
            0.0,
            &mut self.drift,
            &mut self.rng,
        );
        for _ in 0..recipe.settle_steps[1] {
            self.hand.step(
                recipe.tick_s,
                self.ref_h,
                &mut self.drift,
                &mut self.piles.on_box,
                &mut self.rng,
            );
        }
        base_id as u32
    }

    /// Launch a snowball in shared `SnowRefEngine` coordinates (`col/row` + `cols/s, rows/s`).
    pub fn throw_snowball(&mut self, col: f32, row: f32, vx: f32, vy: f32, mass: f32) -> u32 {
        let x = ((f64::from(col) + 0.5) * 8.0).clamp(4.0, (self.ref_w - 4.0).max(4.0));
        let y = (f64::from(row) + 0.5) * 16.0;
        let z = (self.ref_h - y).max(8.0);
        let vx_p = if vx.is_finite() {
            (f64::from(vx) * 8.0).clamp(-900.0, 900.0)
        } else {
            0.0
        };
        let vz_p = if vy.is_finite() {
            (f64::from(vy) * 16.0).clamp(-900.0, 900.0)
        } else {
            0.0
        };
        let ref_mass = (f64::from(mass.clamp(6.0, 400.0)) * 4.0).clamp(80.0, 1600.0);
        self.hand.balls.make(
            x,
            z,
            vx_p,
            vz_p,
            ref_mass,
            0.0,
            &mut self.drift,
            &mut self.rng,
        ) as u32
    }

    pub fn live_ball_count(&self) -> usize {
        self.hand.balls.all.iter().filter(|b| b.mass > 0.0).count()
    }

    pub fn snowman_count(&self) -> usize {
        self.hand.balls.snowmen().len()
    }

    /// Apply positive-temperature thaw, melting exposed thin snow first while retaining
    /// shaded patches (`shaded_fraction`). Returns total melted mass.
    pub fn apply_thaw(
        &mut self,
        ambient_c: f64,
        sunlight: f64,
        shaded_fraction: f64,
        dt: f64,
    ) -> f64 {
        if ambient_c <= 0.0 {
            return 0.0;
        }
        let exposed_rate = ambient_c * (1.0 + 0.4 * sunlight) * 0.65 * dt;
        let shaded_cutoff = (self.drift.width as f64 * shaded_fraction.clamp(0.0, 0.85)) as usize;
        let mut melted = self.ledges.thaw((exposed_rate * 0.5) as f32);
        for i in 0..self.drift.width {
            let factor = if i < shaded_cutoff { 0.12 } else { 1.0 };
            let loss = exposed_rate * factor;
            melted += self.drift.cut(i, self.drift.depth[i] - loss, 0.0);
            melted += self.piles.on_box.take(i, loss * 0.8);
            melted += self.piles.ground.take(i, loss * 0.4);
        }
        self.piles.on_box.recompute_max();
        self.piles.ground.recompute_max();
        for b in &mut self.hand.balls.all {
            let dm = (exposed_rate * 4.0).min(b.mass);
            b.mass -= dm;
            melted += dm;
        }
        self.hand.balls.all.retain(|b| b.mass >= 20.0);
        melted
    }

    pub(super) fn lift_surface_powder(&mut self, dt: f64) {
        let cols_px = usize::from(self.cols) * 2;
        let blizzard_saltation = self.signed_wind.abs() >= 0.45 && self.total_stock_mass() > 1.0;
        let wind_sign = if self.signed_wind < 0.0 { -1.0 } else { 1.0 };
        let planted_spans: Vec<(f64, f64)> = self
            .hand
            .balls
            .all
            .iter()
            .filter(|b| b.grounded && self.hand.balls.is_planted(b.id))
            .map(|b| (b.x, b.radius() + 4.0))
            .collect();

        for x in 0..cols_px {
            if self.powder.len() >= 2048 {
                break;
            }
            let i = x * 4 + 2;
            if i + 2 >= self.drift.width {
                break;
            }
            let flow_c = self.flow.flow.get(x / 2).copied().unwrap_or(0.0);
            let wind_salt = if blizzard_saltation {
                ((self.signed_wind.abs() - 0.4) * 0.45 * dt * 62.5).clamp(0.0, 0.35)
            } else {
                0.0
            };
            if flow_c == 0.0 && self.wakes.is_empty() && wind_salt == 0.0 {
                continue;
            }
            let pile = if self.piles.ground.depth[i] > self.piles.on_box.depth[i] {
                &self.piles.ground
            } else {
                &self.piles.on_box
            };
            let height = visible_height(&self.drift, &self.hand.bank.depth, pile, i);
            if height <= 0.1 {
                continue;
            }
            let y = self.ref_h - height;
            let (wx, wy) = self.wakes.sample(i as f64, y, self.ref_w);
            let sweep = ((wx.abs() * 0.45 - wy - 18.0) / 110.0).clamp(0.0, 1.0);
            let energy = (flow_c + sweep + wind_salt).min(1.0);
            if energy <= 0.0 || self.rng.next_f64() > energy {
                continue;
            }
            let depth = energy * (1.2 + 2.4 * self.rng.next_f64());
            let mut mass = 0.0;
            for j in i.saturating_sub(2)..(i + 2).min(self.drift.width) {
                let jf = j as f64;
                if planted_spans
                    .iter()
                    .any(|&(bx, rad)| (jf - bx).abs() <= rad)
                {
                    continue;
                }
                let a = self.piles.on_box.take(j, depth);
                let b = self.piles.ground.take(j, depth);
                mass += a.max(b) + self.drift.cut(j, self.drift.depth[j] - depth, 0.6);
            }
            if mass > 0.0 {
                let vx_base = if flow_c > 0.0 {
                    80.0 * flow_c + wx + (self.rng.next_f64() - 0.5) * 140.0
                } else {
                    wind_sign * (95.0 + 130.0 * self.signed_wind.abs()) + wx
                };
                let vy_base = if flow_c > 0.0 {
                    -130.0 - 340.0 * flow_c + wy.min(0.0)
                } else {
                    -40.0 - 65.0 * self.rng.next_f64() + wy.min(0.0)
                };
                self.powder.push(LiftedPowder {
                    x: i as f64,
                    y: (y - 3.0).max(0.0),
                    vx: vx_base,
                    vy: vy_base,
                    mass,
                });
            }
        }
        if !self.wakes.is_empty() || self.flow.total_energy() > 0.0 || blizzard_saltation {
            let powder = &mut self.powder;
            let flow = &self.flow;
            let wakes = &self.wakes;
            let ref_w = self.ref_w;
            let wind_lift = if blizzard_saltation {
                self.signed_wind.abs() * 90.0
            } else {
                0.0
            };
            self.ledges.strip(|x, y, height| {
                if powder.len() >= 2048 {
                    return false;
                }
                let px = x as f64 * 4.0 + 2.0;
                let py = (y as f64 - height) * 4.0;
                let (wx, wy) = wakes.sample(px, py, ref_w);
                let fc = flow.flow.get(x / 2).copied().unwrap_or(0.0);
                let lift = fc * 300.0 - wy + wx.abs() * 0.35 + wind_lift;
                if lift < 65.0 {
                    return false;
                }
                powder.push(LiftedPowder {
                    x: px,
                    y: py,
                    vx: wind_sign * (70.0 + wind_lift) + wx,
                    vy: -lift.min(360.0),
                    mass: height * 4.0,
                });
                true
            });
        }
    }

    pub(super) fn step_powder(&mut self, dt: f64, air_x: f64) {
        let mut powder = std::mem::take(&mut self.powder);
        powder.retain_mut(|p| {
            let (wx, wy) = self.wakes.sample(p.x, p.y, self.ref_w);
            let (eddy, lift) = self.flow.air(p.x, p.y, self.sim_time_s);
            p.vx += (wx + air_x + eddy - p.vx) * 3.0 * dt;
            p.vy += (420.0 + (wy + lift - p.vy) * 1.6) * dt;
            let old_y = p.y;
            let next_x = p.x + p.vx * dt;
            if self.flow.is_divider(next_x, p.y) && !self.flow.is_divider(p.x, p.y) {
                p.vx *= -0.55;
            } else {
                p.x = next_x.rem_euclid(self.ref_w);
            }
            p.y += p.vy * dt;
            if p.y < -20.0 {
                return false;
            }
            if self
                .ledges
                .try_land((p.x / 4.0) as usize, old_y / 4.0, p.y / 4.0, 0.8)
            {
                return false;
            }
            let i = (p.x as usize).min(self.drift.width.saturating_sub(1));
            let h = visible_height(&self.drift, &self.hand.bank.depth, &self.piles.on_box, i);
            if p.vy > 0.0 && p.y >= self.ref_h - h {
                self.drift.heap(p.mass, p.x, 8.0 + p.mass.sqrt(), 1.0);
                return false;
            }
            true
        });
        self.powder = powder;
    }

    pub(super) fn step_flakes(&mut self, dt: f64, air_x: f64, v_mult: f64, storm_bias: f64) {
        let rw = self.ref_w;
        let rh = self.ref_h;
        let w_len = self.drift.width;
        let mut idx = 0;
        while idx < self.flakes.len() {
            let fl = self.flakes[idx];
            let draw_x =
                fl.x + (self.sim_time_s * (0.3 + fl.f * 0.04) + fl.f).sin() * (7.0 + fl.u * 12.0);
            let (wx, wy) = self.wakes.sample(draw_x, fl.y, rw);
            let (eddy, lift) = self.flow.air(draw_x, fl.y, self.sim_time_s);
            let resp = ((3.5 + fl.u * 2.5) * dt).min(1.0);
            let mut vx = fl.vx + (wx + eddy + air_x * (0.6 + fl.u) - fl.vx) * resp;
            let mut vy = fl.vy + (wy + lift + 30.0 * storm_bias - fl.vy) * resp;
            let mut x = (fl.x + vx * dt).rem_euclid(rw);
            if self.flow.is_divider(draw_x + vx * dt, fl.y) && !self.flow.is_divider(draw_x, fl.y) {
                vx *= -0.55;
                x = fl.x;
            }
            let old_y = fl.y;
            let mut y = (fl.y + ((15.0 + fl.u * 20.0) * v_mult + vy) * dt).max(-20.0);
            let col = (round_js(draw_x) as usize).min(w_len.saturating_sub(1));
            let px_col = ((draw_x + vx * dt) / 4.0).round();
            let landed_ledge = px_col >= 0.0
                && self
                    .ledges
                    .try_land(px_col as usize, old_y / 4.0 + 0.5, y / 4.0 + 0.5, fl.u);
            let ground_y = if w_len > 0 {
                rh - visible_height(&self.drift, &self.hand.bank.depth, &self.piles.on_box, col)
            } else {
                rh
            };
            if landed_ledge || y > rh || y > ground_y {
                if !landed_ledge
                    && self.severity != SnowSeverity::Off
                    && y > ground_y
                    && w_len > 0
                    && self.drift.depth[col] < 0.15 * rh
                {
                    self.drift.heap(10.0 + 10.0 * fl.u, draw_x, 9.0, 1.0);
                }
                if self.flakes.len() > self.target_flakes {
                    self.flakes.swap_remove(idx);
                    continue;
                }
                x = self.rng.next_f64() * rw;
                y = -4.0;
                vx = 0.0;
                vy = 0.0;
            }
            self.flakes[idx] = Flake {
                x,
                y,
                vx,
                vy,
                u: fl.u,
                f: fl.f,
            };
            idx += 1;
        }
    }

    pub(super) fn step_wisps(&mut self, dt: f64, w_len: usize) {
        let wdt = dt.min(0.05);
        if self.signed_wind.abs() > 0.05 && self.piles.on_box.max_depth > 28.0 && w_len > 0 {
            let rate = wdt
                * self.signed_wind.abs()
                * 18.0
                * smooth(-0.3, 1.0, (self.sim_time_s * 0.9).sin());
            if self.rng.next_f64() < rate {
                let pidx = self.piles.on_box.max_depth_col;
                let sign = if self.signed_wind < 0.0 { -1.0 } else { 1.0 };
                let wx = (pidx as f64 - sign * self.rng.next_f64() * 16.0)
                    .clamp(0.0, (w_len - 1) as f64);
                let wz = self.piles.on_box.depth[wx as usize] + 1.0;
                self.wisps.push(WindWisp {
                    x: wx,
                    z: wz,
                    vx: sign * (22.0 + self.rng.next_f64() * 36.0),
                    vz: 2.0 + self.rng.next_f64() * 12.0,
                    seconds_left: 0.6 + self.rng.next_f64() * 1.7,
                    seed: self.rng.next_f64(),
                });
            }
        }
        let mut wi = 0;
        while wi < self.wisps.len() {
            let mut w = self.wisps[wi];
            w.vz -= 13.0 * wdt;
            w.x += w.vx * wdt;
            w.z += w.vz * wdt;
            w.seconds_left -= wdt;
            if w.seconds_left > 0.0 {
                self.wisps[wi] = w;
                wi += 1;
            } else {
                self.wisps.swap_remove(wi);
            }
        }
    }

    pub(super) fn merge_profiles(&mut self) {
        let p = &mut self.piles.on_box;
        let g = &mut self.piles.ground;
        self.saved_profile.clear();
        for i in 0..p.width {
            self.saved_profile.push((p.depth[i], p.stage[i]));
            p.depth[i] = p.depth[i].max(g.depth[i]);
            p.cut_to[i] = p.cut_to[i].min(g.cut_to[i]);
            g.cut_to[i] = f64::INFINITY;
        }
        p.has_cuts |= g.has_cuts;
        g.has_cuts = false;
        p.recompute_max();
    }

    pub(super) fn split_profiles(&mut self) {
        let p = &mut self.piles.on_box;
        let g = &mut self.piles.ground;
        for (i, &(depth, stage)) in self.saved_profile.iter().enumerate() {
            let after = p.depth[i];
            p.depth[i] = depth;
            p.stage[i] = stage;
            if after < depth {
                p.lower(i, after);
            }
            if after < g.depth[i] {
                g.lower(i, after);
            }
        }
        p.recompute_max();
        g.recompute_max();
    }
}
