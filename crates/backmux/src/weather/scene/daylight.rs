//! Solar beams, twilight horizon glow, astronomical lunar phase rendering,
//! star catalog projection, and rare night meteors.
use super::Scene;

pub(super) const CELL_MOON: u8 = 1;
pub(super) const CELL_METEOR: u8 = 2;
pub(super) const TINT_SKY: u8 = 0;
pub(super) const TINT_TWILIGHT: u8 = 1;

impl Scene {
    pub(super) fn sky_light(&mut self, t: f32) {
        let (w, h) = (self.w / 2, self.h / 4);
        if w == 0 || h == 0 {
            return;
        }
        let sky = self.sky;
        let a = sky.arc * std::f32::consts::PI;
        let (sx, sy) = (0.5 + 0.88 * a.cos(), 0.92 - 1.34 * a.sin());
        let clear = 1. - sky.cloud;

        // Golden-hour / twilight warmth peaks near dawn (arc ~ 0) and dusk (arc ~ 1).
        let edge_sun = (1. - (sky.arc * (1. - sky.arc) * 14.).min(1.)) * sky.daylight;
        let twilight = ((1. - (2. * sky.daylight - 1.).abs()) * 0.85).max(edge_sun * 0.75) * clear;

        for y in 0..h {
            let v = (y as f32 + 0.5) / h as f32;
            let dy = v - sy;
            for x in 0..w {
                let u = (x as f32 + 0.5) / w as f32;
                let dx = u - sx;
                let i = y * w + x;
                let mut light = 0.;
                let mut tint = TINT_SKY;

                if sky.daylight > 0. && clear > 0. {
                    let radius = (dx * dx + dy * dy).sqrt().max(0.01);
                    let side = (dx * a.sin() + dy * a.cos()) / radius;
                    let ray = (side * 38. + t * 0.19 + 0.9 * (side * 9. - t * 0.1).cos())
                        .sin()
                        .max(0.)
                        .powi(4);
                    light += sky.daylight
                        * clear
                        * (110. + 125. * ray)
                        * (1.15 - radius * 0.68).max(0.).powi(2);
                }
                if sky.daylight < 1. {
                    light += (1. - sky.daylight) * 68. * (1. - v).powi(2);
                }
                // Warm horizon band near the lower sky at dawn and dusk.
                if twilight > 0.12 && v > 0.52 {
                    let band = ((v - 0.52) / 0.48).powi(2) * twilight;
                    let horiz_x = 1. - ((u - sx.clamp(0., 1.)).abs() * 0.85).min(0.75);
                    let glow = band * horiz_x * 95.;
                    if glow > 12. {
                        tint = TINT_TWILIGHT;
                        light = (light + glow * 0.45).min(250.);
                    }
                }
                self.cells[i].light = light.min(255.) as u8;
                self.cells[i].tint = tint;
            }
        }
        if sky.daylight < 1.
            && sky.rain == 0.
            && sky.snow == 0
            && sky.thunder == 0
            && matches!(
                sky.air,
                super::super::nws::Air::Normal
                    | super::super::nws::Air::Cold
                    | super::super::nws::Air::Wind
            )
        {
            self.stars(t);
            if sky.daylight < 0.42 && sky.cloud < 0.85 && h >= 10 && w >= 24 {
                self.moon();
            }
            if sky.daylight < 0.12 && sky.cloud < 0.30 && h >= 12 && w >= 30 {
                self.meteor(t);
            }
        }
    }

    pub(super) fn stars(&mut self, t: f32) {
        let (sl, cl) = self.sky.latitude.sin_cos();
        for &(ra, dec, mag) in super::catalog::STARS {
            let (sh, ch) = (self.sky.sidereal - (ra as f32 * 0.01).to_radians()).sin_cos();
            let (sd, cd) = (dec as f32 * 0.01).to_radians().sin_cos();
            let up = sl * sd + cl * cd * ch;
            if up <= 0. {
                continue;
            }
            let az = (-cd * sh).atan2(cl * sd - sl * cd * ch);
            let x = (0.5 + az / std::f32::consts::TAU).rem_euclid(1.) * self.w as f32;
            let y = up.min(1.).acos() / std::f32::consts::PI * self.h as f32;
            let pulse = 0.75 + 0.25 * (t * 1.1 + ra as f32 * 0.01).sin();
            let tone = (220. - mag as f32 * 0.36).min(250.) * pulse * (1. - self.sky.daylight);
            if tone >= 1. {
                self.dot(x as i32, y as i32, tone as u8);
            }
        }
    }

