//! Liquid and airborne parcels have separate storage. Include both in the
//! budget and carry sub-sample roundoff into the next step.
use super::{Pool, FULL};

impl Pool {
    pub(super) fn volume(&self) -> f64 {
        self.depth[self.first.min(self.h) * self.w..]
            .iter()
            .map(|&d| f64::from(d))
            .sum::<f64>()
            + self.parcels.iter().map(|p| f64::from(p.volume)).sum::<f64>()
            + self.remainder
    }

    pub(super) fn balance(&mut self, solid: &[u8], budget: f64) {
        self.remainder = 0.;
        let mut delta = budget - self.volume();
        if delta.abs() < 1e-6 {
            self.remainder = delta;
            return;
        }
        // Correct transfers at wet samples first. A shrinking viewport can
        // displace entire columns. Fill available space from the floor up.
        for wet_only in [true, false] {
            for i in (0..self.depth.len()).rev() {
                if solid[i / 2] != 0 || (wet_only && self.depth[i] == 0.) {
                    continue;
                }
                let old = f64::from(self.depth[i]);
                let new = (old + delta).clamp(0., f64::from(FULL)) as f32;
                if new == self.depth[i] {
                    continue;
                }
                self.depth[i] = new;
                self.first = self.first.min(i / self.w);
                delta -= f64::from(new) - old;
                if delta.abs() < 1e-6 {
                    self.remainder = delta;
                    return;
                }
            }
        }
        // Only a viewport with no free capacity can spill over the top.
        self.spilled += delta.max(0.);
        self.remainder = delta.min(0.);
    }
}

#[no_mangle]
extern "C" fn bm_pool_volume(pool: &Pool) -> f64 {
    pool.volume()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather::{DrainMode, FlowMode};
    #[test]
    fn changing_capacity_and_open_outlets_balance_every_step() {
        let mut p = Pool::default();
        let mut total = 0.;
        let mut drained = 0.;
        for (w, h) in [(48, 16), (16, 3), (24, 12), (24, 5)] {
            let mut mask = vec![0; w * h / 2];
            p.step(w, h, &mask);
            for t in 0..360 {
                mask[w..w + w / 3].fill(if t % 70 < 45 { 1 } else { 0 });
                p.drain_mode = if t < 220 {
                    DrainMode::Manual
                } else {
                    DrainMode::Open
                };
                drained += f64::from(p.discharge(&mask, Default::default()).flow);
                if t < 240 {
                    p.impact(0, (t * 13) % w, 1., 2.);
                    total += 1.;
                }
                p.step(w, h, &mask);
                assert!(p.depth.iter().all(|d| (0.0..=FULL).contains(d)));
                assert!(
                    (p.volume() + drained + p.spilled - total).abs() < 0.001,
                    "{t}"
                );
            }
        }
        assert!(drained > 0. && p.spilled > 0.);
    }

    #[test]
    fn open_outlet_bypasses_the_wait_but_still_resists_flow() {
        let through = |material, open, ticks| {
            let mut p = Pool::default();
            let mut mask = [0; 24];
            mask[6..12].fill(material);
            p.flow_mode = FlowMode::Zone;
            p.drain_mode = if open {
                DrainMode::Open
            } else {
                DrainMode::Manual
            };
            p.step(12, 4, &mask);
            for x in 0..12 {
                p.add(0, x, 2.);
            }
            for _ in 0..ticks {
                p.step(12, 4, &mask);
            }
            assert!((p.volume() - 24.).abs() < 1e-6);
            p.depth[24..].iter().sum::<f32>() + p.parcels.iter().map(|p| p.volume).sum::<f32>()
        };
        assert_eq!(through(3, false, 90), 0.);
        assert_eq!(through(1, false, 90), 0.);
        let letters = through(1, true, 16);
        assert!((0.0..24.).contains(&letters));
        assert!(through(3, true, 16) > letters);
        assert!(through(5, true, 16) > letters);
        assert!(through(4, true, 16) < letters);
    }
}
