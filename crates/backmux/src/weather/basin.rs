//! Dispersive depth-dependent shallow-water surface waves across all water
//! depths, with capillary surface tension, wind shear, and multi-row bores.
use super::{Pool, FULL};

#[derive(Clone, Copy, Default)]
pub(super) struct Surface {
    pub y: usize,
    pub floor_y: usize,
    pub height: f32,
    pub col_depth: f32,
    pub low: f32,
    pub high: f32,
    pub flow: f32,
    pub potential: f32,
    pub rotating: bool,
    pub initial: f32,
}

impl Pool {
    pub(super) fn add_impulse(&mut self, edge_x: usize, delta_flow: f32) {
        if edge_x >= self.w {
            return;
        }
        if self.impulse.len() < self.w {
            self.impulse.resize(self.w, 0.);
        }
        self.impulse[edge_x] = (self.impulse[edge_x] + delta_flow).clamp(-3.5 * FULL, 3.5 * FULL);
    }

    pub(super) fn level(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if w < 2 || h == 0 || self.first >= h {
            self.impulse.fill(0.);
            return;
        }
        self.surface.resize(w, Surface::default());
        self.impulse.resize(w, 0.);

        for (x, s) in self.surface.iter_mut().enumerate() {
            s.y = h;
            s.floor_y = h;
            s.col_depth = 0.;
            s.rotating = self.vortex.contains(x);
            s.potential = 0.;

            if s.rotating {
                // Follow the floor-connected stack from below so hollow air
                // cores and vented vortex throats stay intact.
                let mut col = 0.;
                for y in (0..h).rev() {
                    let i = y * w + x;
                    if solid[i / 2] != 0 || (y + 1 < h && self.depth[i] == 0.) {
                        break;
                    }
                    s.y = y;
                    col += self.depth[i];
                }
                if s.y == h {
                    continue;
                }
                s.floor_y = h - 1;
                s.col_depth = col;
                s.initial = col;
                s.height = col;
                s.low = (col - 2.5 * FULL).max(0.);
                let mut add_cap = (FULL - self.depth[s.y * w + x]).max(0.);
                for y in (s.y.saturating_sub(2)..s.y).rev() {
                    if solid[(y * w + x) / 2] != 0 || self.depth[y * w + x] > 0. {
                        break;
                    }
                    add_cap += FULL;
                }
                s.high = col + add_cap;
                s.potential = self.vortex.potential(x);
                continue;
            }

            // Locate the main standing basin surface in `x` from the bottom floor
            // upward so a perched thin film on a higher shelf never shadows the
            // lower pool (perched single-row films use `mod.rs` ledge flux).
            if solid[((h - 1) * w + x) / 2] == 0 {
                let floor_i = (h - 1) * w + x;
                let floor_amt = self.depth[floor_i];
                if floor_amt > 0. {
                    let mut top_y = h - 1;
                    let mut col = floor_amt;
                    while top_y > self.first {
                        let ui = (top_y - 1) * w + x;
                        if solid[ui / 2] != 0
                            || self.depth[ui] <= 0.
                            || self.depth[top_y * w + x] < FULL - 0.08
                        {
                            break;
                        }
                        top_y -= 1;
                        col += self.depth[ui];
                    }
                    // An underwater wake directly beneath a submerged text line
                    // (which already carries water above it) refills from its ends
                    // via `pressure.rs` rather than acting as an open surface wave.
                    let under_submerged_line = (top_y > 0
                        && solid[((top_y - 1) * w + x) / 2] != 0
                        && (top_y >= 2 && self.depth[(top_y - 2) * w + x] > 0.05))
                        || (top_y >= 2
                            && self.depth[(top_y - 1) * w + x] == 0.
                            && solid[((top_y - 2) * w + x) / 2] != 0
                            && (top_y >= 3 && self.depth[(top_y - 3) * w + x] > 0.05));
                    if under_submerged_line {
                        continue;
                    }
                    s.y = top_y;
                    s.floor_y = h - 1;
                    s.col_depth = col;
                    s.initial = col;
                    s.height = col;
                    s.low = (col - 2.5 * FULL).max(0.);
                    let mut add_cap = (FULL - self.depth[top_y * w + x]).max(0.);
                    for uy in (top_y.saturating_sub(2)..top_y).rev() {
                        if solid[(uy * w + x) / 2] != 0 || self.depth[uy * w + x] > 0. {
                            break;
                        }
                        add_cap += FULL;
                    }
                    s.high = col + add_cap;
                    continue;
                } else if (x > 0 && self.depth[floor_i - 1] > 0.02)
                    || (x + 1 < w && self.depth[floor_i + 1] > 0.02)
                {
                    s.y = h - 1;
                    s.floor_y = h - 1;
                    s.col_depth = 0.;
                    s.initial = 0.;
                    s.height = 0.;
                    s.low = 0.;
                    let mut add_cap = FULL;
                    for uy in (h.saturating_sub(3)..h - 1).rev() {
                        if solid[(uy * w + x) / 2] != 0 || self.depth[uy * w + x] > 0. {
                            break;
                        }
                        add_cap += FULL;
                    }
                    s.high = add_cap;
                    continue;
                }
            }

            // Otherwise, locate any deep multi-row perched basin (`depth > FULL`) above a shelf.
            for y in self.first..h.saturating_sub(1) {
                let i = y * w + x;
                if solid[i / 2] != 0 {
                    continue;
                }
                let amount = self.depth[i];
                if amount <= 0. || self.depth[i + w] < FULL - 0.08 {
                    continue;
                }
                let mut floor_y = y;
                let mut col = amount;
                while floor_y + 1 < h {
                    let bi = (floor_y + 1) * w + x;
                    if solid[bi / 2] != 0 || self.depth[bi] < FULL - 0.08 {
                        break;
                    }
                    floor_y += 1;
                    col += self.depth[bi];
                }
                let base_floor = (h - 1 - floor_y) as f32 * FULL;
                let height = base_floor + col;
                s.y = y;
                s.floor_y = floor_y;
                s.col_depth = col;
                s.initial = height;
                s.height = height;
                s.low = height - col.min(2.5 * FULL);
                let mut add_cap = (FULL - amount).max(0.);
                for uy in (y.saturating_sub(2)..y).rev() {
                    if solid[(uy * w + x) / 2] != 0 || self.depth[uy * w + x] > 0. {
                        break;
                    }
                    add_cap += FULL;
                }
                s.high = height + add_cap;
                break;
            }
        }

        // Inject accumulated external impulses (splashes, waterfalls, moving walls,
        // underwater keystrokes, lightning blasts) directly into persistent surface flow.
        for x in 0..w - 1 {
            let imp = self.impulse[x];
            if imp != 0. {
                self.surface[x].flow = (self.surface[x].flow + imp).clamp(-3. * FULL, 3. * FULL);
                self.impulse[x] = 0.;
            }
        }
        self.impulse[w - 1] = 0.;

        let wind = self.wind;
        let tick = self.tick as f32;
        let wind_shear = if wind.abs() > 0.05 {
            0.0042 * wind * wind.abs()
        } else {
            0.
        };

        // Six progressive sub-steps: shallow films (< 3.5 dots) advance on sub-step 0
        // while deeper basins participate in proportionally more sub-steps (`c ~ sqrt(g*D)`),
        // eliminating any discontinuous jump at the one-row boundary.
        for sub in 0..6 {
            let min_depth = sub as f32 * 3.5;
            for x in 0..w - 1 {
                let b = self.surface[x + 1];
                let h_left = if x > 0 && self.surface[x - 1].y < h {
                    Some(self.surface[x - 1].height)
                } else {
                    None
                };
                let h_right = if x + 2 < w && self.surface[x + 2].y < h {
                    Some(self.surface[x + 2].height)
                } else {
                    None
                };
                let a = &mut self.surface[x];
                let connected = a.y < h
                    && b.y < h
                    && ((a.y <= b.floor_y + 1 && b.y <= a.floor_y + 1 && a.y.abs_diff(b.y) <= 2)
                        || (a.rotating && b.rotating));
                if !connected {
                    a.flow = 0.;
                    continue;
                }
                let mean_d = 0.5 * (a.col_depth + b.col_depth);
                if mean_d <= min_depth {
                    continue;
                }
                let min = (a.height - a.high).max(b.low - b.height);
                let max = (a.height - a.low).min(b.high - b.height);
                let mut pressure = (a.height - b.height) + (a.potential - b.potential);

                // Fourth-order capillary surface tension dispersion & wind chop on free pools.
                if sub > 0 {
                    let hl = h_left.unwrap_or(a.height);
                    let hr = h_right.unwrap_or(b.height);
                    let capillary = -0.026 * (hl - 3. * a.height + 3. * b.height - hr);
                    pressure += capillary;
                    if wind_shear != 0. {
                        let chop = 0.0022 * wind * (x as f32 * 0.31 - tick * 0.24).sin();
                        pressure += wind_shear + chop;
                    }
                }

                // Depth-scaled gravity coefficient + viscous damping (higher in thin films).
                let g_eff = 0.24 + 0.19 * (mean_d / 12.).tanh();
                let damping = if mean_d < FULL { 0.965 } else { 0.985 };
                a.flow = (damping * a.flow + g_eff * pressure)
                    .clamp(0.5 * min.min(0.), 0.5 * max.max(0.));
            }

            // Apply active edge fluxes cleanly in a single pass.
            let mut prev_active_flow = 0.;
            for x in 0..w {
                let next_active_flow = if x + 1 < w {
                    let a = self.surface[x];
                    let b = self.surface[x + 1];
                    let connected = a.y < h
                        && b.y < h
                        && ((a.y <= b.floor_y + 1
                            && b.y <= a.floor_y + 1
                            && a.y.abs_diff(b.y) <= 2)
                            || (a.rotating && b.rotating));
                    if connected && 0.5 * (a.col_depth + b.col_depth) > min_depth {
                        a.flow
                    } else {
                        0.
                    }
                } else {
                    0.
                };
                if self.surface[x].y < h {
                    self.surface[x].height += prev_active_flow - next_active_flow;
                }
                prev_active_flow = next_active_flow;
            }
        }

        // Write net height changes back to `self.depth` while generating whitecap
        // foam where steep crests or strong colliding flows meet.
        for x in 0..w {
            let s = self.surface[x];
            if s.y == h {
                continue;
            }
            let mut delta = s.height - s.initial;
            if delta.abs() <= 1e-6 {
                continue;
            }
            if delta > 0. {
                for y in (0..=s.y).rev() {
                    let idx = y * w + x;
                    if solid[idx / 2] != 0 {
                        break;
                    }
                    let add = delta.min((FULL - self.depth[idx]).max(0.));
                    self.depth[idx] += add;
                    if add > 0. {
                        self.first = self.first.min(y);
                    }
                    delta -= add;
                    if delta <= 1e-5 {
                        break;
                    }
                }
            } else {
                let mut need = -delta;
                let limit_y = if s.rotating { h - 1 } else { s.floor_y };
                for y in s.y..=limit_y {
                    let idx = y * w + x;
                    if solid[idx / 2] != 0 {
                        break;
                    }
                    let take = need.min(self.depth[idx]);
                    self.depth[idx] -= take;
                    need -= take;
                    if need <= 1e-5 {
                        break;
                    }
                }
            }

            if s.flow.abs() > 1.35 || (wind.abs() > 0.65 && s.flow.abs() > 0.65) {
                self.add_foam(s.y, x, (s.flow.abs() * 0.14).min(0.45));
            }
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
        let mut mid_filling = false;
        for _ in 1..=82 {
            pool.step(w, h, &solid);
            let gap = &pool.depth[row + 16..row + 176];
            if gap[0] > 0. && gap[159] > 0. && gap[80] == 0. {
                mid_filling = true;
            }
        }
        assert!(mid_filling);
        assert!(pool.depth[row + 16..row + 176].iter().all(|d| *d > 3.9));
        assert!((pool.depth.iter().sum::<f32>() - volume).abs() < 0.1);
    }

    #[test]
    fn connected_u_tube_basins_equalize_under_submerged_barrier() {
        let mut pool = Pool::default();
        let (w, h) = (80, 20);
        let mut solid = vec![0; w * h / 2];
        // Build a solid barrier from row 2 down to row 15 in the middle (`cols 16..24`),
        // leaving an open underwater tunnel at rows 16..19!
        for y in 2..16 {
            solid[y * (w / 2) + 16..y * (w / 2) + 24].fill(2);
        }
        pool.step(w, h, &solid);
        // Fill left basin to 14 rows (56 dots) and right basin to 6 rows (24 dots).
        for x in 0..32 {
            pool.add(h - 1, x, 56.);
        }
        for x in 32..48 {
            pool.add(h - 1, x, 16.);
        }
        for x in 48..w {
            pool.add(h - 1, x, 24.);
        }
        pool.step(w, h, &solid);
        let initial_vol = pool.depth.iter().sum::<f32>();
        for _ in 0..220 {
            pool.step(w, h, &solid);
        }
        let col_height = |x: usize| (0..h).map(|y| pool.depth[y * w + x]).sum::<f32>();
        let left_h = col_height(8);
        let right_h = col_height(70);
        assert!(
            (left_h - right_h).abs() < 1.5,
            "U-tube failed to equalize: left={left_h}, right={right_h}"
        );
        assert!((pool.depth.iter().sum::<f32>() - initial_vol).abs() < 0.1);
    }

    #[test]
    fn ridges_on_sealed_shelves_settle_without_losing_water() {
        let (w, h) = (180, 62);
        let mut solid = vec![0; w * h / 2];
        for shelf in [22, 45] {
            solid[shelf * w / 2..(shelf + 1) * w / 2].fill(2);
        }
        for bottom in [true, false] {
            let mut pool = Pool::default();
            pool.step(w, h, &solid);
            if bottom {
                pool.depth[(h - 5) * w..].fill(FULL);
            }
            for x in 0..w {
                let ridge = 5 + (x % 60).abs_diff(30) / 4;
                let step = if x < w / 2 { 5 } else { 12 };
                for (shelf, height) in [(22, ridge), (45, step)] {
                    for y in shelf - height..shelf {
                        pool.depth[y * w + x] = FULL;
                    }
                }
            }
            pool.first = 10;
            let profile = |p: &Pool, shelf: usize| {
                let mut low = f32::MAX;
                let mut high = 0_f32;
                let mut total = 0.;
                for x in 0..w {
                    let rows = (shelf - 22..shelf).map(|y| p.depth[y * w + x]).sum::<f32>() / FULL;
                    low = low.min(rows);
                    high = high.max(rows);
                    total += rows;
                }
                (total, high - low)
            };
            let before = [22, 45].map(|y| profile(&pool, y));
            for _ in 0..120 {
                pool.step(w, h, &solid);
            }
            for (shelf, (initial, range)) in [22, 45].into_iter().zip(before) {
                let (total, spread) = profile(&pool, shelf);
                assert_eq!(range, 7.);
                assert!((total - initial).abs() < 0.1);
                assert!(spread < 0.5, "floor={bottom}, shelf {shelf}, spread {spread}");
            }
        }
    }
}
