//! Spatially indexed pointer wakes (`128 p` bins covering the exact `±315 p`
//! influence range while preserving insertion/summation order) backed by flat
//! CSR arrays and a dirty flag so unchanged wake sets rebuild in O(1).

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
    bin_starts: Vec<u32>,
    bin_counts: Vec<u16>,
    bin_cursor: Vec<u32>,
    entries: Vec<u16>,
    grid_dims: (usize, usize),
    bins_dirty: bool,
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
        self.bin_starts.clear();
        self.bin_counts.clear();
        self.bin_cursor.clear();
        self.entries.clear();
        self.grid_dims = (0, 0);
        self.bins_dirty = false;
    }

    pub(crate) fn decay(&mut self, dt: f64) {
        if self.wakes.is_empty() {
            return;
        }
        let factor = (-dt / 1.25).exp();
        let before = self.wakes.len();
        self.wakes.retain_mut(|w| {
            w.strength *= factor;
            w.strength > 0.03
        });
        if self.wakes.len() != before {
            self.bins_dirty = true;
        }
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
                self.bins_dirty = true;
            }
        }
        self.anchor = Some((x, y, now_ms));
    }

    /// Put each wake in every intersecting `128 p` tile, maintaining ascending
    /// summation order. Rebuilds only when wakes are added, evicted, expired, or
    /// the grid geometry changes.
    pub(crate) fn index(&mut self, ref_w: f64, ref_h: f64) {
        if self.wakes.is_empty() {
            return;
        }
        let cols = (ref_w / 128.0).ceil().max(1.0) as usize;
        let rows = (ref_h / 128.0).ceil().max(1.0) as usize;
        if !self.bins_dirty && self.grid_dims == (cols, rows) {
            return;
        }
        let n_bins = rows * cols;
        self.bin_counts.clear();
        self.bin_counts.resize(n_bins, 0);

        for w in &self.wakes {
            let (r0, r1) = tile_span(w.y, rows);
            let (c0, c1) = tile_span(w.x, cols);
            for row in r0..=r1 {
                let row_base = row * cols;
                for col in c0..=c1 {
                    self.bin_counts[row_base + col] += 1;
                }
            }
        }

        self.bin_starts.clear();
        self.bin_starts.reserve(n_bins + 1);
        self.bin_cursor.clear();
        self.bin_cursor.reserve(n_bins);
        let mut total = 0u32;
        for &cnt in &self.bin_counts {
            self.bin_starts.push(total);
            self.bin_cursor.push(total);
            total += u32::from(cnt);
        }
        self.bin_starts.push(total);

        self.entries.clear();
        self.entries.resize(total as usize, 0);
        for (index, w) in self.wakes.iter().enumerate() {
            let idx_u16 = index as u16;
            let (r0, r1) = tile_span(w.y, rows);
            let (c0, c1) = tile_span(w.x, cols);
            for row in r0..=r1 {
                let row_base = row * cols;
                for col in c0..=c1 {
                    let bi = row_base + col;
                    let dst = self.bin_cursor[bi] as usize;
                    self.entries[dst] = idx_u16;
                    self.bin_cursor[bi] += 1;
                }
            }
        }
        self.grid_dims = (cols, rows);
        self.bins_dirty = false;
    }

    #[inline]
    pub(crate) fn sample(&self, x: f64, y: f64, ref_w: f64) -> (f64, f64) {
        if self.wakes.is_empty() {
            return (0.0, 0.0);
        }
        let cols = (ref_w / 128.0).ceil().max(1.0) as usize;
        let rows = self.grid_dims.1;
        if rows == 0 || cols != self.grid_dims.0 {
            return (0.0, 0.0);
        }
        let row = ((y / 128.0).max(0.0) as usize).min(rows - 1);
        let col = ((x / 128.0).max(0.0) as usize).min(cols - 1);
        let bi = row * cols + col;
        let start = self.bin_starts[bi] as usize;
        let end = self.bin_starts[bi + 1] as usize;
        if start == end {
            return (0.0, 0.0);
        }
        self.sum_indices(x, y, self.entries[start..end].iter().map(|&i| i as usize))
    }

    pub(crate) fn sum_indices(&self, x: f64, y: f64, indices: impl Iterator<Item = usize>) -> (f64, f64) {
        let (mut sx, mut sy) = (0.0, 0.0);
        let mut any = false;
        let denom = 105.0 * 105.0;
        for i in indices {
            let w = &self.wakes[i];
            let dx = x - w.x;
            let dy = y - w.y;
            if dx.abs() > 315.0 || dy.abs() > 315.0 {
                continue;
            }
            let wt = w.strength * (-(dx * dx + dy * dy) / (2.0 * denom)).exp();
            // Clockwise circulation moves the upper arc to the right.
            let spin = (w.vx * dy - w.vy * dx) / denom + w.vy.min(0.).abs() / 90.;
            sx += wt * (w.vx - spin * dy);
            sy += wt * (w.vy + spin * dx - w.vx.abs() * 0.36);
            any = true;
        }
        if !any {
            return (0.0, 0.0);
        }
        let scale = (1.0f64.hypot(sx.hypot(sy) / 440.0)) / 0.72;
        (sx / scale, sy / scale)
    }
}

#[inline]
fn tile_span(v: f64, count: usize) -> (usize, usize) {
    let lo = (((v - 315.0) / 128.0).max(0.0) as usize).min(count - 1);
    let hi = (((v + 315.0) / 128.0).max(0.0) as usize).min(count - 1);
    (lo, hi)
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
