//! Infiltration at the floor and small, wind-driven clumps of grass.
//! Keep roots in simulation coordinates. Neither blades nor hopping insects
//! become obstacles, seed the weather RNG or contribute to water volume.
use super::Pool;

const GRASS: u8 = 6;
const CRICKET: u8 = 7;

#[derive(Default, Clone, Copy)]
struct Patch {
    saturation: f32,
    bend: f32,
    velocity: f32,
    wet: bool,
}

#[derive(Default)]
pub(super) struct Ground {
    patches: Vec<Patch>,
    pub(super) absorbed: f64,
    damp: Vec<u8>,
    pub light: f32,
    pub rain: f32,
}

#[no_mangle]
extern "C" fn bm_pool_absorbed(pool: &Pool) -> f64 {
    pool.ground.absorbed
}

fn seed(i: usize) -> u32 {
    let n = (i as u32 ^ 0x16e9_3b4d).wrapping_mul(0x9e37_79b9);
    (n ^ (n >> 16)).wrapping_mul(0x85eb_ca6b)
}

impl Pool {
    fn light_rain(&self) -> bool {
        self.ocean.is_none() && self.ground.rain > 0. && self.ground.rain <= super::rain::LIGHT
    }

    /// On a dry floor, drizzle leaves a damp spot. Only newly arrived
    /// water can soak in here. A change in intensity cannot empty a pool.
    pub(super) fn wet_floor(&mut self, row: usize, x: usize, amount: f32) -> bool {
        if row + 1 != self.h || !self.light_rain() || self.depth[row * self.w + x] > 0.01 {
            return false;
        }
        self.ground.damp.resize(self.w, 0);
        let spot = &mut self.ground.damp[x];
        *spot = spot.saturating_add((amount * 96.).ceil() as u8);
        self.ground.absorbed += f64::from(amount);
        true
    }

    pub(super) fn damp_spots(&mut self, solid: &[u8]) {
        if !self.light_rain() {
            self.ground.damp.clear();
            return;
        }
        let base = (self.h - 1) * self.w;
        for x in 0..self.w.min(self.ground.damp.len()) {
            let wet = self.ground.damp[x];
            if wet == 0 {
                continue;
            }
            self.ground.damp[x] -= 1;
            if solid[(base + x) / 2] == 0 && self.depth[base + x] < 0.1 {
                self.plot_wfx(
                    x as i32,
                    (self.h * 4 - 1) as i32,
                    super::waterfall::WFX_STREAM,
                    wet.saturating_mul(2),
                );
            }
        }
    }

    pub(super) fn soil(&mut self, solid: &[u8]) {
        let base = (self.h - 1) * self.w;
        let soil = &mut self.ground;
        soil.patches.resize(self.w, Patch::default());
        for (p, depth) in soil.patches.iter_mut().zip(&mut self.depth[base..]) {
            // Fast infiltration into dry soil slows to a steady seep.
            // Saturation measures the last few seconds of net uptake.
            let old = *depth;
            let rate = 0.006 + 0.012 * (1. - p.saturation);
            *depth = (old - rate).max(0.);
            soil.absorbed += f64::from(old) - f64::from(*depth);
            p.saturation = (p.saturation + (old - *depth - 0.005) / 3.).clamp(0., 1.);
            if old > 0.25 && !p.wet {
                p.velocity += if p.bend < 0. { -0.32 } else { 0.32 };
            }
            p.wet = old > 0.25;
        }
        if !self.life_enabled {
            return;
        }

        let t = self.tick as f32 * 0.016;
        let floor = (self.h * 4 - 1) as i32;
        for x in (0..self.w).step_by(3) {
            let n = seed(x);
            if n % 7 < 2 || solid[(base + x) / 2] != 0 || self.depth[base + x] >= 1. {
                continue;
            }
            // A gust travels along the bank. Each tuft springs back after
            // wind or a drop deflects its tips.
            let p = &mut self.ground.patches[x];
            let gust = (t * 2.1 - x as f32 * 0.13).sin();
            let target = self.wind * (1.5 + gust) + 0.32 * gust;
            p.velocity = 0.91 * p.velocity + 0.025 * (target - p.bend);
            p.bend = (p.bend + p.velocity).clamp(-3., 3.);
            let bend = p.bend;
            let height = 2 + (n >> 8) % 5;
            let tone = (45. + 115. * self.ground.light + 45. * p.saturation) as u8;
            for blade in -1..=1 {
                let len = if blade == 0 {
                    height
                } else {
                    height / 2 + (n >> 18) % 2
                };
                for y in 0..len {
                    let u = y as f32 / len as f32;
                    let dx = u * (blade as f32 * 2.1 + bend * u);
                    self.blade(
                        x as i32 + dx.round() as i32,
                        floor - y as i32,
                        solid,
                        GRASS,
                        tone,
                    );
                }
            }
        }
        if self.ground.light > 0.45 || self.ground.rain > 0.25 || matches!(self.air, 6..=12) {
            return;
        }
        // Independent rest intervals and ballistic hops between tufts.
        // Reverse at the edge of each insect's home range.
        for home in (0..self.w).step_by(76) {
            let n = seed(home);
            let span = (self.w - home).min(76);
            if span < 20 {
                break;
            }
            let period = 112 + n % 111;
            let time = self.tick.wrapping_add(n >> 8);
            let phase = ((time % period) as f32 / 32.).min(1.);
            let dir = if (time / period).is_multiple_of(2) { 1 } else { -1 };
            let center = home + span / 2;
            let x = center as i32 + dir * (16. * phase - 8.).round() as i32;
            let y = floor - 2 - (32. * phase * (1. - phase)).round() as i32;
            let i = base + x as usize;
            if self.depth[i] > 0.1
                || solid[i / 2] != 0
                || self.ground.patches[x as usize].saturation > 0.8
            {
                continue;
            }
            for (dx, dy) in [(0, 0), (1, 0), (-1, -1), (-2, 1)] {
                self.blade(x + dir * dx, y + dy, solid, CRICKET, 245);
            }
        }
    }

