//! Natural sky, twilight, and ground inhabitants: daytime soaring gulls,
//! dusk fluttering bats, night bioluminescent fireflies near the ground,
//! stateful daytime hopping sparrows, and stateful evening/night chirping crickets.
use super::super::nws::Air;
use super::{hash, Scene};

pub(super) const CELL_FIREFLY: u8 = 3;
pub(super) const CELL_BAT: u8 = 4;
pub(super) const CELL_SPARROW: u8 = 5;
pub(super) const CELL_CRICKET: u8 = 11;

pub(super) const MAX_VISITORS: usize = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Species {
    #[default]
    None,
    Sparrow,
    Cricket,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Visitor {
    pub species: Species,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub dir: f32,
    pub airborne: bool,
    pub fled: bool,
    pub timer: u16,
    pub stay_ticks: u16,
    pub chirp_ticks: u8,
    pub peck_ticks: u8,
}

impl Scene {
    fn severe_weather(&self) -> bool {
        matches!(
            self.sky.air,
            Air::Blizzard | Air::Tornado | Air::Hurricane | Air::Tropical | Air::Ice
        )
    }

    fn sparrow_habitat(&self) -> bool {
        self.sky.daylight >= 0.50
            && self.sky.rain == 0.
            && self.sky.snow == 0
            && self.sky.wind.abs() < 0.6
            && matches!(self.sky.air, Air::Normal | Air::Haze)
    }

    fn cricket_habitat(&self) -> bool {
        self.sky.daylight < 0.45
            && self.sky.rain == 0.
            && self.sky.snow == 0
            && self.sky.wind.abs() < 0.55
            && matches!(self.sky.air, Air::Normal | Air::Fog | Air::Haze | Air::Heat)
    }

    fn cell_solid(mask: &[u8], cols: usize, rows: usize, dot_x: f32, dot_y: f32) -> bool {
        if dot_x < 0. || dot_y < 0. {
            return true;
        }
        let col = (dot_x as usize) / 2;
        let row = (dot_y as usize) / 4;
        if col >= cols || row >= rows {
            return true;
        }
        !mask.is_empty() && mask[row * cols + col] != 0
    }

    /// Find the resting dot_y right on top of a text ledge or the bottom floor at `dot_x`.
    fn support_y(&self, mask: &[u8], dot_x: f32, near_y: f32) -> Option<f32> {
        let (cols, rows) = (self.w / 2, self.h / 4);
        if cols == 0 || rows == 0 || dot_x < 2. || dot_x >= self.w as f32 - 2. {
            return None;
        }
        let col = (dot_x as usize) / 2;
        let start_row = ((near_y.max(0.) as usize) / 4).min(rows - 1);
        for r in start_row..rows {
            let blocked = !mask.is_empty() && mask[r * cols + col] != 0;
            if blocked {
                if r > 0 && (mask.is_empty() || mask[(r - 1) * cols + col] == 0) {
                    return Some((r * 4) as f32 - 1.0);
                }
                return None;
            }
        }
        if mask.is_empty() || mask[(rows - 1) * cols + col] == 0 {
            Some(self.h as f32 - 1.2)
        } else {
            None
        }
    }

    /// Apply a 2D proximity velocity impulse away from nearby typing without ever
    /// resetting or snapping any creature backward.
    pub(super) fn disturb_wildlife(&mut self, dot_x: f32, dot_y: f32) {
        for v in &mut self.visitors {
            if v.species == Species::None {
                continue;
            }
            let dx = v.x - dot_x;
            let dy = v.y - dot_y;
            // Weight vertical distance by Braille aspect so typing many rows above
            // the floor never startles creatures resting on the ground below.
            let dist2 = dx * dx + (dy * 1.35) * (dy * 1.35);
            if dist2 > 28.0 * 28.0 {
                continue;
            }
            let away = if dx >= 0. { 1.0 } else { -1.0 };
            v.dir = away;
            v.chirp_ticks = 0;
            v.peck_ticks = 0;
            match v.species {
                Species::Sparrow => {
                    v.fled = true;
                    v.airborne = true;
                    // Smoothly accelerate away & upward; never reset `(x, y)`.
                    v.vx = if away > 0. {
                        v.vx.max(0.55) + 0.12
                    } else {
                        v.vx.min(-0.55) - 0.12
                    }
                    .clamp(-1.35, 1.35);
                    v.vy = v.vy.min(-0.42) - 0.10;
                }
                Species::Cricket => {
                    // If on the ground, launch a crisp escape hop; if already mid-hop,
                    // preserve its smooth ballistic arc without snapping or resetting!
                    if !v.airborne {
                        v.airborne = true;
                        v.vx = away * 0.92;
                        v.vy = -1.05;
                        v.timer = 26;
                    } else if v.vx * away < 0.4 {
                        v.vx = (v.vx + away * 0.25).clamp(-1.2, 1.2);
                    }
                }
                Species::None => {}
            }
        }
    }

    pub(super) fn step_wildlife(&mut self, mask: &[u8]) {
        let (cols, rows) = (self.w / 2, self.h / 4);
        if !self.life || self.w < 40 || self.h < 32 || self.severe_weather() {
            self.visitors = [Visitor::default(); MAX_VISITORS];
            return;
        }
        let want_sparrow = self.sparrow_habitat();
        let want_cricket = self.cricket_habitat();

        // Slot 0: daytime sparrow; Slot 1: evening/night cricket.
        self.step_visitor_slot(0, Species::Sparrow, want_sparrow, mask, cols, rows);
        self.step_visitor_slot(1, Species::Cricket, want_cricket, mask, cols, rows);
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
            // Deterministic low-frequency arrival check using scene tick & seed.
            let check_period = if species == Species::Cricket { 90 } else { 120 };
            if !self.tick.is_multiple_of(check_period) {
                return;
            }
            let h = hash(self.seed ^ self.tick.wrapping_mul(0x45d9_f3b).wrapping_add(slot as u32 * 911));
            if (h & 3) != 0 {
                return;
            }
            let margin = 10.0;
            let span = (self.w as f32 - 2.0 * margin).max(4.0);
            let spawn_x = margin + ((h >> 4) & 1023) as f32 / 1023.0 * span;
            let prefer_y = if species == Species::Cricket {
                self.h as f32 * 0.72
            } else {
                self.h as f32 * 0.55
            };
            let Some(ground_y) = self.support_y(mask, spawn_x, prefer_y) else {
                return;
            };
            if Self::cell_solid(mask, cols, rows, spawn_x, ground_y) {
                return;
            }
            let dir = if ((h >> 16) & 1) == 0 { 1.0 } else { -1.0 };
            self.visitors[slot] = Visitor {
                species,
                x: spawn_x,
                y: ground_y,
                vx: 0.0,
                vy: 0.0,
                dir,
                airborne: false,
                fled: false,
                timer: 24 + ((h >> 18) & 31) as u16,
                stay_ticks: 720 + ((h >> 20) & 511) as u16,
                chirp_ticks: 0,
                peck_ticks: 0,
            };
            return;
        }

        if !habitat_ok {
            if species == Species::Sparrow {
                v.fled = true;
                v.airborne = true;
                v.vx = v.dir * 0.75;
                v.vy = v.vy.min(-0.35);
            } else {
                self.visitors[slot] = Visitor::default();
                return;
            }
        }

        if v.stay_ticks > 0 {
            v.stay_ticks -= 1;
        } else if species == Species::Sparrow && !v.fled {
            v.fled = true;
            v.airborne = true;
            v.vx = v.dir * 0.65;
            v.vy = -0.48;
        } else if species == Species::Cricket && !v.airborne {
            // Hop off toward nearest edge when visit concludes.
            v.dir = if v.x < self.w as f32 * 0.5 { -1.0 } else { 1.0 };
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

        // Verify current ground/ledge support still exists (e.g. if terminal scrolled!).
        match self.support_y(mask, v.x, v.y - 2.0) {
            Some(gy) if (gy - v.y).abs() <= 1.6 => v.y = gy,
            _ => {
                v.airborne = true;
                v.vy = 0.2;
                self.visitors[slot] = v;
                return;
            }
        }

        // If newly printed text appeared right on top of the resting creature, hop/fly clear.
        if Self::cell_solid(mask, cols, rows, v.x, v.y) {
            if species == Species::Sparrow {
                v.fled = true;
                v.airborne = true;
                v.vx = v.dir * 0.7;
                v.vy = -0.55;
            } else {
                v.airborne = true;
                v.vx = v.dir * 0.8;
                v.vy = -0.9;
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

        if v.timer > 0 {
            v.timer -= 1;
            self.visitors[slot] = v;
            return;
        }

        let r = hash(self.seed ^ self.tick.wrapping_mul(0x27d4_eb2d) ^ (slot as u32 * 0x9e37));
        match species {
            Species::Sparrow => {
                if (r & 3) == 0 {
                    // Gentle ground peck without hopping.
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
                    // Pause and emit a rhythmic three-pulse evening chirp!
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
            Species::None => {}
        }
        self.visitors[slot] = v;
    }

    pub(super) fn draw_wildlife(&mut self, mask: &[u8], t: f32) {
        if !self.life || self.w < 24 || self.h < 16 || self.severe_weather() {
            return;
        }

        // 1. Daytime soaring gulls in the upper sky.
        if self.sky.daylight >= 0.5
            && self.sky.cloud <= 0.9
            && self.sky.rain == 0.
            && self.sky.snow == 0
            && matches!(self.sky.air, Air::Normal | Air::Haze | Air::Heat | Air::Wind)
        {
            self.draw_gulls(t);
        }

        // 2. Dusk and dawn agile fluttering bats in the middle-upper sky.
        if (0.06..0.44).contains(&self.sky.daylight)
            && self.sky.rain == 0.
            && self.sky.snow == 0
            && !matches!(self.sky.air, Air::Cold)
        {
            self.draw_bats(t);
        }

        // 3. Warm dry night fireflies drifting lazily near the ground.
        if self.sky.daylight < 0.34
            && self.sky.rain == 0.
            && self.sky.snow == 0
            && self.sky.wind.abs() < 0.55
            && matches!(self.sky.air, Air::Normal | Air::Fog | Air::Haze | Air::Heat)
        {
            self.draw_fireflies(mask, t);
        }

        // 4. Stateful ground/ledge inhabitants (sparrows & crickets).
        self.draw_visitors(mask);
    }

    fn draw_gulls(&mut self, t: f32) {
        let (w, h) = (self.w as f32, self.h as f32);
        let count = (self.w * self.h / 5000).clamp(1, 9);
        let wind_drift = self.sky.wind * 3.5;
        for i in 0..count {
            let id = hash(self.seed.wrapping_add(i as u32));
            let phase = (id & 255) as f32 / 256.;
            let depth = ((id >> 8) & 255) as f32 / 255.;
            let height = ((id >> 16) & 255) as f32 / 255.;
            let span = if depth > 0.55 { 4 } else { 3 };
            let dir_right = id >> 31 == 0;
            let ground_speed = (8. + 8. * depth + if dir_right { wind_drift } else { -wind_drift })
                .clamp(3.5, 20.);
            let travel = (phase * (w + 10.) + t * ground_speed).rem_euclid(w + 10.) - 5.;
            let x = if dir_right { travel } else { w - travel };
            let cycle = t * (0.82 + phase * 0.4) + phase * 16.;
            let y = h * (0.09 + 0.38 * height + 0.048 * cycle.sin());
            let flap = (cycle * 9.).sin() * (cycle.cos() * 2.).clamp(0., 1.);
            let tone = (110. + depth * 65.) as u8;
            let (x, y) = (x.round() as i32, y.round() as i32);
            self.dot(x, y, tone);
            for side in [-1, 1] {
                for d in 1..=span {
                    let arch = if d == span { 1. } else { d.min(2) as f32 };
                    let lift = (arch + d as f32 * 0.72 * flap).round() as i32;
                    self.dot(x + side * d, y - lift, tone);
                }
            }
        }
    }

    fn draw_bats(&mut self, t: f32) {
        let (w, h) = (self.w as f32, self.h as f32);
        let count = (self.w * self.h / 7500).clamp(1, 3);
        for i in 0..count {
            let id = hash(self.seed ^ 0xba70_u32.wrapping_add(i as u32 * 97));
            let p0 = (id & 255) as f32 / 255.;
            let p1 = ((id >> 8) & 255) as f32 / 255.;
            let base_x = (p0 * w + t * (14. + 5. * p1)).rem_euclid(w + 8.) - 4.;
            let dart_x = 5.5 * (t * (3.1 + p0) + p1 * 9.).sin();
            let dart_y = 4.2 * (t * (4.3 + p1) + p0 * 7.).cos();
            let x = (base_x + dart_x).round() as i32;
            let y = (h * (0.16 + 0.30 * p1) + dart_y).round() as i32;
            let flap = (t * 26. + p0 * 12.).sin();
            let wing_y = if flap > 0.2 {
                -1
            } else if flap < -0.2 {
                1
            } else {
                0
            };
            self.dot_kind(x, y, 175, CELL_BAT);
            self.dot_kind(x - 1, y + wing_y, 165, CELL_BAT);
            self.dot_kind(x + 1, y + wing_y, 165, CELL_BAT);
            self.dot_kind(x - 2, y + wing_y * 2, 145, CELL_BAT);
            self.dot_kind(x + 2, y + wing_y * 2, 145, CELL_BAT);
        }
    }

    fn draw_fireflies(&mut self, mask: &[u8], t: f32) {
        let (w, h) = (self.w as f32, self.h as f32);
        let (cols, rows) = (self.w / 2, self.h / 4);
        let count = (self.w * self.h / 2600).clamp(2, 8);
        for i in 0..count {
            let id = hash(self.seed ^ 0xf12e_u32.wrapping_add(i as u32 * 331));
            let p0 = (id & 255) as f32 / 255.;
            let p1 = ((id >> 8) & 255) as f32 / 255.;
            let period = 3.4 + 2.2 * ((id >> 16) & 255) as f32 / 255.;
            let cycle = (t + p0 * period * 3.).rem_euclid(period);
            if cycle > 0.78 {
                continue;
            }
            let pulse = (cycle / 0.78 * std::f32::consts::PI).sin();
            let tone = (55. + 190. * pulse * pulse).clamp(0., 245.) as u8;
            if tone < 40 {
                continue;
            }
            let cx = (p0 * w + 11. * (t * 0.28 + p1 * 6.2).sin() + t * self.sky.wind * 3.)
                .rem_euclid(w);
            let cy = h * (0.62 + 0.33 * p1 + 0.03 * (t * 0.75 + p0 * 9.).cos());
            let (dx, dy) = (cx.round() as i32, cy.round() as i32);
            let (col, row) = ((dx as usize) / 2, (dy as usize) / 4);
            if col < cols && row < rows && (mask.is_empty() || mask[row * cols + col] == 0) {
                self.dot_kind(dx, dy, tone, CELL_FIREFLY);
            }
        }
    }

    fn draw_visitors(&mut self, mask: &[u8]) {
        let (cols, rows) = (self.w / 2, self.h / 4);
        let visitors = self.visitors;
        for v in visitors {
            if v.species == Species::None {
                continue;
            }
            let cx = v.x.round() as i32;
            let cy = v.y.round() as i32;
            if cx < 2 || cy < 2 || cx >= self.w as i32 - 2 || cy >= self.h as i32 {
                continue;
            }
            let (col, row) = (cx as usize / 2, cy as usize / 4);
            if col >= cols || row >= rows || (!mask.is_empty() && mask[row * cols + col] != 0) {
                continue;
            }
            let face = if v.dir >= 0. { 1 } else { -1 };
            match v.species {
                Species::Sparrow => {
                    self.dot_kind(cx, cy, 205, CELL_SPARROW);
                    if v.fled || v.airborne {
                        let wing = if (self.tick & 2) == 0 { -1 } else { 1 };
                        self.dot_kind(cx - face, cy + wing, 195, CELL_SPARROW);
                        self.dot_kind(cx + face, cy - 1, 225, CELL_SPARROW);
                    } else {
                        self.dot_kind(cx - face, cy - 1, 185, CELL_SPARROW);
                        if v.peck_ticks > 0 {
                            self.dot_kind(cx + face, cy, 220, CELL_SPARROW);
                        } else {
                            self.dot_kind(cx + face, cy - 1, 225, CELL_SPARROW);
                        }
                    }
                }
                Species::Cricket => {
                    // Compact 3-dot Braille cricket: abdomen, arched hind femur, antennae.
                    let wing_lift = if v.chirp_ticks > 0 && (v.chirp_ticks & 2) != 0 { 1 } else { 0 };
                    self.dot_kind(cx, cy, 195, CELL_CRICKET);
                    self.dot_kind(cx - face, cy - 1 - wing_lift, 175, CELL_CRICKET);
                    self.dot_kind(cx + face, cy, 210, CELL_CRICKET);
                    // Delicate expanding Braille acoustic arc above a chirping cricket!
                    if v.chirp_ticks > 0 {
                        let phase = 24_u8.saturating_sub(v.chirp_ticks);
                        let radius = 2 + (phase / 8) as i32;
                        let arc_y = cy - radius;
                        if arc_y >= 1 && !Self::cell_solid(mask, cols, rows, cx as f32, arc_y as f32) {
                            let tone = 165_u8.saturating_sub(phase * 4);
                            self.dot_kind(cx, arc_y, tone, CELL_CRICKET);
                            self.dot_kind(cx + face, arc_y + 1, tone.saturating_sub(25), CELL_CRICKET);
                        }
                    }
                }
                Species::None => {}
            }
        }
    }
}
