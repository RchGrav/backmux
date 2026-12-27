//! The console supplies geometry and actual output volume. Particle positions,
//! airflow, snow on supports and airborne mass belong to the simulation.
use super::{visible_height, SnowRng, SnowSceneEffect};
use crate::pixel_art::PixelSurface;

struct Powder {
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    mass: f64,
}

#[derive(Default)]
pub(super) struct Workspace {
    mask: Vec<u8>,
    flow: Vec<f64>,
    curl: Vec<(f64, f64)>,
    pub(super) snowfall: Option<f64>,
    powder: Vec<Powder>,
}

impl SnowSceneEffect {
    /// One fixed physics step. Occupancy is row-major, one sample per cell.
    /// 0 is open air, 1 text and 2 a divider. Lines are accumulated per
    /// column between frames, so identical repeated lines still generate lift.
    pub fn step_workspace(&mut self, mask: &[u8], lines: &[u16], cols: usize, rows: usize) {
        if cols == 0
            || rows == 0
            || cols > self.drift.width / 8
            || rows > self.scene_px_h / 4
            || mask.len() != cols * rows
            || lines.len() != cols
        {
            return;
        }
        let space = &mut self.workspace;
        space.flow.resize(cols, 0.);
        if space.mask != mask {
            self.ledges.sync_mask(mask, cols, rows, |x, y, height| {
                if space.powder.len() < 2048 {
                    space.powder.push(Powder {
                        x: x as f64 * 4. + 2.,
                        y: y as f64 * 4. - 2.,
                        vx: 0.,
                        vy: -15.,
                        mass: height * 4.,
                    });
                }
            });
            space.mask.clear();
            space.mask.extend_from_slice(mask);
        }
        for (x, flow) in space.flow.iter_mut().enumerate() {
            // Exponential decay and a saturating response keep bursts of
            // thousands of rows stable even if the display skipped frames.
            *flow *= 0.955;
            if lines[x] > 0 {
                *flow += (1. - *flow) * (1. - (-0.29 * f64::from(lines[x])).exp());
            }
            if *flow < 0.002 {
                *flow = 0.;
                continue;
            }
        }
        space.roll_edges();
        self.wakes.index(self.ref_w, self.ref_h);
        // Each rendered dot spans four simulation samples. Move the whole
        // footprint into the air, including the sample used by the contour.
        for x in 0..cols * 2 {
            if space.powder.len() >= 2048 {
                break;
            }
            let i = x * 4 + 2;
            let flow = space.flow[x / 2];
            if flow == 0. && self.wakes.len() == 0 {
                continue;
            }
            let pile = if self.piles.ground.depth[i] > self.piles.on_box.depth[i] {
                &self.piles.ground
            } else {
                &self.piles.on_box
            };
            let height = visible_height(&self.drift, &self.hand.bank.depth, pile, i);
            let y = self.ref_h - height;
            let (wx, wy) = self.wakes.sample(i as f64, y, self.ref_w);
            let sweep = ((wx.abs() * 0.45 - wy - 18.) / 110.).clamp(0., 1.);
            let energy = (flow + sweep).min(1.);
            if energy <= 0. || self.rng.next_f64() > energy {
                continue;
            }
            let depth = energy * (1.6 + 2.8 * self.rng.next_f64());
            let mut mass = 0.;
            for j in i - 2..i + 2 {
                let a = self.piles.on_box.take(j, depth);
                let b = self.piles.ground.take(j, depth);
                // The two overlapping profiles describe a single surface.
                mass += a.max(b) + self.drift.cut(j, self.drift.depth[j] - depth, 0.6);
            }
            if mass > 0. {
                space.powder.push(Powder {
                    x: i as f64,
                    y: y - 3.,
                    vx: 80. * energy + wx + (self.rng.next_f64() - 0.5) * 170.,
                    vy: -130. - 340. * energy + wy.min(0.),
                    mass,
                });
            }
        }
        if self.wakes.len() > 0 || space.flow.iter().any(|v| *v > 0.) {
            self.ledges.strip(|x, y, height| {
                if space.powder.len() >= 2048 {
                    return false;
                }
                let px = x as f64 * 4. + 2.;
                let py = (y as f64 - height) * 4.;
                let (wx, wy) = self.wakes.sample(px, py, self.ref_w);
                let lift = space.flow[x / 2] * 300. - wy + wx.abs() * 0.35;
                if lift < 65. {
                    return false;
                }
                space.powder.push(Powder {
                    x: px,
                    y: py,
                    vx: 80. + wx,
                    vy: -lift,
                    mass: height * 4.,
                });
                true
            });
        }
        self.step_scene(0.016);
    }

