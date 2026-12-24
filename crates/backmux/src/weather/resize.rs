//! Conservative horizontal and vertical remapping for a moving pane edge.
use super::{Pool, FULL};

impl Pool {
    pub(super) fn resize(&mut self, w: usize, h: usize) {
        let mut next = Self {
            w,
            h,
            depth: vec![0.; w * h],
            flux: vec![0.; w * h],
            fall_speed: vec![0.; w * h],
            impulse: vec![0.; w],
            first: h,
            flow_mode: self.flow_mode,
            drain_mode: self.drain_mode,
            life_enabled: self.life_enabled,
            wind: self.wind,
            air: self.air,
            rng: self.rng,
            tick: self.tick,
            spilled: self.spilled,
            ground: std::mem::take(&mut self.ground),
            auto_draining: self.auto_draining,
            dolphin: self.dolphin.take().map(|d| d.resized(self.w, self.h, w, h)),
            ..Self::default()
        };
        if w > 0 && h > 0 && self.w > 0 {
            next.parcels = std::mem::take(&mut self.parcels);
            for drop in &mut next.parcels {
                drop.x *= w as f32 / self.w as f32;
                drop.y = drop.y.min((h * 4) as f32 - 0.01);
            }
        }
        if w == 0 || h == 0 || self.first >= self.h {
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
            // Compact any column cells that exceeded FULL when `h` shrank.
            for x in 0..w {
                let mut carry = 0_f32;
                for y in (0..h).rev() {
                    let i = y * w + x;
                    let total = next.depth[i] + carry;
                    let keep = total.min(FULL);
                    next.depth[i] = keep;
                    carry = total - keep;
                    if keep > 0. {
                        next.first = next.first.min(y);
                    }
                }
            }
            *self = next;
            return;
        }

        // Spread the wall displacement over a wider band in deep water.
        let height = self.depth[self.first * old..].iter().sum::<f32>() / old.max(1) as f32;
        let delta = old.abs_diff(w);
        let band = (height * 1.25) as usize + 2 * delta + 10;
        let start = old.min(w).saturating_sub(band);
        let src = (old - start).max(1) as f64;
        let dst = (w - start).max(1) as f64;
        let slope = ((src - dst) / src).clamp(-0.6, 0.6);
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
            // Compact touching samples so gaps behind moving text stay open.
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
                if volume > 0. {
                    next.first = next.first.min(bottom);
                }
            }
            // Give the surface an initial wave impulse away from or into the moving wall.
            if let Some(y) = (next.first..h).find(|&y| next.depth[y * w + x] > 0.) {
                let speed = ((dst - src) * 0.13).clamp(-0.85, 0.85) as f32;
                let kick = speed * (t as f32).powi(2);
                next.flux[y * w + x] = kick;
                if x < w - 1 {
                    next.impulse[x] = kick * (1. + (height * 0.03).min(0.8));
                }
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
            (318, 1, 4.5),
            (320, 1, 4.5),
            (240, 1, 17.5),
            (320, 1, 17.5),
            (320, 90, 4.5),
        ] {
            for _ in 0..steps {
                p.step(w, 48, &empty);
            }
            let heights: Vec<f32> = (0..w)
                .map(|x| p.depth[x..].iter().step_by(w).sum())
                .collect();
            assert!((heights.iter().sum::<f32>() - 320. * 103.5).abs() < 0.15);
            let high = heights.iter().copied().fold(0., f32::max);
            let low = heights.iter().copied().fold(f32::MAX, f32::min);
            assert!(
                high - low < limit,
                "width {w}, {steps} steps, {low}..{high}"
            );
        }
    }
}

#[test]
fn waves_cross_the_surface_above_a_submerged_prompt_after_a_shrink() {
    let mut p = Pool::default();
    let mut mask = [0; 100 * 30];
    for w in [200, 180] {
        mask.fill(0);
        for row in [22, 24] {
            mask[row * w / 2..(row + 1) * w / 2].fill(4);
        }
        mask[23 * w / 2 + 10..23 * w / 2 + 50].fill(1);
        p.step(w, 30, &mask);
        if w == 200 {
            for (i, value) in p.depth.iter_mut().enumerate() {
                if i >= 12 * w && mask[i / 2] == 0 {
                    *value = FULL;
                }
            }
            p.first = 12;
        }
    }
    let volume = p.volume();
    let mut reached = false;
    for _ in 0..55 {
        p.step(180, 30, &mask);
        assert!((p.volume() - volume).abs() < 0.001);
        assert!(p.surface.iter().all(|s| s.y < 22));
        reached |= p.surface[60].flow.abs() > 0.04;
    }
    assert!(reached);
}
