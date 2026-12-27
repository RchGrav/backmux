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
            *flow *= 0.93;
            if lines[x] > 0 {
                *flow += (1. - *flow) * (1. - (-0.29 * f64::from(lines[x])).exp());
            }
            if *flow < 0.002 {
                *flow = 0.;
                continue;
            }
            if space.powder.len() >= 2048 || self.rng.next_f64() >= *flow * 0.48 {
                continue;
            }
            let i = x * 8 + (self.rng.next_f64() * 8.) as usize;
            let pile = if self.piles.ground.depth[i] > self.piles.on_box.depth[i] {
                &mut self.piles.ground
            } else {
                &mut self.piles.on_box
            };
            let height = visible_height(&self.drift, &self.hand.bank.depth, pile, i);
            let mass =
                pile.take(i, *flow * 2.) + self.drift.cut(i, self.drift.depth[i] - *flow, 0.6);
            if mass > 0. {
                space.powder.push(Powder {
                    x: i as f64,
                    y: self.ref_h - height - 3.,
                    vx: (self.rng.next_f64() - 0.5) * 165.,
                    vy: -90. - 250. * *flow,
                    mass,
                });
            }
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
            p.x += p.vx * dt;
            p.y += p.vy * dt;
            if p.x < 0. || p.x >= self.ref_w || p.y < -20. {
                return false;
            }
            let i = p.x as usize;
            let h = visible_height(&self.drift, &self.hand.bank.depth, &self.piles.on_box, i);
            if p.vy > 0. && p.y >= self.ref_h - h {
                self.drift.heap(p.mass, p.x, 5., 1.);
                return false;
            }
            true
        });
        space.powder = powder;
    }
}

impl Workspace {
    pub(super) fn air(&self, x: f64, y: f64, time: f64) -> (f64, f64) {
        let col = (x / 8.) as usize;
        let f = self.flow.get(col).copied().unwrap_or_default();
        if f == 0. {
            return (0., 0.);
        }
        let phase = y * 0.033 + x * 0.045 + time * 5.;
        (f * 94. * phase.sin(), -f * (174. + 58. * phase.cos()))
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
