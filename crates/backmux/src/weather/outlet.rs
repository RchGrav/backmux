//! Multi-basin free-position floor outlets and obstacle-resilient vortex funnels.
//! Physical drains open automatically at the deepest, clearest positions in each
//! enclosed floor basin while aggregating discharge into the seven-cell bar button.
use super::waterfall::WFX_STREAM;
use super::dividers::Divider;
use super::{DrainMode, FlowMode, Pool, FULL};

const LANES: usize = 14;
const MAX_REACH: usize = 21;
const MIN_REACH: usize = 7;
const GRAVITY: f32 = 0.0065;
const RADIUS: f32 = 3.0;
const MAX_SPEED: f32 = 0.96;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct Outlet {
    pub left: i32,
    pub head: f32,
    pub flow: f32,
    pub opening: f32,
    pub stream: [[u8; LANES]; 4],
    pub travel: [f32; LANES],
}

#[derive(Default, Clone, Copy)]
pub(super) struct Vortex {
    axis: usize,
    reach: usize,
    head: f32,
    circulation: f32,
    phase: f32,
}

#[derive(Clone, Copy, Default)]
pub(super) struct DrainSite {
    pub floor_y: usize,
    pub left_col: usize,
    pub width_cols: usize,
    pub head: f32,
    pub reach: usize,
    pub score: f32,
}

impl Vortex {
    pub(super) fn axis(&self) -> usize {
        self.axis
    }

    pub(super) fn decay(&mut self) {
        self.circulation *= 0.94;
        if self.circulation < 0.005 {
            *self = Self::default();
        }
    }

    pub(super) fn contains(&self, x: usize) -> bool {
        let r = self.reach.max(MIN_REACH);
        self.axis >= r && (self.axis - r..self.axis + r).contains(&x)
    }

    pub(super) fn surface_edge(&self, x: usize, rows: usize) -> bool {
        self.contains(x) && self.contains(x + 1) && rows as f32 * FULL <= self.head + 2. * FULL
    }

    pub(super) fn potential(&self, x: usize) -> f32 {
        if self.axis == 0 || self.reach == 0 {
            return 0.;
        }
        let r = x as f32 + 0.5 - self.axis as f32;
        let rc2 = RADIUS * RADIUS;
        let reach_f = self.reach as f32;
        self.circulation.powi(2) / (2. * GRAVITY)
            * (1. / (r * r + rc2) - 1. / (reach_f * reach_f + rc2)).max(0.)
    }

    pub(super) fn vented(&self, x: usize, rows: usize) -> bool {
        self.axis != 0
            && (x == self.axis || x + 1 == self.axis)
            && rows as f32 * FULL <= self.head + FULL
            && self.potential(x) >= 0.70 * self.head
    }
}

impl Pool {
    /// Measure contiguous water column resting on `floor_y` at half-column `x`.
    fn column_at(&self, solid: &[u8], floor_y: usize, x: usize) -> (f32, usize) {
        let mut depth = 0.;
        let mut top_y = floor_y;
        for y in (0..=floor_y).rev() {
            let i = y * self.w + x;
            if solid[i / 2] != 0 || self.depth[i] == 0. {
                break;
            }
            top_y = y;
            depth += self.depth[i].min(FULL);
        }
        (depth, top_y)
    }

    pub(super) fn column(&self, solid: &[u8], x: usize) -> f32 {
        if self.h == 0 {
            0.
        } else {
            self.column_at(solid, self.h - 1, x).0
        }
    }

