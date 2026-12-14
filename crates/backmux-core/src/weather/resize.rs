//! Conservative horizontal remapping for a moving pane edge.
use super::{Pool, FULL};

impl Pool {
    pub(super) fn resize(&mut self, w: usize, h: usize) {
        let mut next = Self {
            w,
            h,
            depth: vec![0.; w * h],
            flux: vec![0.; w * h],
            spill: vec![0.; w],
            first: h,
            ..Self::default()
        };
        if self.first >= self.h {
            *self = next;
            return;
        }
        let old = self.w;
        next.first = self.first.min(h - 1);
        if w == old {
            for y in self.first..self.h {
                let row = y.min(h - 1);
                for x in 0..w {
                    next.depth[row * w + x] += self.depth[y * w + x];
                    next.flux[row * w + x] = self.flux[y * w + x];
                }
            }
            *self = next;
            return;
        }

        // Spread the wall displacement over a wider band in deep water.
        // Integrating the old samples over these intervals preserves volume
        // in either direction and wets the new columns on the first frame.
        let height = self.depth[self.first * old..].iter().sum::<f32>() / old as f32;
        let delta = old.abs_diff(w);
        let band = (height * 1.25) as usize + 2 * delta + 10;
        let start = old.min(w).saturating_sub(band);
        let src = (old - start) as f64;
        let dst = (w - start) as f64;
        let slope = ((src - dst) / src).clamp(-0.6, 0.6);
        // Large changes distribute most of the rise across the whole
        // pane. Limit the extra crest to about two terminal rows.
        let limit = 8. * dst / (src * (height as f64).max(1.));
        let slope = slope.clamp(-limit, limit);
        let mut left = start as f64;
        for x in 0..w {
            let t = x.saturating_sub(start) as f64 / dst;
            let u = (x + 1).saturating_sub(start) as f64 / dst;
            let right = start as f64 + src * (u + slope * u * (u - 1.));
            if x < start {
                for y in self.first..self.h {
                    let j = y.min(h - 1) * w + x;
                    next.depth[j] += self.depth[y * old + x];
                    next.flux[j] = self.flux[y * old + x];
                }
                continue;
            }
            for a in left.floor() as usize..(right.ceil() as usize).min(old) {
                let fraction = (right.min((a + 1) as f64) - left.max(a as f64)) as f32;
                for y in self.first..self.h {
                    let j = y.min(h - 1) * w + x;
                    next.depth[j] += self.depth[y * old + a] * fraction;
                }
            }
            left = right;
            // Expansion thins every sample in a column. Compact only
            // touching samples so gaps behind moving text stay open.
            let mut bottom = 0;
            let mut volume = 0.;
            for y in (next.first..h).rev() {
                let i = y * w + x;
                if next.depth[i] == 0. {
                    volume = 0.;
                    continue;
                }
                if volume == 0. {
                    bottom = y;
                }
                volume += next.depth[i];
                next.depth[i] = 0.;
                while volume >= FULL && bottom > y {
                    next.depth[bottom * w + x] = FULL;
                    bottom -= 1;
                    volume -= FULL;
                }
                next.depth[bottom * w + x] = volume;
            }
            // Give the surface a small initial velocity into or away
            // from the pane. Pressure carries it beyond the moving band.
            if let Some(y) = (next.first..h).find(|&y| next.depth[y * w + x] > 0.) {
                let speed = ((dst - src) * 0.13).clamp(-0.85, 0.85) as f32;
                next.flux[y * w + x] = speed * (t as f32).powi(2);
            }
        }
        *self = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_water_swells_and_spreads_across_a_moving_edge() {
        let mut p = Pool::default();
        let empty = vec![0; 160 * 48];
        p.step(320, 48, &empty);
        for x in 0..320 {
            p.add(47, x, 103.5);
        }
        p.step(320, 48, &empty);
        for (w, steps, limit) in [
            (318, 1, 4.),
            (320, 1, 4.),
            (240, 1, 17.),
            (320, 1, 17.),
            (320, 90, 4.),
        ] {
            for _ in 0..steps {
                p.step(w, 48, &empty);
            }
            let heights: Vec<f32> = (0..w)
                .map(|x| p.depth[x..].iter().step_by(w).sum())
                .collect();
            assert!((heights.iter().sum::<f32>() - 320. * 103.5).abs() < 0.1);
            let high = heights.iter().copied().fold(0., f32::max);
            let low = heights.iter().copied().fold(f32::MAX, f32::min);
            assert!(
                high - low < limit,
                "width {w}, {steps} steps, {low}..{high}"
            );
        }
    }
}