    pub fn paint_workspace(&mut self, surface: &mut PixelSurface) {
        self.rasterize_retained(surface);
    }

    pub(super) fn settle_powder(&mut self, dt: f64, wind: f64) {
        let space = &mut self.workspace;
        let mut powder = std::mem::take(&mut space.powder);
        powder.retain_mut(|p| {
            let (wx, wy) = self.wakes.sample(p.x, p.y, self.ref_w);
            let (eddy, lift) = space.air(p.x, p.y, self.sim_time_s);
            p.vx += (wx + wind + eddy - p.vx) * 3. * dt;
            p.vy += (420. + (wy + lift - p.vy) * 1.6) * dt;
            let old_y = p.y;
            p.x += p.vx * dt;
            p.y += p.vy * dt;
            if p.x < 0. || p.x >= self.ref_w || p.y < -20. {
                return false;
            }
            if self
                .ledges
                .try_land((p.x / 4.) as usize, old_y / 4., p.y / 4.)
            {
                return false;
            }
            let i = p.x as usize;
            let h = visible_height(&self.drift, &self.hand.bank.depth, &self.piles.on_box, i);
            if p.vy > 0. && p.y >= self.ref_h - h {
                self.drift.heap(p.mass, p.x, 8. + p.mass.sqrt(), 1.);
                return false;
            }
            true
        });
        space.powder = powder;
    }
}

impl Workspace {
    // Roll the right edge of each updraft into still air. Build once per
    // step so every flake and lifted grain samples the same velocity field.
    fn roll_edges(&mut self) {
        self.curl.resize(self.flow.len(), (0., 0.));
        self.curl.fill((0., 0.));
        for (edge, pair) in self.flow.windows(2).enumerate() {
            let shear = pair[0] - pair[1];
            if shear <= 0. {
                continue;
            }
            for (offset, v) in self.curl[edge..].iter_mut().take(25).enumerate() {
                let dx = (offset as f64 - 9.) / 9.;
                let weight = shear * (1. - 0.4 * dx * dx).max(0.);
                v.0 = (v.0 + weight).min(1.);
                v.1 = (v.1 + weight * dx).clamp(-1., 1.);
            }
        }
    }

    pub(super) fn air(&self, x: f64, y: f64, time: f64) -> (f64, f64) {
        let col = (x / 8.) as usize;
        let f = self.flow.get(col).copied().unwrap_or_default();
        let (roll, side) = self.curl.get(col).copied().unwrap_or_default();
        if f == 0. && roll == 0. {
            return (0., 0.);
        }
        let phase = y * 0.033 + x * 0.045 + time * 5.;
        let angle = y * 0.023 + time * 3.2;
        let (dy, core) = angle.sin_cos();
        (
            f * (88. + 123. * phase.sin()) + roll * (74. - 245. * dy),
            -f * (280. + 90. * phase.cos()) + side * 310. * (1. + core),
        )
    }

    pub(super) fn divider(&self, x: f64, y: f64) -> bool {
        if x < 0. || y < 0. || self.flow.is_empty() {
            return false;
        }
        let col = (x / 8.) as usize;
        col < self.flow.len() && self.mask.get(y as usize / 16 * self.flow.len() + col) == Some(&2)
    }