    /// Evaluate vortex head and unobstructed shoulder reach (`MIN_REACH..=MAX_REACH`)
    /// around `axis` on `floor_y`. Nearby text narrows the reach instead of
    /// killing the funnel outright unless the throat itself is blocked.
    pub(super) fn head_and_reach(
        &self,
        solid: &[u8],
        floor_y: usize,
        axis: usize,
        running: bool,
    ) -> Option<(f32, usize)> {
        if floor_y < 6 || axis < MIN_REACH || axis + MIN_REACH > self.w {
            return None;
        }
        let max_r = MAX_REACH.min(axis).min(self.w - axis);
        let mut best_reach = 0;
        let mut best_head = 0_f32;

        // Try widest clear shoulder first, gracefully narrowing down to `MIN_REACH`.
        for reach in (MIN_REACH..=max_r).rev() {
            let start = axis - reach;
            let end = axis + reach;
            let mut low = f32::MAX;
            let mut high = 0_f32;
            let mut sum = 0.;
            let mut count = 0;
            let core_skip = (reach / 4).max(2);
            for x in start..end {
                if running && (start + core_skip..end - core_skip).contains(&x) {
                    continue;
                }
                let (depth, _) = self.column_at(solid, floor_y, x);
                low = low.min(depth);
                high = high.max(depth);
                sum += depth;
                count += 1;
            }
            if count == 0 {
                continue;
            }
            let min_depth = if running {
                8.
            } else {
                22_f32.max((floor_y + 1) as f32 * 0.72)
            };
            if low < min_depth || high - low > 10. {
                continue;
            }
            let top = (floor_y + 1).saturating_sub((high / FULL).ceil() as usize + 1);
            let mut clear = true;
            for y in top..=floor_y {
                let base = y * (self.w / 2);
                if solid[base + start / 2..base + end.div_ceil(2)]
                    .iter()
                    .any(|&v| v != 0)
                {
                    clear = false;
                    break;
                }
            }
            if clear {
                best_reach = reach;
                best_head = sum / count as f32;
                break;
            }
        }
        (best_reach >= MIN_REACH).then_some((best_head, best_reach))
    }

    /// The open place on the floor under the bar's button, or the nearest one
    /// when text stands right there.
    fn under_button(&self, solid: &[u8], button: usize) -> Option<usize> {
        let cols = self.w / 2;
        let floor = &solid[(self.h - 1) * cols..self.h * cols];
        (0..=cols.checked_sub(7)?)
            .filter(|c| floor[*c..c + 7].iter().all(|s| *s == 0))
            .min_by_key(|c| c.abs_diff(button))
    }

