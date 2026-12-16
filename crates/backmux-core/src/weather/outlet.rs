//! A seven-cell outlet. Each half-cell drains only its own floor sample.
use super::{Pool, FULL};

const LANES: usize = 14;
const REACH: usize = 21; // A clear shoulder on each side of the opening.
const GRAVITY: f32 = 0.006;
const RADIUS: f32 = 3.0;
const MAX_SPEED: f32 = 0.95;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct Outlet {
    left: i32,
    head: f32,
    flow: f32,
    opening: f32,
    stream: [[u8; LANES]; 4],
    travel: [f32; LANES],
}

// The grid is a vertical section. Approximate the missing tangential
// velocity with a single circulation per outlet, driven by the angular
// momentum of the flow through the lip. No surface height is prescribed.
#[derive(Default)]
pub(super) struct Vortex {
    axis: usize,
    head: f32,
    circulation: f32,
}

impl Vortex {
    pub(super) fn decay(&mut self) {
        self.circulation *= 0.94;
        if self.circulation < 0.005 {
            *self = Self::default();
        }
    }

    pub(super) fn contains(&self, x: usize) -> bool {
        self.axis != 0 && (self.axis - REACH..self.axis + REACH).contains(&x)
    }

    // The surface solver owns lateral pressure around the drain. Leave
    // detached water falling from higher ledges to the cell solver.
    pub(super) fn surface_edge(&self, x: usize, rows: usize) -> bool {
        self.contains(x) && self.contains(x + 1) && rows as f32 * FULL <= self.head + 2. * FULL
    }

    // Radial pressure balance for a vortex with a finite core. The
    // potential joins the surrounding pool at the edge of the shoulders.
    pub(super) fn potential(&self, x: usize) -> f32 {
        let r = x as f32 + 0.5 - self.axis as f32;
        let rc2 = RADIUS * RADIUS;
        self.circulation.powi(2) / (2. * GRAVITY)
            * (1. / (r * r + rc2) - 1. / ((REACH * REACH) as f32 + rc2))
    }

    pub(super) fn vented(&self, x: usize, rows: usize) -> bool {
        self.axis != 0
            && (x == self.axis || x + 1 == self.axis)
            && rows as f32 * FULL <= self.head + FULL
            && self.potential(x) >= 0.72 * self.head
    }
}

impl Pool {
    // Measure only water connected to the floor. A second pool on a
    // ledge must neither feed the drain nor add to its pressure.
    fn column(&self, solid: &[u8], x: usize) -> f32 {
        let mut depth = 0.;
        for y in (0..self.h).rev() {
            let i = y * self.w + x;
            if solid[i / 2] != 0 || self.depth[i] == 0. {
                break;
            }
            depth += self.depth[i].min(FULL);
        }
        depth
    }

    fn head(&self, solid: &[u8], axis: usize, running: bool) -> Option<f32> {
        if axis < REACH || axis + REACH > self.w || self.h < 7 {
            return None;
        }
        // Once the center opens, measure the pressure at the shoulders.
        let start = axis - REACH;
        let end = axis + REACH;
        let mut low = f32::MAX;
        let mut high = 0_f32;
        let mut sum = 0.;
        let mut count = 0;
        for x in start..end {
            if running && (start + 4..end - 4).contains(&x) {
                continue;
            }
            let depth = self.column(solid, x);
            low = low.min(depth);
            high = high.max(depth);
            sum += depth;
            count += 1;
        }
        let min = if running {
            8.
        } else {
            24_f32.max(self.h as f32 * 0.8)
        };
        if low < min || high - low > 8. {
            return None;
        }
        // Check the whole path, including the air inside the funnel.
        let top = self.h.saturating_sub((high / FULL).ceil() as usize + 1);
        for y in top..self.h {
            let base = y * self.w / 2;
            if solid[base + start / 2..base + end / 2]
                .iter()
                .any(|&v| v != 0)
            {
                return None;
            }
        }
        Some(sum / count as f32)
    }

    fn discharge(&mut self, solid: &[u8], mut d: Outlet) -> Outlet {
        let left = d.left as usize;
        if d.left < 1 || left + 7 > self.w / 2 || self.h == 0 {
            self.vortex = Vortex::default();
            return Outlet::default();
        }
        self.draining = true;
        let axis = 2 * left + LANES / 2;
        d.head = self
            .head(solid, axis, self.vortex.axis == axis)
            .unwrap_or(0.);
        d.opening = (d.opening + 0.024).min(1.);
        d.flow = 0.;
        d.stream.rotate_right(1);
        let mut moment = 0.;
        for (lane, sample) in d.stream[0].iter_mut().enumerate() {
            let x = 2 * left + lane;
            let i = (self.h - 1) * self.w + x;
            // Limit the volume transferred in one step. Deeper columns
            // still carry greater momentum at the same aperture.
            let col = self.column(solid, x);
            let gravity = (2. * GRAVITY * col).sqrt();
            let boost = if d.head == 0. && col > 0. { 1.15 } else { 0. };
            let max_speed = if d.head == 0. { 2.40 } else { MAX_SPEED };
            let speed = gravity + boost;
            let out = self.depth[i].min(speed.min(max_speed) * d.opening);
            self.depth[i] -= out;
            d.flow += out;
            let radius = (lane as f32 + 0.5 - LANES as f32 / 2.).abs();
            moment += out * radius * (gravity / MAX_SPEED).max(1.);
            *sample = (out * (255. / max_speed)).round() as u8;
            d.travel[lane] = (d.travel[lane] + out) % 16.;
        }
        if d.head == 0. || self.vortex.axis != axis {
            self.vortex = Vortex::default();
        }
        if d.head > 0. {
            self.vortex.axis = axis;
            self.vortex.head = d.head;
            // The unresolved turn into the drain converts part of the
            // radial flow to spin. Viscous loss continues after closing.
            self.vortex.circulation += 0.08 * moment / LANES as f32;
        }
        d
    }
}

