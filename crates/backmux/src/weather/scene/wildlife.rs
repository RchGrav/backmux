//! Natural sky, twilight, and ground inhabitants: daytime soaring gulls,
//! dusk fluttering bats, night bioluminescent fireflies near the ground,
//! and stateful ground/ledge visitors (`visitors.rs`).
use super::super::nws::Air;
#[cfg(test)]
pub(super) use super::visitors::Species;
pub(super) use super::visitors::{Visitor, MAX_VISITORS};
use super::{hash, Scene};

pub(super) const CELL_FIREFLY: u8 = 3;
pub(super) const CELL_BAT: u8 = 4;

impl Scene {
    pub(super) fn severe_weather(&self) -> bool {
        matches!(
            self.sky.air,
            Air::Blizzard | Air::Tornado | Air::Hurricane | Air::Tropical | Air::Ice
        )
    }

    pub(super) fn disturb_wildlife(&mut self, dot_x: f32, dot_y: f32) {
        self.disturb_visitors(dot_x, dot_y);
    }

    pub(super) fn step_wildlife(&mut self, mask: &[u8]) {
        if !self.life || self.w < 40 || self.h < 32 || self.severe_weather() {
            self.visitors = [Visitor::default(); MAX_VISITORS];
            return;
        }
        self.step_visitors(mask);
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

        // 4. Stateful ground & ledge inhabitants (sparrows, crickets, cardinals, owls, snails).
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
}

#[cfg(test)]
mod tests {
    use super::super::visitors::{CELL_CARDINAL, CELL_OWL, CELL_SNAIL};
    use super::super::{bm_scene_create, bm_scene_disturb};
    use super::*;

    #[test]
    fn sparrow_flies_under_text_overhang_when_rain_starts() {
        let mut s = unsafe { Box::from_raw(bm_scene_create(3, 29)) };
        s.sky.daylight = 1.0;
        s.size(160, 96);
        let (cols, rows) = (80, 24);
        let mut mask = vec![0_u8; cols * rows];
        // Text overhang roof on row 20, columns 32..46 (3 rows above the floor).
        mask[20 * cols + 32..20 * cols + 46].fill(1);

        for _ in 0..900 {
            s.advance(&mask, 1);
            if s.visitors[0].species == Species::Sparrow {
                break;
            }
        }
        assert_eq!(s.visitors[0].species, Species::Sparrow);
        // Move sparrow out into the open floor at col 10 before rain starts.
        s.visitors[0].x = 21.0;
        s.visitors[0].y = 94.8;
        s.visitors[0].sheltered = false;

        // Start rain: sparrow should fly smoothly under the text overhang!
        s.sky.rain = 0.45;
        for _ in 0..110 {
            s.advance(&mask, 1);
            if s.visitors[0].sheltered {
                break;
            }
        }
        assert!(s.visitors[0].sheltered, "sparrow should shelter under text roof");
        let col = (s.visitors[0].x as usize) / 2;
        assert!((32..46).contains(&col), "sheltered col {col} outside roof 32..46");
        assert!(s.has_overhead_roof(&mask, s.visitors[0].x, s.visitors[0].y));
    }

    #[test]
    fn cardinal_owl_and_snail_inhabit_matching_weather_and_respect_keypresses() {
        let (cols, rows) = (80, 24);
        let mut mask = vec![0_u8; cols * rows];
        mask[8 * cols + 15..8 * cols + 55].fill(1);

        // 1. Winter cardinal in snowy daytime.
        let mut winter = unsafe { Box::from_raw(bm_scene_create(3, 41)) };
        winter.sky.daylight = 0.85;
        winter.sky.snow = 1;
        winter.size(160, 96);
        let mut saw_cardinal = false;
        for _ in 0..960 {
            winter.advance(&mask, 1);
            if winter.cells.iter().any(|c| c.kind == CELL_CARDINAL) {
                saw_cardinal = true;
                break;
            }
        }
        assert!(saw_cardinal, "expected winter cardinal on snowy ledges");

        // 2. Quiet night owl perched on elevated text ledge at night.
        let mut night = unsafe { Box::from_raw(bm_scene_create(3, 53)) };
        night.sky.daylight = 0.0;
        night.sky.cloud = 0.1;
        night.size(160, 96);
        let mut saw_owl = false;
        for _ in 0..960 {
            night.advance(&mask, 1);
            if night.visitors[2].species == Species::Owl
                && night.cells.iter().any(|c| c.kind == CELL_OWL)
            {
                saw_owl = true;
                break;
            }
        }
        assert!(saw_owl, "expected night owl on elevated ledge");

        // 3. Damp-ledge snail glides in fog and retracts into shell without backward reset on disturb.
        let mut fog = unsafe { Box::from_raw(bm_scene_create(4, 67)) };
        fog.sky.daylight = 0.6;
        fog.sky.air = Air::Fog;
        fog.size(160, 96);
        for _ in 0..1080 {
            fog.advance(&mask, 1);
            if fog.visitors[3].species == Species::Snail {
                break;
            }
        }
        assert_eq!(fog.visitors[3].species, Species::Snail);
        assert!(fog.cells.iter().any(|c| c.kind == CELL_SNAIL));
        let x_before = fog.visitors[3].x;
        let row = (fog.visitors[3].y as i32) / 4;
        let col = (x_before as i32) / 2;
        bm_scene_disturb(&mut fog, row, (col - 1).max(0));
        fog.advance(&mask, 1);
        assert!(fog.visitors[3].chirp_ticks > 0, "snail should retract into shell");
        assert!((fog.visitors[3].x - x_before).abs() < 0.01, "snail must not snap");
    }
}