    fn blade(&mut self, x: i32, y: i32, solid: &[u8], kind: u8, tone: u8) {
        if x < 0 || x >= self.w as i32 || y < 0 {
            return;
        }
        let i = y as usize / 4 * self.w + x as usize;
        if solid[i / 2] == 0 && self.depth[i] < 0.1 {
            self.plot_wfx(x, y, kind, tone);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather::DrainMode;

    fn plot() -> Pool {
        Pool {
            drain_mode: DrainMode::Soil,
            ..Pool::default()
        }
    }

    #[test]
    fn drizzle_marks_dry_ground_and_cannot_remove_a_standing_pool() {
        let mut p = Pool::default();
        p.ground.rain = super::super::rain::DRIZZLE;
        let mask = [0; 48];
        p.step(24, 4, &mask);
        p.rain_impact(3, 4, 1., 1.);
        p.step(24, 4, &mask);
        assert_ne!(p.fx_dots[38], 0);
        assert_eq!(p.ground.absorbed, 1.);
        assert_eq!(p.volume(), 0.);
        for _ in 0..100 {
            p.step(24, 4, &mask);
        }
        assert_eq!(p.fx_dots[38], 0);
        for x in 0..24 {
            p.add(3, x, 2.);
        }
        p.rain_impact(3, 4, 1., 1.);
        p.step(24, 4, &mask);
        assert_eq!(p.ground.absorbed, 1.);
        assert!((p.volume() - 49.).abs() < 0.001);
    }

    #[test]
    fn infiltration_tracks_every_drop_as_rain_strength_changes() {
        let mut p = plot();
        let mask = [0; 48];
        p.step(24, 4, &mask);
        let mut rain = 0.;
        for rate in [0.0044, 0.022, 0.] {
            for _ in 0..if rate == 0. { 2100 } else { 660 } {
                for x in 0..24 {
                    p.add(3, x, rate);
                    rain += f64::from(rate);
                }
                p.step(24, 4, &mask);
                assert!((rain - p.volume() - p.ground.absorbed).abs() < 1e-5);
            }
            assert_eq!(p.volume() > 1., rate > 0.01);
        }
        p.step(12, 8, &mask);
        assert!((p.ground.absorbed - rain).abs() < 1e-5);
    }

    #[test]
    fn meadow_follows_wind_light_rain_and_life_switch() {
        let mut p = plot();
        let mut mask = [0; 192];
        mask[151] = 1;
        p.step(96, 4, &mask);
        assert!(p.fx_kind.contains(&GRASS) && p.fx_kind.contains(&CRICKET));
        let still = p.fx_dots.clone();
        p.wind = 1.;
        p.ground.light = 1.;
        for _ in 0..22 {
            p.step(96, 4, &mask);
        }
        assert!(!p.fx_kind.contains(&CRICKET));
        assert_ne!(p.fx_dots, still);
        assert_eq!(p.fx_dots[151], 0);
        p.ground.light = 0.;
        p.ground.rain = 1.;
        p.step(96, 4, &mask);
        assert!(!p.fx_kind.contains(&CRICKET));
        p.life_enabled = false;
        p.step(96, 4, &mask);
        assert!(p.fx_dots.iter().all(|v| *v == 0));
    }
}
