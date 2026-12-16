use super::Scene;

impl Scene {
    pub(super) fn sky_light(&mut self, t: f32) {
        let (w, h) = (self.w / 2, self.h / 4);
        let sky = self.sky;
        // The light source stays outside the viewport, even at the corners.
        let a = sky.arc * std::f32::consts::PI;
        let (sx, sy) = (0.5 + 0.88 * a.cos(), 0.92 - 1.34 * a.sin());
        let clear = 1. - sky.cloud;
        for y in 0..h {
            let v = (y as f32 + 0.5) / h as f32;
            let dy = v - sy;
            for x in 0..w {
                let u = (x as f32 + 0.5) / w as f32;
                let dx = u - sx;
                let i = y * w + x;
                let mut light = 0.;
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
                self.cells[i].light = light as u8;
            }
        }
        if sky.daylight < 1. && sky.rain == 0. {
            self.stars(t);
        }
    }

    // Panoramic sky, north in the middle, east to the right. Leave the
    // lower console clear below the horizon. Twinkle never moves a star.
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
        s.sky_light(0.);
        assert!(s.cells.iter().any(|c| c.dots != 0));
        let stars = s.cells.clone();
        s.cells.fill(Default::default());
        s.sky_light(2.);
        assert!(stars.iter().zip(&s.cells).all(|(a, b)| a.dots == b.dots));
        assert!(stars.iter().zip(&s.cells).any(|(a, b)| a.tone != b.tone));
    }
}