    /// The button's own place comes first. Every other wet floor basin, which
    /// cannot reach that one, gets the most effective position in it.
    fn select_drain_sites(&self, solid: &[u8], preferred_left: usize, button: Option<usize>, lines: &[Divider]) -> Vec<DrainSite> {
        let cols = self.w / 2;
        let h = self.h;
        if cols == 0 || h == 0 {
            return Vec::new();
        }
        // A permeable split still hides the throat under its handle.
        // Prefer a visible funnel without changing the water collision mask.
        let visible = |axis: usize| lines.iter().all(|d| {
            d.vertical == 0 || (d.at as usize * 2 + 1).abs_diff(axis) > MIN_REACH
        });
        let mut floors = Vec::with_capacity(4);
        floors.push(h - 1);

        // In per-pane containment mode, horizontal divider walls (`solid == 2`)
        // act as sealed floors for upper panes, so each upper pane gets its own
        // floor drain when draining is active!
        if self.flow_mode == FlowMode::Pane && h >= 4 {
            for y in 2..h - 1 {
                let row_base = y * cols;
                let wall_cols = solid[row_base..row_base + cols]
                    .iter()
                    .filter(|&&s| s == 2)
                    .count();
                if wall_cols >= 6 {
                    floors.push(y - 1);
                }
            }
        }

        let mut sites = Vec::new();
        for floor_y in floors {
            let is_divider_floor = floor_y + 1 < h;
            let mut c = 0;
            while c < cols {
                let open_cell = solid[floor_y * cols + c] == 0
                    && (!is_divider_floor || solid[(floor_y + 1) * cols + c] == 2);
                if !open_cell {
                    c += 1;
                    continue;
                }
                let span_l = c;
                while c < cols
                    && solid[floor_y * cols + c] == 0
                    && (!is_divider_floor || solid[(floor_y + 1) * cols + c] == 2)
                {
                    c += 1;
                }
                let span_r = c;
                let span_w = span_r - span_l;
                if span_w == 0 {
                    continue;
                }
                // Check if this floor span holds any water at all.
                let has_water = (2 * span_l..2 * span_r)
                    .any(|x| self.depth[floor_y * self.w + x] > 0.005);
                if !has_water {
                    continue;
                }

                let width_cols = 7.min(span_w);
                let wet = |c: &usize| (2 * c..2 * (c + 7)).any(|x| self.column_at(solid, floor_y, x).0 > 0.02);
                if let Some(left_col) = button.filter(|b| !is_divider_floor && (span_l..span_r).contains(b) && wet(b)) {
                    let axis = 2 * left_col + width_cols;
                    let running = self.vortex.axis == axis;
                    let (head, reach) = self.head_and_reach(solid, floor_y, axis, running).unwrap_or((0., 0));
                    sites.push(DrainSite { floor_y, left_col, width_cols, head, reach, score: f32::MAX });
                    continue;
                }
                // Keep an already-open outlet anchored inside this basin span while
                // it still has water, so a developing funnel never wanders sideways.
                if let Some(prev) = self.active_drains.iter().copied().find(|s| {
                    s.floor_y == floor_y
                        && s.width_cols == width_cols
                        && visible(2 * s.left_col + width_cols)
                        && s.left_col >= span_l
                        && s.left_col + width_cols <= span_r
                        && (2 * s.left_col..2 * (s.left_col + width_cols))
                            .any(|x| self.column_at(solid, floor_y, x).0 > 0.02)
                }) {
                    let axis = 2 * prev.left_col + width_cols;
                    let running = !is_divider_floor
                        && self.vortex.axis != 0
                        && self.vortex.axis == axis;
                    let (v_head, v_reach) = if width_cols == 7 && !is_divider_floor {
                        self.head_and_reach(solid, floor_y, axis, running)
                            .unwrap_or((0., 0))
                    } else {
                        (0., 0)
                    };
                    let mean_depth: f32 = (0..2 * width_cols)
                        .map(|l| self.column_at(solid, floor_y, 2 * prev.left_col + l).0)
                        .sum::<f32>()
                        / (2 * width_cols) as f32;
                    sites.push(DrainSite {
                        head: v_head,
                        reach: v_reach,
                        score: mean_depth + 0.85 * v_head + 0.45 * v_reach as f32 + 25.,
                        ..prev
                    });
                    if sites.len() >= 8 {
                        break;
                    }
                    continue;
                }

                let mut best: Option<DrainSite> = None;

                for cand in span_l..=(span_r - width_cols) {
                    let axis = 2 * cand + width_cols;
                    let mut depth_sum = 0_f32;
                    let mut wet_lanes = 0_u32;
                    for lane in 0..(2 * width_cols) {
                        let d = self.column_at(solid, floor_y, 2 * cand + lane).0;
                        if d > 0.005 {
                            wet_lanes += 1;
                        }
                        depth_sum += d;
                    }
                    if wet_lanes == 0 {
                        continue;
                    }
                    let mean_depth = depth_sum / (2 * width_cols) as f32;
                    let running = !is_divider_floor
                        && self.vortex.axis != 0
                        && self.vortex.axis.abs_diff(axis) <= 2;
                    let vortex_info = if width_cols == 7 && !is_divider_floor {
                        self.head_and_reach(solid, floor_y, axis, running)
                    } else {
                        None
                    };
                    let (v_head, v_reach) = vortex_info.unwrap_or((0., 0));

                    // Score combines water depth, unobstructed vortex capability,
                    // hysteresis stability for an active vortex, centering in the basin,
                    // and a gentle tie-breaker toward the button column.
                    let center = (span_l + span_r) as f32 * 0.5;
                    let cand_center = cand as f32 + width_cols as f32 * 0.5;
                    let center_bias = 1.0 - (cand_center - center).abs() / (span_w as f32 + 1.);
                    let hysteresis = if running { 18.0 } else { 0. };
                    let button_bias = 0.25 / (1. + cand.abs_diff(preferred_left) as f32);
                    let score = mean_depth
                        + 0.85 * v_head
                        + 0.45 * v_reach as f32
                        + hysteresis
                        + 0.35 * center_bias
                        + button_bias
                        - self.ocean.as_ref().map_or(0., |o| o.outlet_penalty(axis, v_reach.max(MIN_REACH)))
                        - if visible(axis) { 0. } else { 1000. };

                    if best.is_none_or(|b| score > b.score) {
                        best = Some(DrainSite {
                            floor_y,
                            left_col: cand,
                            width_cols,
                            head: v_head,
                            reach: v_reach,
                            score,
                        });
                    }
                }
                if let Some(site) = best {
                    sites.push(site);
                    if sites.len() >= 8 {
                        break;
                    }
                }
            }
        }
        sites
    }

