//! Natural sky, twilight, and ground inhabitants: daytime soaring gulls,
//! dusk fluttering bats, night bioluminescent fireflies near the ground,
//! and daytime ground/ledge hopping sparrows.
use super::super::nws::Air;
use super::{hash, Scene};

pub(super) const CELL_FIREFLY: u8 = 3;
pub(super) const CELL_BAT: u8 = 4;
pub(super) const CELL_SPARROW: u8 = 5;
const PORT: u8 = 11;
const STARBOARD: u8 = 12;

impl Scene {
    pub(super) fn draw_wildlife(&mut self, mask: &[u8], t: f32) {
        if !self.life || self.sky.thunder != 0 || self.w < 24 || self.h < 16 {
            return;
        }
        // Extreme storms shelter all aerial and ground wildlife.
        if matches!(
            self.sky.air,
            Air::Blizzard | Air::Tornado | Air::Hurricane | Air::Tropical | Air::Ice
        ) {
            return;
        }

        if self.kind == super::SUN
            && self.sky.daylight < 0.08
            && self.sky.cloud < 0.25
            && self.sky.air == Air::Normal
            && self.sky.wind.abs() < 0.55
            && self.sky.rain == 0.
            && self.sky.snow == 0
        {
            // A single high crossing every two minutes. No fuselage or trail.
            let x = ((t - 18.).rem_euclid(120.) * 14.) as i32;
            let y = (self.h / 8) as i32;
            if x < self.w as i32 {
                self.dot_kind(x, y - 2, 190, PORT);
                self.dot_kind(x, y + 2, 190, STARBOARD);
            }
        }

        if self.sky.daylight >= 0.5
            && self.sky.cloud <= 0.9
            && self.sky.rain == 0.
            && self.sky.snow == 0
            && matches!(
                self.sky.air,
                Air::Normal | Air::Haze | Air::Heat | Air::Wind
            )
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

        // 3. Warm dry night fireflies drifting lazily near the ground!
        if self.sky.daylight < 0.34
            && self.sky.rain == 0.
            && self.sky.snow == 0
            && self.sky.wind.abs() < 0.55
            && matches!(self.sky.air, Air::Normal | Air::Fog | Air::Haze | Air::Heat)
        {
            self.draw_fireflies(mask, t);
        }

        // 4. Daytime ground and ledge hopping sparrows in calm dry weather.
        if self.sky.daylight >= 0.55
            && self.sky.rain == 0.
            && self.sky.snow == 0
            && self.sky.wind.abs() < 0.6
            && matches!(self.sky.air, Air::Normal | Air::Haze)
        {
            self.draw_sparrows(mask, t);
        }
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
            // Agile darting figure-eight foraging loops in the twilight sky.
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
            // Biological flash envelope: warm 0.78 s glow, dark rest between flashes.
            if cycle > 0.78 {
                continue;
            }
            let pulse = (cycle / 0.78 * std::f32::consts::PI).sin();
            let tone = (55. + 190. * pulse * pulse).clamp(0., 245.) as u8;
            if tone < 40 {
                continue;
            }
            // Hover in the lower 38% of the screen near the ground and meadow/waterline.
            let cx =
                (p0 * w + 11. * (t * 0.28 + p1 * 6.2).sin() + t * self.sky.wind * 3.).rem_euclid(w);
            let cy = h * (0.62 + 0.33 * p1 + 0.03 * (t * 0.75 + p0 * 9.).cos());
            let (dx, dy) = (cx.round() as i32, cy.round() as i32);
            let (col, row) = ((dx as usize) / 2, (dy as usize) / 4);
            if col < cols && row < rows && (mask.is_empty() || mask[row * cols + col] == 0) {
                self.dot_kind(dx, dy, tone, CELL_FIREFLY);
            }
        }
    }

    fn draw_sparrows(&mut self, mask: &[u8], t: f32) {
        let (cols, rows) = (self.w / 2, self.h / 4);
        if cols < 20 || rows < 8 {
            return;
        }
        // Occasional ground visitor: present for ~18s, absent for ~14s so it feels natural.
        let epoch = (t / 32.0).floor() as u32;
        let local_t = t - epoch as f32 * 32.0;
        if local_t > 18.5 {
            return;
        }
        let id = hash(self.seed ^ 0x59a2_u32.wrapping_add(epoch * 173));
        let home_x = 8. + ((id & 1023) as f32 / 1023.) * (self.w as f32 - 16.);
        let hop_idx = (local_t * 1.15).floor();
        let hop_frac = (local_t * 1.15) - hop_idx;
        let dir = if (id >> 12) & 1 == 0 { 1. } else { -1. };

        // Pause most beats to peck; hop every third beat along the ground!
        let hopping = (hop_idx as i32 % 3) == 1 && hop_frac < 0.55;
        let completed_hops = ((hop_idx as i32 + 1) / 3) as f32;
        let hop_prog = if hopping { hop_frac / 0.55 } else { 0. };
        let mut bx =
            (home_x + dir * (completed_hops + hop_prog) * 3.0).clamp(4., self.w as f32 - 5.);
        let mut by = self.h as f32
            - 1.2
            - if hopping {
                2.4 * (hop_prog * std::f32::consts::PI).sin()
            } else {
                0.
            };

        // Flutter upward into the sky if a keystroke recently disturbed nearby!
        if self.disturb_tick > 0 && self.tick >= self.disturb_tick {
            let dt = (self.tick - self.disturb_tick) as f32 * 0.016;
            let dist_x = (bx - self.disturb_x as f32).abs();
            if dt < 2.2 && dist_x < 36. {
                let away = if bx >= self.disturb_x as f32 { 1. } else { -1. };
                bx += away * dt * 22.;
                by -= dt * dt * 28. + dt * 12.;
            }
        }

        let (cx, cy) = (bx.round() as i32, by.round() as i32);
        if cx < 2 || cy < 2 || cx >= self.w as i32 - 2 || cy >= self.h as i32 {
            return;
        }
        let (col, row) = (cx as usize / 2, cy as usize / 4);
        if !mask.is_empty() && mask[row * cols + col] != 0 {
            return;
        }

        let face = if dir >= 0. { 1 } else { -1 };
        let pecking = !hopping && hop_frac > 0.65 && (hop_idx as i32 % 2 == 0);
        // Body + tail + head/beak (4 Braille dots, tone < 250).
        self.dot_kind(cx, cy, 205, CELL_SPARROW);
        self.dot_kind(cx - face, cy - 1, 185, CELL_SPARROW);
        if pecking {
            self.dot_kind(cx + face, cy, 220, CELL_SPARROW);
        } else {
            self.dot_kind(cx + face, cy - 1, 225, CELL_SPARROW);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{bm_scene_create, SUN};
    use super::*;

    #[test]
    fn navigation_lights_only_cross_clear_night_skies() {
        let mut s = unsafe { Box::from_raw(bm_scene_create(SUN, 42)) };
        s.size(160, 96);
        s.sky.daylight = 0.;
        let mut lights = |air, t, life| {
            s.sky.air = air;
            s.life = life;
            s.cells.fill(Default::default());
            s.draw_wildlife(&[], t);
            s.cells
                .iter()
                .enumerate()
                .filter(|(_, c)| matches!(c.kind, PORT | STARBOARD))
                .map(|(i, _)| i)
                .collect::<Vec<_>>()
        };
        let start = lights(Air::Normal, 19., true);
        assert_eq!(start.len(), 2);
        assert_eq!(lights(Air::Normal, 20., true)[0], start[0] + 7);
        assert!(lights(Air::Fog, 20., true).is_empty());
        assert!(lights(Air::Normal, 20., false).is_empty());
        assert!(lights(Air::Normal, 50., true).is_empty());
    }
}
