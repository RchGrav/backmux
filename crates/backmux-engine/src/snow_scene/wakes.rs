//! Spatially indexed pointer wakes (`128 p` bins covering the exact `±315 p`
//! influence range while preserving insertion/summation order).

#[derive(Clone, Copy, Debug)]
pub(crate) struct PointerWake {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) vx: f64,
    pub(crate) vy: f64,
    pub(crate) strength: f64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct WakeGrid {
    wakes: Vec<PointerWake>,
    bins: Vec<Vec<usize>>,
    anchor: Option<(f64, f64, u64)>,
}

impl WakeGrid {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.wakes.len()
    }

    #[inline]
    pub(crate) fn has_anchor(&self) -> bool {
        self.anchor.is_some()
    }

    pub(crate) fn clear(&mut self) {
        self.wakes.clear();
        for b in &mut self.bins {
            b.clear();
        }
    }

    pub(crate) fn decay(&mut self, dt: f64) {
        let factor = (-dt / 1.05).exp();
        self.wakes.retain_mut(|w| {
            w.strength *= factor;
            w.strength > 0.03
        });
    }

    pub(crate) fn record(&mut self, x: f64, y: f64, now_ms: u64) {
        if let Some((ax, ay, at)) = self.anchor {
            let dt_ms = now_ms.saturating_sub(at);
            if dt_ms <= 250 {
                let dx = x - ax;
                let dy = y - ay;
                let d = dx.hypot(dy);
                if d < 14.0 {
                    return;
                }
                let k = (0.45 + 0.6 * d / (dt_ms as f64 + 1.0)).min(1.25) * (90.0 / d).min(1.0);
                self.wakes.push(PointerWake {
                    x,
                    y,
                    vx: k * dx,
                    vy: k * dy,
                    strength: 1.0,
                });
                if self.wakes.len() > 160 {
                    let excess = self.wakes.len() - 160;
                    self.wakes.drain(0..excess);
                }
            }
        }
        self.anchor = Some((x, y, now_ms));
    }

    /// Put each wake in every intersecting `128 p` tile, maintaining summation order.
    /// The exact `315 p` cutoff in `sum_wakes` decides which samples contribute.
    pub(crate) fn index(&mut self, ref_w: f64, ref_h: f64) {
        if self.wakes.is_empty() {
            return;
        }
        let cols = (ref_w / 128.0).ceil().max(1.0) as usize;
        let rows = (ref_h / 128.0).ceil().max(1.0) as usize;
        self.bins.resize_with(rows * cols, Vec::new);
        for bin in &mut self.bins {
            bin.clear();
        }
        for (index, w) in self.wakes.iter().enumerate() {
            let span = |v: f64, count: usize| {
                let lo = (((v - 315.0) / 128.0).max(0.0) as usize).min(count - 1);
                let hi = (((v + 315.0) / 128.0).max(0.0) as usize).min(count - 1);
                lo..=hi
            };
            for row in span(w.y, rows) {
                for col in span(w.x, cols) {
                    self.bins[row * cols + col].push(index);
                }
            }
        }
    }

    #[inline]
    pub(crate) fn sample(&self, x: f64, y: f64, ref_w: f64) -> (f64, f64) {
        if self.wakes.is_empty() {
            return (0.0, 0.0);
        }
        let cols = (ref_w / 128.0).ceil().max(1.0) as usize;
        let rows = self.bins.len() / cols;
        if rows == 0 {
            return (0.0, 0.0);
        }
        let row = ((y / 128.0).max(0.0) as usize).min(rows - 1);
        let col = ((x / 128.0).max(0.0) as usize).min(cols - 1);
        let candidates = &self.bins[row * cols + col];
        self.sum_indices(x, y, candidates.iter().copied())
    }

    pub(crate) fn sum_indices(&self, x: f64, y: f64, indices: impl Iterator<Item = usize>) -> (f64, f64) {
        let (mut sx, mut sy) = (0.0, 0.0);
        let denom = 105.0 * 105.0;
        for i in indices {
            let w = &self.wakes[i];
            let dx = x - w.x;
            let dy = y - w.y;
            if dx.abs() > 315.0 || dy.abs() > 315.0 {
                continue;
            }
            let wt = w.strength * (-(dx * dx + dy * dy) / (2.0 * denom)).exp();
            let spin = (w.vx * dy - w.vy * dx) / denom;
            sx += wt * (w.vx - spin * dy);
            sy += wt * (w.vy + spin * dx);
        }
        let scale = (1.0f64.hypot(sx.hypot(sy) / 340.0)) / 0.4;
        (sx / scale, sy / scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_bins_match_full_force_sum() {
        let mut grid = WakeGrid::new();
        for t in 0..200 {
            grid.record(((t * 83) % 1600) as f64, ((t * 19) % 960) as f64, t);
        }
        grid.index(1600.0, 960.0);
        assert_eq!(grid.len(), 160);
        for x in (-20..1620).step_by(19) {
            for y in (-20..980).step_by(23) {
                let (xf, yf) = (x as f64, y as f64);
                assert_eq!(
                    grid.sample(xf, yf, 1600.0),
                    grid.sum_indices(xf, yf, 0..grid.len())
                );
            }
        }
    }
}