    pub(super) fn should_auto_drain(&mut self, solid: &[u8]) -> bool {
        match self.drain_mode {
            DrainMode::Manual | DrainMode::Soil => {
                self.auto_draining = false;
                false
            }
            DrainMode::Open => {
                self.auto_draining = self.has_water();
                self.auto_draining
            }
            DrainMode::Overflow => {
                if self.h == 0 || self.w == 0 {
                    self.auto_draining = false;
                    return false;
                }
                let high_thresh = (self.h as f32 * FULL * 0.28).max(8.0);
                let low_thresh = (self.h as f32 * FULL * 0.19).max(5.0);
                let mut peak = 0_f32;
                for x in (0..self.w).step_by(2) {
                    peak = peak.max(self.column(solid, x));
                }
                if self.auto_draining {
                    if peak <= low_thresh {
                        self.auto_draining = false;
                    }
                } else if peak >= high_thresh {
                    self.auto_draining = true;
                }
                self.auto_draining
            }
        }
    }

    #[cfg(test)]
    pub(super) fn discharge(&mut self, solid: &[u8], d: Outlet) -> Outlet {
        self.discharge_around(solid, d, &[])
    }

    fn discharge_around(&mut self, solid: &[u8], mut d: Outlet, lines: &[Divider]) -> Outlet {
        let auto = self.should_auto_drain(solid);
        if (d.left < 1 && !auto) || self.w < 4 || self.h == 0 {
            self.vortex = Vortex::default();
            self.active_drains.clear();
            return Outlet::default();
        }
        let pref_left = if d.left >= 1 {
            (d.left as usize).min((self.w / 2).saturating_sub(1))
        } else {
            (self.w / 4).saturating_sub(3)
        };
        let button = if d.left >= 1 && self.ocean.is_none() { self.under_button(solid, pref_left) } else { None };
        let mut sites = self.select_drain_sites(solid, pref_left, button, lines);
        // Puddles that cannot reach the button drain where they stand.
        for s in sites.iter_mut().filter(|s| button.is_some_and(|b| s.left_col != b)) {
            (s.head, s.reach) = (0., 0);
        }
        self.active_drains.clone_from(&sites);
        self.draining = true;
        if sites.is_empty() {
            self.vortex = Vortex::default();
            d.head = 0.;
            d.flow = 0.;
            d.stream.rotate_right(1);
            d.stream[0].fill(0);
            return d;
        }

        d.opening = (d.opening + 0.028).min(1.);
        d.flow = 0.;
        d.stream.rotate_right(1);
        d.stream[0].fill(0);

        // Pick primary site (highest score / vortex capability) for vortex spin.
        let primary_idx = sites
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.score.total_cmp(&b.1.score))
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        let primary = sites[primary_idx];
        let primary_axis = 2 * primary.left_col + primary.width_cols;
        d.head = primary.head;

        let mut primary_moment = 0_f32;
        let mut combined_lanes = [0_f32; LANES];

        for (s_idx, site) in sites.iter().enumerate() {
            let site_lanes = 2 * site.width_cols;
            let lane_offset = (LANES - site_lanes) / 2;
            let is_vortex_site = s_idx == primary_idx && site.head > 0.;

            for lane in 0..site_lanes {
                let x = 2 * site.left_col + lane;
                let floor_i = site.floor_y * self.w + x;
                let (col, top_y) = self.column_at(solid, site.floor_y, x);
                if col <= 0. {
                    continue;
                }
                // Physical Torricelli discharge: deeper columns drain faster without
                // any artificial boost when obstructed.
                let gravity = (2. * GRAVITY * col).sqrt();
                let film_assist = if is_vortex_site { 0. } else { 0.24 };
                let speed = (gravity + film_assist).min(MAX_SPEED);
                let out = if is_vortex_site {
                    // At an active vortex throat, drain from the floor lip so air
                    // can vent up the hollow core as circulation develops.
                    let take = self.depth[floor_i].min(speed * d.opening);
                    self.depth[floor_i] -= take;
                    take
                } else {
                    // Incompressible non-vortex drainage: lower the column from its
                    // free surface so no artificial void bubbles percolate underwater!
                    let want = col.min(speed * d.opening);
                    -self.apply_column_delta(solid, x, top_y, -want)
                };

                if out <= 0. {
                    continue;
                }
                d.flow += out;
                let bar_lane = (lane_offset + lane).min(LANES - 1);
                combined_lanes[bar_lane] += out;

                // Pull neighboring surface water gently inward toward each active outlet.
                let center_x = 2 * site.left_col + site.width_cols;
                if x < center_x && x > 0 {
                    self.add_impulse(x - 1, 0.08 * out);
                } else if x >= center_x && x + 1 < self.w {
                    self.add_impulse(x, -0.08 * out);
                }

                if is_vortex_site {
                    let radius = (lane as f32 + 0.5 - site_lanes as f32 * 0.5).abs();
                    primary_moment += out * radius * (gravity / MAX_SPEED).max(1.);
                }
            }
        }

