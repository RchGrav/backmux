//! Per-tick state transitions and proximity disturbance handling for stateful
//! ground and ledge visitors (`visitors.rs`).
use super::visitors::{Species, Visitor};
use super::{hash, Scene};

impl Scene {
    pub(super) fn disturb_visitors(&mut self, dot_x: f32, dot_y: f32) {
        for v in &mut self.visitors {
            if v.species == Species::None {
                continue;
            }
            let dx = v.x - dot_x;
            let dy = v.y - dot_y;
            let dist2 = dx * dx + (dy * 1.35) * (dy * 1.35);
            if dist2 > 28.0 * 28.0 {
                continue;
            }
            let away = if dx >= 0. { 1.0 } else { -1.0 };
            v.dir = away;
            v.chirp_ticks = 0;
            v.peck_ticks = 0;
            v.sheltered = false;
            v.seeking_shelter = false;
            match v.species {
                Species::Sparrow | Species::Cardinal | Species::Owl => {
                    v.fled = true;
                    v.airborne = true;
                    let boost = if v.species == Species::Owl { 0.46 } else { 0.55 };
                    v.vx = if away > 0. {
                        v.vx.max(boost) + 0.12
                    } else {
                        v.vx.min(-boost) - 0.12
                    }
                    .clamp(-1.35, 1.35);
                    v.vy = v.vy.min(-0.40) - 0.10;
                }
                Species::Cricket => {
                    if !v.airborne {
                        v.airborne = true;
                        v.vx = away * 0.92;
                        v.vy = -1.05;
                        v.timer = 26;
                    } else if v.vx * away < 0.4 {
                        v.vx = (v.vx + away * 0.25).clamp(-1.2, 1.2);
                    }
                }
                Species::Snail => {
                    // Retract shyly into coiled shell without snapping position!
                    v.chirp_ticks = 72;
                    v.vx = 0.0;
                }
                Species::None => {}
            }
        }
    }

    pub(super) fn step_visitors(&mut self, mask: &[u8]) {
        let (cols, rows) = (self.w / 2, self.h / 4);
        let sparrow_fair = self.sparrow_fair();
        let sparrow_rain = self.sparrow_rain_shelter();
        self.step_sparrow_slot(0, sparrow_fair, sparrow_rain, mask, cols, rows);
        self.step_visitor_slot(1, Species::Cricket, self.cricket_habitat(), mask, cols, rows);

        // Slot 2 is shared between daytime winter cardinal and calm-night perched owl.
        let slot2_cur = self.visitors[2].species;
        if slot2_cur == Species::Owl || (slot2_cur == Species::None && self.owl_habitat()) {
            self.step_visitor_slot(2, Species::Owl, self.owl_habitat(), mask, cols, rows);
        } else {
            self.step_visitor_slot(2, Species::Cardinal, self.cardinal_habitat(), mask, cols, rows);
        }

        // Slot 3: post-rain / mist / overcast damp-ledge snail.
        self.step_visitor_slot(3, Species::Snail, self.snail_habitat(), mask, cols, rows);
    }