#[no_mangle]
extern "C" fn bm_pool_has_water(pool: &Pool) -> bool {
    pool.depth.iter().any(|amount| *amount >= 0.01)
}

#[no_mangle]
unsafe extern "C" fn bm_pool_discharge(pool: &mut Pool, solid: *const u8, d: Outlet) -> Outlet {
    let solid = std::slice::from_raw_parts(solid, pool.w / 2 * pool.h);
    pool.discharge(solid, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn air_enters_below_a_developing_funnel_then_the_pool_settles() {
        check_drain(32, 72.);
        check_drain(78, 164.);
    }

    fn check_drain(h: usize, depth: f32) {
        let (w, axis) = (192, 63);
        let solid = vec![0; w * h / 2];
        let mut p = Pool::default();
        p.step(w, h, &solid);
        for x in 0..w {
            p.add(h - 1, x, depth);
        }
        p.step(w, h, &solid);
        let mut d = Outlet {
            left: 28,
            ..Default::default()
        };
        let volume = |p: &Pool| p.depth.iter().map(|&v| v as f64).sum::<f64>();
        let mut remaining = volume(&p);
        let mut vent = false;
        let mut hollow = 0;
        for tick in 1..=360 {
            d = p.discharge(&solid, d);
            remaining -= d.flow as f64;
            p.step(w, h, &solid);
            assert!(
                (volume(&p) - remaining).abs() < 0.1,
                "lost water on step {tick}"
            );
            let floor = (h - 1) * w + axis;
            vent |= p.depth[floor] < FULL - 0.2 && p.depth[floor - w] > 1.;
            let height = |x| p.column(&solid, x);
            if height(axis) < 0.1
                && height(axis + 4) > 8.
                && height(axis + 14) > height(axis + 4)
                && d.stream[0][7] == 0
                && d.stream[0][0] > 0
                && d.stream[0][13] > 0
            {
                hollow += 1;
            }
        }
        assert!(vent);
        assert!(hollow > 60, "{hollow} steps with an open air core");
        assert!(
            d.flow > 4. && d.head < depth - 7.,
            "the pool must keep feeding the drain"
        );
        for _ in 0..240 {
            p.step(w, h, &solid);
        }
        assert_eq!(p.vortex.axis, 0);
        assert!((volume(&p) - remaining).abs() < 0.1);
        for x in 0..w {
            assert!((p.column(&solid, x) - remaining as f32 / w as f32).abs() < 0.2);
        }
    }

    #[test]
    fn a_shallow_pool_drains_without_spinning_or_touching_a_higher_pool() {
        let (w, h) = (96, 16);
        let mut p = Pool::default();
        let mut solid = vec![0; w * h / 2];
        solid[w * 3..w * 3 + w / 2].fill(2);
        p.step(w, h, &solid);
        for x in 0..w {
            p.add(5, x, 3.);
            p.add(h - 1, x, 3.);
        }
        p.step(w, h, &solid);
        let mut d = Outlet {
            left: 12,
            ..Default::default()
        };
        let mut drained = 0.;
        for _ in 0..1600 {
            d = p.discharge(&solid, d);
            assert_eq!(d.head, 0.);
            assert_eq!(p.vortex.axis, 0);
            drained += d.flow;
            p.step(w, h, &solid);
        }
        assert!((drained - w as f32 * 3.).abs() < 0.2, "drained {drained}");
        assert!(p.depth[w * 5..w * 6].iter().all(|v| (*v - 3.).abs() < 0.01));
    }

    #[test]
    fn pressure_and_conservation() {
        let mut p = Pool::default();
        let mut mask = [0; 64 * 24];
        p.step(128, 24, &mask);
        for x in 0..128 {
            p.add(23, x, 64.);
        }
        p.step(128, 24, &mask);
        assert_eq!(p.head(&mask, 37, false), Some(64.));
        let mut d = Outlet {
            left: 15,
            opening: 1.,
            ..Default::default()
        };
        let mut total = 0.;
        let volume = |p: &Pool| p.depth.iter().sum::<f32>();
        let initial = volume(&p);
        d = p.discharge(&mask, d);
        let first = d.flow;
        assert!(p.depth[23 * 128 + 30] < FULL);
        assert_eq!(p.depth[8 * 128 + 30], FULL);
        assert_eq!(
            p.depth.iter().filter(|v| **v > 0. && **v < FULL).count(),
            14
        );
        for tick in 0..100 {
            total += d.flow;
            p.step(128, 24, &mask);
            assert!((initial - total - volume(&p)).abs() < 0.1);
            d = p.discharge(&mask, d);
            assert!(d.flow > 0., "stopped at {tick}");
        }
        assert!(d.flow < first);
        mask[20 * 64 + 17] = 1;
        let before = volume(&p);
        d = p.discharge(&mask, d);
        assert!(d.left > 0 && d.flow > 0.);
        assert!(volume(&p) < before);
        assert!(p.head(&mask, 37, false).is_none());
        assert_eq!(d.head, 0.);
    }
}
