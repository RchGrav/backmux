//! Two-dimensional hydrostatic pressure, communicating vessels, local
//! obstacle displacement, and head-driven porous glyph seepage.
use super::{FlowMode, Pool, FULL};

#[derive(Clone, Copy)]
struct Standpipe {
    x: usize,
    y: usize,
    comp: u16,
    head: f32,
    room_up: f32,
    room_down: f32,
    weight: f32,
    secondary: bool,
}

impl Pool {
    /// Push water displaced by newly appeared solid cells into immediate
    /// open neighbors instead of teleporting up the column or to bottom-right.
    pub(super) fn displace_obstacles(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if w == 0 || h == 0 || self.first >= h {
            return;
        }
        let mut queue = Vec::new();
        for y in self.first..h {
            for x in 0..w {
                let i = y * w + x;
                if solid[i / 2] == 0 || self.depth[i] <= 0. {
                    continue;
                }
                let mut excess = self.depth[i];
                self.depth[i] = 0.;
                self.flux[i] = 0.;
                // Outward lateral kick around the submerged obstacle.
                if x > 0 {
                    self.add_impulse(x - 1, -0.28 * excess.min(FULL));
                }
                if x + 1 < w {
                    self.add_impulse(x, 0.28 * excess.min(FULL));
                }
                // Local breadth-first search through open cells from (x, y).
                queue.clear();
                self.visit_stamp = self.visit_stamp.wrapping_add(1);
                if self.visit_stamp == 0 {
                    self.visited.fill(0);
                    self.visit_stamp = 1;
                }
                let stamp = self.visit_stamp;
                self.visited[i] = stamp;
                queue.push((x, y));
                let mut head_idx = 0;
                while head_idx < queue.len() && excess > 1e-5 {
                    let (cx, cy) = queue[head_idx];
                    head_idx += 1;
                    let ci = cy * w + cx;
                    if ci != i && solid[ci / 2] == 0 {
                        let room = (FULL - self.depth[ci]).max(0.);
                        if room > 0. {
                            let take = excess.min(room);
                            self.depth[ci] += take;
                            self.first = self.first.min(cy);
                            excess -= take;
                            if excess <= 1e-5 {
                                break;
                            }
                        }
                    }
                    if queue.len() >= 512 {
                        continue;
                    }
                    // Displaced water rises upward and sideways (`ny <= y`) toward
                    // the free surface rather than wrapping down into a wake below `y`.
                    let neighbors = [
                        (cx, cy.wrapping_sub(1), cy > 0),
                        (cx.wrapping_sub(1), cy, cx > 0),
                        (cx + 1, cy, cx + 1 < w),
                    ];
                    for (nx, ny, ok) in neighbors {
                        if !ok {
                            continue;
                        }
                        let ni = ny * w + nx;
                        if self.visited[ni] == stamp {
                            continue;
                        }
                        // Traverse only through open cells so water above a rising
                        // line never tunnels downward through the solid line itself.
                        if solid[ni / 2] == 0 {
                            self.visited[ni] = stamp;
                            queue.push((nx, ny));
                        }
                    }
                }
                // Fallback if a tiny sealed pocket had no nearby capacity:
                // place into nearest open cell scanning upward from y.
                if excess > 1e-5 {
                    for scan in (0..w * h).rev() {
                        if solid[scan / 2] != 0 {
                            continue;
                        }
                        let take = excess.min((FULL - self.depth[scan]).max(0.));
                        if take > 0. {
                            self.depth[scan] += take;
                            self.first = self.first.min(scan / w);
                            excess -= take;
                            if excess <= 1e-5 {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Shallow water runs off the ends of letters. Punctuation and rules
    /// can drip after wetting. Open drains and porous flow bypass the wait.
    pub(super) fn seep_porous(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        // Index from the floor so receding water drops the dry rows' ages.
        self.wet_steps.resize(h.saturating_sub(self.first + 1) * w, 0);
        if self.first + 1 >= h {
            return;
        }
        for x in 0..w {
            let mut head_above = 0_f32;
            for y in self.first..h - 1 {
                let src = y * w + x;
                let d = self.depth[src];
                let s = solid[(src + w) / 2];
                let age = &mut self.wet_steps[(h - 2 - y) * w + x];
                if solid[src / 2] != 0 || d <= 0. {
                    *age = 0;
                    head_above = 0.;
                    continue;
                }
                head_above += d;
                if s == 0 || s == 2 {
                    *age = 0;
                    continue;
                }
                // A newly moved bar needs time to wet before it can drip.
                // Deep water saturates it faster. Stagger neighboring drips.
                let pressure = (head_above - 3.5 * FULL).clamp(0., 6.);
                *age = age.saturating_add(1 + (2. * pressure) as u8);
                let delay = (if s == 3 { 64 } else { 96 }) + ((x * 37 + y * 13) % 64) as u8;
                let rate = if self.draining || self.drain_mode == super::DrainMode::Open {
                    if s == 3 { 0.34 } else { 0.24 }
                } else if self.flow_mode == FlowMode::Porous {
                    if s == 3 {
                        0.22 + 0.015 * head_above
                    } else {
                        0.08 + 0.012 * head_above
                    }
                } else if s == 3 && head_above > 4.2 {
                    0.045 * (head_above - 4.2).min(6.)
                } else if s == 1 && pressure == 0. {
                    // Only long-soaked letters release a pendant drop. Give
                    // runoff time to find a gap first.
                    if *age >= 220 && (self.tick as usize + 7 * x + y).is_multiple_of(6) { 0.18 } else { 0. }
                } else if *age >= delay {
                    0.012 + 0.003 * head_above + 0.045 * pressure
                } else {
                    0.
                };
                if rate <= 0. {
                    head_above = 0.;
                    continue;
                }
                // Find the underside of this contiguous porous text stack.
                let mut dst_y = y + 2;
                while dst_y < h && matches!(solid[(dst_y * w + x) / 2], 1 | 3 | 4) {
                    dst_y += 1;
                }
                if dst_y >= h || solid[(dst_y * w + x) / 2] != 0 {
                    head_above = 0.;
                    continue;
                }
                let dst = dst_y * w + x;
                // A slow leak builds a pendant drop before release. Stagger
                // neighboring columns so a damp rule does not shed a sheet.
                let rate = if rate < 0.08 && dst_y + 1 < h && self.depth[dst] < 0.15 {
                    if !(self.tick as usize + x * 5 + y).is_multiple_of(8) {
                        head_above = 0.;
                        continue;
                    }
                    rate * 8.
                } else {
                    rate
                };
                let seep = self.depth[src].min(rate).min((FULL - self.depth[dst]).max(0.));
                if seep > 0. {
                    self.depth[src] -= seep;
                    // If open air extends below `dst_y`, detach a pendant drip parcel;
                    // otherwise wet `dst` directly.
                    let air_below = dst_y + 1 < h
                        && solid[((dst_y + 1) * w + x) / 2] == 0
                        && self.depth[dst] < 0.15
                        && self.depth[dst + w] < 0.25;
                    if air_below && !self.draining {
                        self.spawn_drip(x, dst_y, seep);
                    } else {
                        self.depth[dst] += seep;
                        self.first = self.first.min(dst_y);
                    }
                }
                head_above = 0.;
            }
        }
    }

    /// Equalize connected basins across submerged channels (communicating
    /// vessels / U-tubes) and refill underwater scroll pockets by hydrostatic head.
    pub(super) fn equalize_pressure(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if w < 2 || h < 2 || self.first >= h {
            return;
        }
        let n = w * h;
        self.comp.clear();
        self.comp.resize(n, 0);
        self.dist.clear();
        self.dist.resize(n, 0);
        self.surge.resize(w, 0.);

        let is_full = |depth: &[f32], idx: usize| solid[idx / 2] == 0 && depth[idx] >= FULL - 0.06;

        // 1. Label 4-connected components of submerged FULL liquid cells.
        let mut comp_id: u16 = 0;
        let mut queue = Vec::new();
        for y in self.first..h {
            for x in 0..w {
                let start = y * w + x;
                if self.comp[start] != 0 || !is_full(&self.depth, start) {
                    continue;
                }
                if comp_id == u16::MAX - 1 {
                    break;
                }
                comp_id += 1;
                self.comp[start] = comp_id;
                queue.clear();
                queue.push(start);
                let mut q = 0;
                while q < queue.len() {
                    let cur = queue[q];
                    q += 1;
                    let (cx, cy) = (cur % w, cur / w);
                    let d_next = self.dist[cur].saturating_add(1);
                    let adj = [
                        (cur.wrapping_sub(1), cx > 0),
                        (cur + 1, cx + 1 < w),
                        (cur.wrapping_sub(w), cy > self.first),
                        (cur + w, cy + 1 < h),
                    ];
                    for (ni, ok) in adj {
                        if ok && self.comp[ni] == 0 && is_full(&self.depth, ni) {
                            self.comp[ni] = comp_id;
                            self.dist[ni] = d_next;
                            queue.push(ni);
                        }
                    }
                }
            }
        }
        if comp_id == 0 {
            return;
        }

        // 2. Collect free-surface standpipes connected to each submerged component,
        //    and feed underwater cavities (such as vacated scrolling-text lines)
        //    at hydrostatic speed proportional to sqrt(head).
        let mut pipes: Vec<Standpipe> = Vec::with_capacity(w);
        let mut comp_head_sum = vec![0_f64; comp_id as usize + 1];
        let mut comp_weight_sum = vec![0_f64; comp_id as usize + 1];
        let mut previous = vec![None::<(usize, usize)>; comp_id as usize + 1];
        let mut needs_pressure = vec![false; comp_id as usize + 1];

        for x in 0..w {
            if self.vortex.contains(x) {
                continue;
            }
            let mut secondary = false;
            let mut y = self.first;
            while y < h {
                let i = y * w + x;
                if solid[i / 2] != 0 {
                    y += 1;
                    continue;
                }
                let c = self.comp[i];
                if c != 0 {
                    let top_full = y;
                    while y + 1 < h && self.comp[(y + 1) * w + x] == c {
                        y += 1;
                    }
                    let (sy, amount, room_up) = if top_full > 0 && solid[(i - w) / 2] == 0 {
                        let above = self.depth[i - w];
                        let extra_up = if top_full >= 2
                            && solid[(i - 2 * w) / 2] == 0
                            && self.depth[i - 2 * w] == 0.
                        {
                            FULL
                        } else {
                            0.
                        };
                        (top_full - 1, above, (FULL - above) + extra_up)
                    } else if top_full == 0 {
                        (0, FULL, 0.)
                    } else {
                        y += 1;
                        continue;
                    };
                    let ledge = y + 1 < h && solid[((y + 1) * w + x) / 2] != 0;
                    // A covered pocket beneath a submerged line has no free surface.
                    if secondary && (!ledge || top_full < 2 || self.depth[i - 2 * w] > 0.
                        || solid[(i - 2 * w) / 2] != 0) {
                        y += 1;
                        continue;
                    }
                    let base = (h - 1 - sy) as f32 * FULL;
                    let head = base + amount;
                    let room_down = ((y + 1 - top_full) as f32 * FULL + amount).min(2.5 * FULL);
                    let resistance = 1. + 0.035 * (self.dist[top_full * w + x] as f32).min(120.);
                    let weight = 1. / resistance;
                    pipes.push(Standpipe {
                        x,
                        y: sy,
                        comp: c,
                        head,
                        room_up,
                        room_down,
                        weight,
                        secondary,
                    });
                    let cid = c as usize;
                    // The wave solver tracks one pool per column. It skips
                    // other shelves and steps higher than two rows. Transfer
                    // water within each connected component in those cases.
                    if let Some((px, py)) = previous[cid] {
                        needs_pressure[cid] |= px + 1 != x || py.abs_diff(sy) > 2;
                    }
                    previous[cid] = Some((x, sy));
                    needs_pressure[cid] |= ledge && (secondary || self.depth[(h - 1) * w + x] > 0.);
                    comp_head_sum[cid] += (head * weight) as f64;
                    comp_weight_sum[cid] += weight as f64;
                    if !ledge {
                        break;
                    }
                    secondary = true;
                }
                y += 1;
            }
        }

        // 3. Equalize connected surfaces across barriers and above floor pools.
        let mut comp_pos = vec![0_f64; comp_id as usize + 1];
        let mut comp_neg = vec![0_f64; comp_id as usize + 1];
        let mut deltas = vec![0_f32; pipes.len()];

        for (idx, p) in pipes.iter().enumerate() {
            let cid = p.comp as usize;
            // Only the first surface carries column momentum between steps.
            let mut local = 0.;
            let surge = if p.secondary { &mut local } else { &mut self.surge[p.x] };
            if !needs_pressure[cid] || comp_weight_sum[cid] <= 1e-6 {
                *surge *= 0.5;
                continue;
            }
            let mean_head = (comp_head_sum[cid] / comp_weight_sum[cid]) as f32;
            let diff = mean_head - p.head;
            if diff.abs() < 0.04 {
                *surge *= 0.7;
                continue;
            }
            let v = 0.78 * *surge + 0.16 * p.weight * diff;
            let clamped = v.clamp(-0.65 * p.room_down, 0.65 * p.room_up);
            *surge = clamped;
            deltas[idx] = clamped;
            if clamped > 0. {
                comp_pos[cid] += clamped as f64;
            } else if clamped < 0. {
                comp_neg[cid] += (-clamped) as f64;
            }
        }

        // Scale positive and negative standpipe transfers per component so
        // total liquid volume is conserved to floating-point precision.
        for (idx, p) in pipes.iter().enumerate() {
            let cid = p.comp as usize;
            let pos = comp_pos[cid];
            let neg = comp_neg[cid];
            let common = pos.min(neg);
            if common <= 1e-6 {
                continue;
            }
            let d = deltas[idx];
            let scaled = if d > 0. {
                d * (common / pos) as f32
            } else if d < 0. {
                d * (common / neg) as f32
            } else {
                0.
            };
            if scaled.abs() > 1e-5 {
                self.apply_column_delta(solid, p.x, p.y, scaled);
            }
        }

        // 4. Hydrostatic cavity refill under scrolled/cleared submerged obstacles.
        self.refill_submerged_cavities(solid, &comp_head_sum, &comp_weight_sum);
    }

    pub(super) fn apply_column_delta(
        &mut self,
        solid: &[u8],
        x: usize,
        surf_y: usize,
        mut delta: f32,
    ) -> f32 {
        let (w, h) = (self.w, self.h);
        let mut applied = 0_f32;
        if delta > 0. {
            for y in (0..=surf_y.min(h - 1)).rev() {
                let i = y * w + x;
                if solid[i / 2] != 0 {
                    break;
                }
                let add = delta.min((FULL - self.depth[i]).max(0.));
                if add > 0. {
                    self.depth[i] += add;
                    self.first = self.first.min(y);
                    delta -= add;
                    applied += add;
                }
                if delta <= 1e-5 {
                    break;
                }
            }
        } else if delta < 0. {
            let mut need = -delta;
            for y in surf_y..h {
                let i = y * w + x;
                if solid[i / 2] != 0 {
                    break;
                }
                let take = need.min(self.depth[i]);
                if take > 0. {
                    self.depth[i] -= take;
                    need -= take;
                    applied -= take;
                }
                if need <= 1e-5 {
                    break;
                }
            }
        }
        applied
    }

    fn refill_submerged_cavities(
        &mut self,
        solid: &[u8],
        comp_head_sum: &[f64],
        comp_weight_sum: &[f64],
    ) {
        let (w, h) = (self.w, self.h);
        for y in self.first.max(1)..h {
            let base = y * w;
            let mut x = 0;
            while x < w {
                let i = base + x;
                let under_roof = solid[i / 2] == 0 && solid[(i - w) / 2] != 0;
                if !under_roof {
                    x += 1;
                    continue;
                }
                let start = x;
                let mut needs_water = false;
                while x < w && solid[(base + x) / 2] == 0 && solid[(base + x - w) / 2] != 0 {
                    needs_water |= self.depth[base + x] < FULL - 0.01;
                    x += 1;
                }
                if !needs_water {
                    continue;
                }
                let elev = (h - 1 - y) as f32 * FULL;
                // Feed from left and right wet flanks driven by actual hydrostatic head.
                if start > 0 {
                    let left_cell = base + start - 1;
                    let cid = self.comp[left_cell] as usize;
                    let head = if cid != 0 && comp_weight_sum[cid] > 0. {
                        (comp_head_sum[cid] / comp_weight_sum[cid]) as f32
                    } else if solid[(left_cell - w) / 2] == 0 {
                        elev + FULL + self.depth[left_cell - w]
                    } else {
                        elev
                    };
                    let over = (head - elev).max(0.);
                    if over > 0.2 && solid[(left_cell - w) / 2] == 0 {
                        let rate = (0.65 * over.sqrt()).clamp(FULL, 1.45 * FULL);
                        self.feed_cavity_from_column(solid, start - 1, y, rate, base + start..base + x, true);
                    }
                }
                if x < w {
                    let right_cell = base + x;
                    let cid = self.comp[right_cell] as usize;
                    let head = if cid != 0 && comp_weight_sum[cid] > 0. {
                        (comp_head_sum[cid] / comp_weight_sum[cid]) as f32
                    } else if solid[(right_cell - w) / 2] == 0 {
                        elev + FULL + self.depth[right_cell - w]
                    } else {
                        elev
                    };
                    let over = (head - elev).max(0.);
                    if over > 0.2 && solid[(right_cell - w) / 2] == 0 {
                        let rate = (0.65 * over.sqrt()).clamp(FULL, 1.45 * FULL);
                        self.feed_cavity_from_column(
                            solid,
                            x,
                            y,
                            rate,
                            (base + start..base + x).rev(),
                            false,
                        );
                    }
                }
            }
        }
    }

    fn feed_cavity_from_column(
        &mut self,
        solid: &[u8],
        donor_x: usize,
        cavity_y: usize,
        max_rate: f32,
        targets: impl Iterator<Item = usize>,
        from_left: bool,
    ) {
        let (w, h) = (self.w, self.h);
        // Find top wet sample of `donor_x` above `cavity_y` so draining the donor
        // lowers its free surface instead of punching an underwater hole.
        let Some(top_y) = (self.first..cavity_y)
            .find(|&ry| solid[(ry * w + donor_x) / 2] == 0 && self.depth[ry * w + donor_x] > 0.01)
        else {
            return;
        };
        let mut available = 0_f32;
        for ry in top_y..cavity_y {
            let idx = ry * w + donor_x;
            if solid[idx / 2] != 0 {
                break;
            }
            available += self.depth[idx];
        }
        let mut budget = available.min(max_rate);
        if budget <= 0.01 {
            return;
        }
        let mut moved = 0_f32;
        for dst in targets {
            if budget <= 1e-4 {
                break;
            }
            if dst + w < w * h && solid[(dst + w) / 2] == 0 && self.depth[dst + w] < FULL - 0.1 {
                break;
            }
            let take = budget.min((FULL - self.depth[dst]).max(0.));
            if take > 0. {
                self.depth[dst] += take;
                self.first = self.first.min(cavity_y);
                budget -= take;
                moved += take;
            }
        }
        if moved > 0. {
            let _ = self.apply_column_delta(solid, donor_x, top_y, -moved);
            if moved > 1.2 {
                let bx = if from_left {
                    donor_x as f32 + 0.4
                } else {
                    donor_x as f32 + 0.6
                };
                self.spawn_bubble(bx, (cavity_y * 4) as f32 - 0.5);
            }
        }
    }
}