    pub(super) fn particles(&self) -> impl Iterator<Item = (f64, f64)> + '_ {
        self.powder.iter().map(|p| (p.x, p.y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_rows_lift_local_powder_then_gravity_returns_it() {
        let mut s = SnowSceneEffect::new(160, 96, 42);
        s.prewarm_seconds(300.);
        s.apply_report(None, -0.8);
        s.clear_airborne_for_test();
        let mask = [0; 80 * 24];
        let mut lines = [0; 80];
        lines[10..30].fill(60);
        lines[30] = 1;
        s.step_workspace(&mask, &lines, 80, 24);
        let space = &s.workspace;
        assert!(space.flow[10] > space.flow[30] && space.flow[30] > 0.);
        assert_eq!(space.flow[31], 0.);
        assert!(!space.powder.is_empty());
        assert!(space.powder.iter().all(|p| p.vy < 0. && p.x < 256.));
        for _ in 0..300 {
            s.step_workspace(&mask, &[0; 80], 80, 24);
        }
        assert!(s.workspace.powder.is_empty());
        assert!(s.workspace.flow.iter().all(|&v| v == 0.));
    }

    #[test]
    fn updraft_curls_clockwise_into_still_air() {
        let mut w = Workspace {
            flow: vec![0.; 80],
            ..Default::default()
        };
        w.flow[0..12].fill(1.);
        w.roll_edges();
        let y = std::f64::consts::TAU / 0.023;
        assert!(w.air(80., y, 0.).1 < -100.);
        assert!(w.air(160., y - 65., 0.).0 > 200.);
        assert!(w.air(208., y, 0.).1 > 100.);
        assert!(w.air(160., y + 65., 0.).0 < 0.);
        assert_eq!(w.air(500., y, 0.), (0., 0.));
    }

    #[test]
    fn scroll_lifts_the_visible_bank_and_cap_but_leaves_distant_snow() {
        let mut s = SnowSceneEffect::new(160, 96, 13);
        s.prewarm_seconds(180.);
        s.apply_report(None, 0.);
        s.clear_airborne_for_test();
        let mut mask = [0; 80 * 24];
        mask[80 * 9 + 15] = 1;
        let mut surface = PixelSurface::new(160, 96);
        s.step_workspace(&mask, &[0; 80], 80, 24);
        assert!(s.ledges.try_land(30, 35., 36.));
        s.paint_workspace(&mut surface);
        let before = s.bank_top.clone();
        let mut lines = [0; 80];
        lines[10..30].fill(60);
        for _ in 0..6 {
            s.step_workspace(&mask, &lines, 80, 24);
        }
        s.paint_workspace(&mut surface);
        assert!(s.bank_top[30] > before[30] + 1);
        assert_eq!(s.bank_top[110], before[110]);
        assert_eq!(s.ledge_snow_pixels(), 0);
        assert!(s.workspace.powder.iter().any(|p| p.y < 144. && p.vy < 0.));
    }

    #[test]
    fn lifted_divider_sheds_caps_and_retains_contiguous_bank() {
        let mut s = SnowSceneEffect::new(120, 80, 42);
        let mut mask = [0; 60 * 20];
        mask[18 * 60..19 * 60].fill(2);
        s.prewarm_seconds(2000.);
        s.apply_report(None, 0.);
        s.clear_airborne_for_test();
        s.step_workspace(&mask, &[0; 60], 60, 20);
        assert!(s.workspace.divider(80., 290.));
        for _ in 0..6 {
            assert!(s.ledges.try_land(60, 64., 72.));
        }
        let mut surface = PixelSurface::new(120, 80);
        s.paint_workspace(&mut surface);
        mask.fill(0);
        s.step_workspace(&mask, &[0; 60], 60, 20);
        assert_eq!(s.ledge_snow_pixels(), 0);
        s.paint_workspace(&mut surface);
        for (x, top) in s.bank_top.iter().enumerate() {
            for y in *top..80 {
                assert_ne!(surface.get(x, y).1, 0);
            }
        }
        let mass = s.snow_depth_sum();
        s.resize(160, 96);
        assert!(s.snow_depth_sum() > mass * 0.8);
    }

    #[test]
    fn rolling_ball_collects_from_deep_drift_without_sinking() {
        let mut s = SnowSceneEffect::new(160, 100, 7);
        s.prewarm_seconds(600.);
        s.apply_report(None, 0.);
        s.clear_airborne_for_test();
        let peak = s.piles.on_box.max_depth_col;
        let x = peak as f64;
        let h = visible_height(&s.drift, &[], &s.piles.on_box, peak);
        let before = s.piles.on_box.depth.clone();
        let id = s
            .hand
            .balls
            .make(x, h, 90., 0., 300., 0., &mut s.drift, &mut s.rng);
        s.step_workspace(&[0; 80 * 25], &[0; 80], 80, 25);
        let b = s.hand.balls.get(id).unwrap();
        assert!(b.z - b.radius() >= h - 2.);
        assert!(b.mass > 300.);
        assert!(s.piles.on_box.depth[peak] < before[peak]);
    }
}