    /// Render the Moon in Braille dots carved by its real synodic terminator
    /// (`0` = new moon, `0.25` = first quarter, `0.5` = full moon).
    fn moon(&mut self) {
        let phase = self.sky.moon.rem_euclid(1.);
        // Illumination fraction: 0 at new moon, 1 at full moon.
        let illum = 0.5 * (1. - (phase * std::f32::consts::TAU).cos());
        if illum < 0.04 {
            return;
        }
        let night = ((0.42 - self.sky.daylight) / 0.42).clamp(0., 1.);
        let clear = (1. - self.sky.cloud * 0.9).clamp(0., 1.);
        let brightness = (140. + 115. * illum) * night * clear;
        if brightness < 24. {
            return;
        }
        // Position along the upper sky using sidereal time + lunar elongation.
        let lunar_az = (self.sky.sidereal / std::f32::consts::TAU + phase + 0.35).rem_euclid(1.);
        let cx = (0.12 + 0.76 * lunar_az) * self.w as f32;
        let arch = (lunar_az * std::f32::consts::PI).sin();
        let cy = (0.26 - 0.14 * arch) * self.h as f32;

        // Braille dots are ~1:1 in aspect (`2` across by `4` down in a `1:2` cell).
        let r = 2.6_f32;
        let waxing = phase < 0.5;
        let terminator = (phase * std::f32::consts::TAU).cos(); // +1 new, -1 full

        for dy in -3..=3 {
            for dx in -3..=3 {
                let ny = dy as f32 / r;
                let nx = dx as f32 / r;
                let d2 = nx * nx + ny * ny;
                if d2 > 1.05 {
                    continue;
                }
                let x_edge = (1. - ny * ny).max(0.).sqrt();
                let term_x = terminator * x_edge;
                let lit = if waxing { nx >= term_x } else { nx <= -term_x };
                if lit {
                    self.dot_kind(
                        cx.round() as i32 + dx,
                        cy.round() as i32 + dy,
                        brightness as u8,
                        CELL_MOON,
                    );
                }
            }
        }
    }

    /// Brief, rare shooting star streaking across the upper clear night sky.
    fn meteor(&mut self, t: f32) {
        if t < 4.0 {
            return;
        }
        // One possible meteor window every 29 seconds; active for only 0.55 seconds.
        let window = (t / 29.0).floor() as u32;
        let local = t - window as f32 * 29.0;
        if !(7.0..7.55).contains(&local) {
            return;
        }
        let h = super::hash(self.seed ^ window.wrapping_mul(0x9e37_79b9));
        if (h & 3) == 0 {
            return;
        }
        let progress = (local - 7.0) / 0.55;
        let start_x = (0.18 + ((h >> 4) & 255) as f32 / 255. * 0.64) * self.w as f32;
        let start_y = (0.06 + ((h >> 12) & 255) as f32 / 255. * 0.16) * self.h as f32;
        let dir = if (h >> 20) & 1 == 0 { 1. } else { -1. };
        let vx = dir * 34.0;
        let vy = 15.0;
        let head_x = start_x + vx * progress;
        let head_y = start_y + vy * progress;
        let fade = (1. - (2. * progress - 1.).abs()).clamp(0., 1.);
        for tail in 0..5 {
            let u = tail as f32 * 0.032;
            let px = head_x - vx * u;
            let py = head_y - vy * u;
            let tone = ((245. - tail as f32 * 38.) * fade) as u8;
            if tone > 20 {
                self.dot_kind(px.round() as i32, py.round() as i32, tone, CELL_METEOR);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::weather::scene::{bm_scene_create, SUN};
    #[test]
    fn rays_cross_the_screen_and_stars_twinkle_in_place() {
        let mut s = unsafe { Box::from_raw(bm_scene_create(SUN, 42)) };
        s.size(200, 120);
        for arc in [0., 0.5, 1.] {
            s.sky.arc = arc;
            s.advance(&[], 1);
            let area = |x: usize, y: usize| {
                s.cells
                    .chunks(100)
                    .skip(y)
                    .take(6)
                    .flat_map(|row| &row[x..x + 12])
                    .map(|c| c.light as u32)
                    .sum::<u32>()
            };
            if arc == 0. {
                assert!(area(88, 24) > area(0, 0))
            } else if arc == 1. {
                assert!(area(0, 24) > area(88, 0))
            } else {
                assert!(area(44, 0) > area(44, 24))
            }
        }
        s.cells.fill(Default::default());
        s.sky.daylight = 1.;
        s.sky_light(0.);
        assert!(s.cells.iter().all(|c| c.dots == 0));
        s.sky.daylight = 0.;
        s.sky.moon = 0.0; // New moon so only fixed catalog stars emit dots in this check.
        s.sky_light(0.);
        assert!(s.cells.iter().any(|c| c.dots != 0));
        let stars = s.cells.clone();
        s.cells.fill(Default::default());
        s.sky_light(2.);
        assert!(stars.iter().zip(&s.cells).all(|(a, b)| a.dots == b.dots));
        assert!(stars.iter().zip(&s.cells).any(|(a, b)| a.tone != b.tone));
    }

    #[test]
    fn full_moon_renders_bright_lunar_disc_at_night() {
        let mut s = unsafe { Box::from_raw(bm_scene_create(SUN, 42)) };
        s.size(160, 80);
        s.sky.daylight = 0.;
        s.sky.cloud = 0.1;
        s.sky.moon = 0.5;
        s.sky_light(1.);
        assert!(s
            .cells
            .iter()
            .any(|c| c.kind == super::CELL_MOON && c.dots != 0));
    }
}