    fn step_sparrow_slot(
        &mut self,
        slot: usize,
        fair_ok: bool,
        rain_ok: bool,
        mask: &[u8],
        cols: usize,
        rows: usize,
    ) {
        let mut v = self.visitors[slot];
        if v.species == Species::None {
            if !fair_ok && !rain_ok {
                return;
            }
            if !self.tick.is_multiple_of(120) {
                return;
            }
            let h = hash(self.seed ^ self.tick.wrapping_mul(0x045d_9f3b));
            if (h & 3) != 0 {
                return;
            }
            let margin = 10.0;
            let span = (self.w as f32 - 2.0 * margin).max(4.0);
            let pref_x = margin + ((h >> 4) & 1023) as f32 / 1023.0 * span;
            let (spawn_x, spawn_y, sheltered) = if rain_ok && !fair_ok {
                let Some((sx, sy)) = self.find_rain_shelter(mask, pref_x) else {
                    return;
                };
                (sx, sy, true)
            } else {
                let Some(gy) = self.support_y(mask, pref_x, self.h as f32 * 0.55) else {
                    return;
                };
                if Self::cell_solid(mask, cols, rows, pref_x, gy) {
                    return;
                }
                (pref_x, gy, false)
            };
            self.visitors[slot] = Visitor {
                species: Species::Sparrow,
                x: spawn_x,
                y: spawn_y,
                dir: if ((h >> 16) & 1) == 0 { 1.0 } else { -1.0 },
                sheltered,
                timer: 24 + ((h >> 18) & 31) as u16,
                stay_ticks: 720 + ((h >> 20) & 511) as u16,
                ..Visitor::default()
            };
            return;
        }

        // Active rain transition: fly under the nearest overhanging text roof!
        if rain_ok && !fair_ok && !v.fled {
            if v.sheltered {
                if !self.has_overhead_roof(mask, v.x, v.y)
                    || Self::cell_solid(mask, cols, rows, v.x, v.y)
                {
                    v.sheltered = false;
                } else {
                    if v.peck_ticks > 0 {
                        v.peck_ticks -= 1;
                    } else if v.timer > 0 {
                        v.timer -= 1;
                    } else {
                        v.peck_ticks = 10;
                        v.timer = 65;
                    }
                    self.visitors[slot] = v;
                    return;
                }
            }
            if !v.seeking_shelter {
                if let Some((sx, sy)) = self.find_rain_shelter(mask, v.x) {
                    v.seeking_shelter = true;
                    v.airborne = true;
                    v.target_x = sx;
                    v.target_y = sy;
                    v.dir = if sx >= v.x { 1.0 } else { -1.0 };
                } else {
                    v.fled = true;
                    v.airborne = true;
                    v.vx = v.dir * 0.75;
                    v.vy = -0.45;
                }
            }
            if v.seeking_shelter {
                let dx = v.target_x - v.x;
                let dy = v.target_y - v.y;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist <= 1.2 {
                    v.x = v.target_x;
                    v.y = v.target_y;
                    v.vx = 0.0;
                    v.vy = 0.0;
                    v.airborne = false;
                    v.seeking_shelter = false;
                    v.sheltered = true;
                    v.timer = 45;
                } else {
                    let speed = 0.85_f32.min(dist);
                    v.vx = dx / dist * speed;
                    v.vy = dy / dist * speed;
                    v.x += v.vx;
                    v.y += v.vy;
                    v.dir = if v.vx >= 0.0 { 1.0 } else { -1.0 };
                }
                self.visitors[slot] = v;
                return;
            }
        } else if fair_ok {
            v.sheltered = false;
            v.seeking_shelter = false;
        }

        self.visitors[slot] = v;
        self.step_visitor_slot(slot, Species::Sparrow, fair_ok || rain_ok, mask, cols, rows);
    }

