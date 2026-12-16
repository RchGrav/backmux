//! Fast surface waves above standing water. The cell solver handles
//! waterfalls, holes left by scrolling text and flow through ledges.
use super::{Pool, FULL};

#[derive(Clone, Copy, Default)]
pub(super) struct Surface {
    y: usize,
    height: f32,
    low: f32,
    high: f32,
    flow: f32,
    potential: f32,
    rotating: bool,
    initial: f32,
}

impl Pool {
    pub(super) fn level(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if self.first + 1 >= h {
            return;
        }
        self.surface.resize(w, Surface::default());
        // One partial sample plus its full neighbor below. Each column
        // can receive or donate a row without touching deeper cavities.
        for (x, s) in self.surface.iter_mut().enumerate() {
            s.y = h;
            s.rotating = self.vortex.contains(x);
            s.potential = 0.;
            if s.rotating {
                // Follow the connected stack from below. The center can
                // contain air, or reach the floor while the wall stays deep.
                let mut height = 0.;
                for y in (0..h).rev() {
                    let i = y * w + x;
                    if solid[i / 2] != 0 || (y + 1 < h && self.depth[i] == 0.) {
                        break;
                    }
                    s.y = y;
                    height += self.depth[i];
                }
                if s.y == h {
                    continue;
                }
                s.initial = height;
                s.height = height;
                s.low = (height - 2. * FULL).max(0.);
                s.high = height + FULL - self.depth[s.y * w + x];
                for y in (s.y.saturating_sub(2)..s.y).rev() {
                    if solid[(y * w + x) / 2] != 0 || self.depth[y * w + x] > 0. {
                        break;
                    }
                    s.high += FULL;
                }
                s.potential = self.vortex.potential(x);
                continue;
            }
            for y in self.first..h - 1 {
                let i = y * w + x;
                let amount = self.depth[i];
                if amount <= 0. || self.depth[i + w] < FULL {
                    continue;
                }
                s.y = y;
                let base = (h - 1 - y) as f32 * FULL;
                s.height = base + amount;
                s.low = base - FULL;
                s.high = base + FULL;
                if y > 0 && solid[(i - w) / 2] == 0 && self.depth[i - w] == 0. {
                    s.high += FULL;
                }
                break;
            }
        }
        // Pressure acts through the whole water column, including when
        // two adjacent surfaces lie on opposite sides of a row boundary.
        // Read the same surface for every edge. Reserve half the available
        // capacity on each side for the transfer across the other edge.
        for _ in 0..6 {
            for x in 0..w - 1 {
                let b = self.surface[x + 1];
                let a = &mut self.surface[x];
                if a.y == h || b.y == h || (a.y.abs_diff(b.y) > 1 && !(a.rotating && b.rotating)) {
                    a.flow = 0.;
                    continue;
                }
                let min = (a.height - a.high).max(b.low - b.height);
                let max = (a.height - a.low).min(b.high - b.height);
                let pressure = (a.height - b.height) + (a.potential - b.potential);
                a.flow =
                    (0.982 * a.flow + 0.38 * pressure).clamp(0.5 * min.min(0.), 0.5 * max.max(0.));
            }
            let mut left = 0.;
            for s in &mut self.surface {
                s.height += left - s.flow;
                left = s.flow;
            }
        }
        for (x, s) in self.surface.iter().enumerate() {
            if s.y == h {
                continue;
            }
            let i = s.y * w + x;
            if s.rotating {
                // Transfer only the net flux through the surface. Leave
                // the air moving up from the floor undisturbed.
                let mut delta = s.height - s.initial;
                if delta > 0. {
                    for y in (0..=s.y).rev() {
                        let dst = &mut self.depth[y * w + x];
                        let add = delta.min(FULL - *dst);
                        *dst += add;
                        self.first = self.first.min(y);
                        delta -= add;
                        if delta <= 0. {
                            break;
                        }
                    }
                } else {
                    for y in s.y..h {
                        let src = &mut self.depth[y * w + x];
                        let take = (-delta).min(*src);
                        *src -= take;
                        delta += take;
                        if delta >= 0. {
                            break;
                        }
                    }
                }
                continue;
            }
            let amount = s.height - (h - 1 - s.y) as f32 * FULL;
            self.depth[i + w] = (FULL + amount).clamp(0., FULL);
            self.depth[i] = amount.clamp(0., FULL);
            if amount > FULL && s.y > 0 {
                self.depth[i - w] = (amount - FULL).min(FULL);
                self.first = self.first.min(s.y - 1);
            }
        }
    }
}

impl Pool {
    // A submerged line can leave a wide pocket of air as it scrolls.
    // Feed the pocket from each end through the water already under the
    // line. Gravity replenishes each donor later in the bottom-up sweep.
    pub(super) fn refill(&mut self, base: usize, solid: &[u8]) {
        let w = self.w;
        let mut i = base;
        let covered = |i: usize| solid[i / 2] == 0 && solid[(i - w) / 2] != 0;
        while i < base + w {
            if !covered(i) {
                i += 1;
                continue;
            }
            let start = i;
            while i < base + w && covered(i) {
                i += 1;
            }
            if start > base && self.depth[start - 1] == FULL && solid[(start - 1 - w) / 2] == 0 {
                self.feed(start - 1 - w, start..i);
            }
            if i < base + w && self.depth[i] == FULL && solid[(i - w) / 2] == 0 {
                self.feed(i - w, (start..i).rev());
            }
        }
    }

    fn feed(&mut self, from: usize, cells: impl Iterator<Item = usize>) {
        let mut budget = self.depth[from].min(FULL);
        for i in cells {
            if budget <= 0. || (i + self.w < self.depth.len() && self.depth[i + self.w] < FULL) {
                break;
            }
            let flow = budget.min(FULL - self.depth[i]);
            self.depth[i] += flow;
            self.depth[from] -= flow;
            budget -= flow;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_submerged_line_refills_from_both_ends() {
        let mut pool = Pool::default();
        let (w, h) = (320, 48);
        let mut solid = vec![0; w * h / 2];
        let row = 32 * w;
        solid[row / 2 + 8..row / 2 + 88].fill(1);
        pool.step(w, h, &solid);
        for x in 0..w {
            pool.add(h - 1, x, if (16..176).contains(&x) { 97. } else { 101. });
        }
        pool.step(w, h, &solid);
        let volume = pool.depth.iter().sum::<f32>();
        solid.rotate_left(w / 2);
        for tick in 1..=82 {
            pool.step(w, h, &solid);
            let gap = &pool.depth[row + 16..row + 176];
            if tick == 10 {
                assert!(gap[0] > 0. && gap[159] > 0.);
                assert_eq!(gap[80], 0.);
            }
        }
        assert!(pool.depth[row + 16..row + 176].iter().all(|d| *d > 3.9));
        assert!((pool.depth.iter().sum::<f32>() - volume).abs() < 0.1);
    }
}