        for (lane, &out) in combined_lanes.iter().enumerate() {
            d.stream[0][lane] = (out * (255. / MAX_SPEED)).round().clamp(0., 255.) as u8;
            d.travel[lane] = (d.travel[lane] + out) % 16.;
        }

        if primary.head == 0. || (self.vortex.axis != 0 && self.vortex.axis.abs_diff(primary_axis) > 4)
        {
            self.vortex.circulation *= 0.72;
            if self.vortex.circulation < 0.01 {
                self.vortex = Vortex::default();
            }
        }
        if primary.head > 0. {
            self.vortex.axis = primary_axis;
            self.vortex.reach = primary.reach;
            self.vortex.head = primary.head;
            self.vortex.circulation += 0.082 * primary_moment / LANES as f32;
        }
        d
    }

    /// Project the near side of a spiral onto the terminal. Each tracer
    /// descends as the vortex turns. Its radius follows the measured air core.
    pub(super) fn draw_vortex(&mut self, solid: &[u8]) {
        let v = self.vortex;
        if !self.draining || v.circulation < 0.15 || v.axis >= self.w {
            return;
        }
        let turn = (v.circulation * 0.115).min(0.38);
        self.vortex.phase = (v.phase + turn) % std::f32::consts::TAU;
        let base = self.h * 4;
        let depth = (v.head as usize).min(base);
        for j in 0..depth / 3 {
            let offset = (3. * j as f32 + v.phase * 3. / std::f32::consts::TAU) as usize;
            let y = base - depth + offset;
            let angle = offset as f32 * 0.44 - v.phase + (j % 2) as f32 * std::f32::consts::PI;
            let dir = if angle.cos() > 0. { 1 } else { -1 };
            let mut r = 0;
            while r < v.reach {
                let x = (v.axis as isize + dir * r as isize) as usize;
                if x >= self.w || self.depth[y / 4 * self.w + x] > 0.5 {
                    break;
                }
                r += 1;
            }
            if r >= v.reach {
                continue;
            }
            let dx = angle.cos() * (r as f32 + 3.);
            let x = (v.axis as f32 + dx) as usize;
            if x < self.w && solid[(y / 4 * self.w + x) / 2] == 0 {
                let tone = (140. + 105. * angle.sin()) as u8;
                self.plot_wfx(x as i32, y as i32, WFX_STREAM, tone);
            }
        }
    }

    pub(super) fn has_water(&self) -> bool {
        !self.parcels.is_empty() || self.depth[self.first.min(self.h) * self.w..]
            .iter()
            .any(|&amount| amount >= 0.01)
    }
}

#[no_mangle]
extern "C" fn bm_pool_has_water(pool: &Pool) -> bool {
    pool.has_water()
}

#[no_mangle]
unsafe extern "C" fn bm_pool_discharge(
    pool: &mut Pool, solid: *const u8, d: Outlet, lines: *const Divider, count: usize,
) -> Outlet {
    let lines = if count == 0 { &[] } else { std::slice::from_raw_parts(lines, count) };
    let solid = std::slice::from_raw_parts(solid, pool.w / 2 * pool.h);
    pool.discharge_around(solid, d, lines)
}

#[test]
fn the_whirlpool_stays_under_the_button_behind_a_split() {
    let mut p = Pool::default();
    let solid = [0; 64 * 30];
    p.step(128, 30, &solid);
    for x in 0..128 { p.add(29, x, 72.); }
    p.step(128, 30, &solid);
    let mut d = Outlet { left: 29, ..Outlet::default() };
    let split = Divider { at: 32, vertical: 1, from: 0, to: 30 };
    let mut exposed = false;
    for _ in 0..95 {
        d = p.discharge_around(&solid, d, &[split]);
        p.step(128, 30, &solid);
        let axis = p.vortex.axis();
        if axis > 0 {
            assert_eq!(axis, 65);
            exposed |= p.depth[19 * 128 + axis] < 0.1 && d.flow > 0.;
        }
    }
    assert!(exposed);
}