    fn step_visitor_slot(
        &mut self,
        slot: usize,
        species: Species,
        habitat_ok: bool,
        mask: &[u8],
        cols: usize,
        rows: usize,
    ) {
        let mut v = self.visitors[slot];
        if v.species == Species::None {
            if !habitat_ok {
                return;
            }
            let check_period = match species {
                Species::Cricket => 90,
                Species::Snail => 135,
                _ => 120,
            };
            if !self.tick.is_multiple_of(check_period) {
                return;
            }
            let h = hash(self.seed ^ self.tick.wrapping_mul(0x045d_9f3b).wrapping_add(slot as u32 * 911));
            if (h & 3) != 0 {
                return;
            }
            let (spawn_x, ground_y) = if species == Species::Owl {
                let Some(perch) = self.find_elevated_perch(mask, h >> 4) else {
                    return;
                };
                perch
            } else {
                let margin = 10.0;
                let span = (self.w as f32 - 2.0 * margin).max(4.0);
                let sx = margin + ((h >> 4) & 1023) as f32 / 1023.0 * span;
                let pref_y = if species == Species::Cricket {
                    self.h as f32 * 0.72
                } else {
                    self.h as f32 * 0.52
                };
                let Some(gy) = self.support_y(mask, sx, pref_y) else {
                    return;
                };
                if Self::cell_solid(mask, cols, rows, sx, gy) {
                    return;
                }
                (sx, gy)
            };
            self.visitors[slot] = Visitor {
                species,
                x: spawn_x,
                y: ground_y,
                dir: if ((h >> 16) & 1) == 0 { 1.0 } else { -1.0 },
                timer: 24 + ((h >> 18) & 31) as u16,
                stay_ticks: 720 + ((h >> 20) & 511) as u16,
                ..Visitor::default()
            };
            return;
        }

        if !habitat_ok {
            if matches!(species, Species::Sparrow | Species::Cardinal | Species::Owl) {
                v.fled = true;
                v.airborne = true;
                v.vx = v.dir * 0.72;
                v.vy = v.vy.min(-0.35);
            } else {
                self.visitors[slot] = Visitor::default();
                return;
            }
        }

        if v.stay_ticks > 0 {
            v.stay_ticks -= 1;
        } else if matches!(species, Species::Sparrow | Species::Cardinal | Species::Owl) && !v.fled {
            v.fled = true;
            v.airborne = true;
            v.vx = v.dir * 0.62;
            v.vy = -0.45;
        } else if species == Species::Cricket && !v.airborne {
            v.dir = if v.x < self.w as f32 * 0.5 { -1.0 } else { 1.0 };
        } else if species == Species::Snail {
            self.visitors[slot] = Visitor::default();
            return;
        }

        if v.fled {
            v.x += v.vx;
            v.y += v.vy;
            v.vy = (v.vy - 0.018).max(-1.25);
            if v.x < 2.0 || v.x >= self.w as f32 - 2.0 || v.y < 2.0 || v.y >= self.h as f32 {
                self.visitors[slot] = Visitor::default();
            } else {
                self.visitors[slot] = v;
            }
            return;
        }

        if v.airborne {
            v.x += v.vx;
            v.y += v.vy;
            v.vy = (v.vy + 0.095).min(1.8);
            if v.x < 2.0 || v.x >= self.w as f32 - 2.0 || v.y >= self.h as f32 + 2.0 {
                self.visitors[slot] = Visitor::default();
                return;
            }
            if v.vy >= 0.0 {
                if let Some(gy) = self.support_y(mask, v.x, v.y - 1.5) {
                    if v.y >= gy {
                        v.y = gy;
                        v.vx = 0.0;
                        v.vy = 0.0;
                        v.airborne = false;
                    }
                }
            }
            self.visitors[slot] = v;
            return;
        }

        match self.support_y(mask, v.x, v.y - 2.0) {
            Some(gy) if (gy - v.y).abs() <= 1.6 => v.y = gy,
            _ => {
                if species == Species::Snail {
                    self.visitors[slot] = Visitor::default();
                } else {
                    v.airborne = true;
                    v.vy = 0.2;
                    self.visitors[slot] = v;
                }
                return;
            }
        }

        if Self::cell_solid(mask, cols, rows, v.x, v.y) {
            if matches!(species, Species::Sparrow | Species::Cardinal | Species::Owl) {
                v.fled = true;
                v.airborne = true;
                v.vx = v.dir * 0.7;
                v.vy = -0.55;
            } else if species == Species::Cricket {
                v.airborne = true;
                v.vx = v.dir * 0.8;
                v.vy = -0.9;
            } else {
                self.visitors[slot] = Visitor::default();
                return;
            }
            self.visitors[slot] = v;
            return;
        }

        if v.chirp_ticks > 0 {
            v.chirp_ticks -= 1;
        }
        if v.peck_ticks > 0 {
            v.peck_ticks -= 1;
        }

        if species == Species::Snail {
            if v.chirp_ticks == 0 {
                let nx = v.x + v.dir * 0.032;
                let keep_on_ledge = nx >= 4.0
                    && nx <= self.w as f32 - 5.0
                    && !Self::cell_solid(mask, cols, rows, nx, v.y)
                    && self
                        .support_y(mask, nx, v.y - 1.5)
                        .is_some_and(|gy| (gy - v.y).abs() <= 0.8);
                if keep_on_ledge {
                    v.x = nx;
                } else {
                    v.dir = -v.dir;
                }
            }
            self.visitors[slot] = v;
            return;
        }

        if v.timer > 0 {
            v.timer -= 1;
            self.visitors[slot] = v;
            return;
        }

        let r = hash(self.seed ^ self.tick.wrapping_mul(0x27d4_eb2d) ^ (slot as u32 * 0x9e37));
        match species {
            Species::Sparrow | Species::Cardinal => {
                if (r & 3) == 0 {
                    v.peck_ticks = 14;
                    v.timer = 26 + ((r >> 4) & 31) as u16;
                } else {
                    if v.x < 10.0 {
                        v.dir = 1.0;
                    } else if v.x > self.w as f32 - 11.0 {
                        v.dir = -1.0;
                    } else if ((r >> 10) & 7) == 0 {
                        v.dir = -v.dir;
                    }
                    v.airborne = true;
                    v.vx = v.dir * 0.34;
                    v.vy = -0.62;
                    v.timer = 32 + ((r >> 5) & 31) as u16;
                }
            }
            Species::Cricket => {
                if v.stay_ticks > 0 && (r & 3) != 0 {
                    v.chirp_ticks = 24;
                    v.timer = 44 + ((r >> 4) & 63) as u16;
                } else {
                    if v.stay_ticks > 0 {
                        if v.x < 10.0 {
                            v.dir = 1.0;
                        } else if v.x > self.w as f32 - 11.0 {
                            v.dir = -1.0;
                        } else if ((r >> 10) & 3) == 0 {
                            v.dir = -v.dir;
                        }
                    }
                    v.airborne = true;
                    v.vx = v.dir * 0.56;
                    v.vy = -0.86;
                    v.timer = 52 + ((r >> 6) & 63) as u16;
                }
            }
            Species::Owl => {
                v.peck_ticks = 8;
                if ((r >> 8) & 3) == 0 {
                    v.dir = -v.dir;
                }
                v.timer = 75 + ((r >> 4) & 63) as u16;
            }
            Species::Snail | Species::None => {}
        }
        self.visitors[slot] = v;
    }
}
