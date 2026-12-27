//! 33-point staged slow piles (class `D`, convex envelope `E`, 144-pass
//! `cave_in`) and excavation spray grains (class `O`).
use super::math::{
    approach, edge, make_debris_shape, round_js, sat, smooth, softmax_height, DebrisShape, SnowRng,
};
use super::terrain::LooseDrift;

#[derive(Clone, Copy, Debug)]
pub struct ExcavationGrain {
    pub shape: DebrisShape,
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub drag: f64,
    pub seconds_left: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HandKinematics {
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub at_ms: f64,
}

struct GroundPeak {
    at: f64,
    amp: f64,
    left: f64,
    right: f64,
}

const GROUND_PEAKS: [GroundPeak; 6] = [
    GroundPeak { at: 0.040, amp: 0.155, left: 0.220, right: 0.135 },
    GroundPeak { at: 0.335, amp: 0.062, left: 0.130, right: 0.075 },
    GroundPeak { at: 0.425, amp: 0.037, left: 0.060, right: 0.050 },
    GroundPeak { at: 0.560, amp: 0.006, left: 0.100, right: 0.100 },
    GroundPeak { at: 0.795, amp: 0.128, left: 0.115, right: 0.200 },
    GroundPeak { at: 0.972, amp: 0.190, left: 0.140, right: 0.160 },
];

const BOX_LOBES: [(f64, f64, f64); 3] = [
    (0.13, 0.27, 50.0),
    (0.43, 0.28, 68.0),
    (0.79, 0.33, 82.0),
];

pub fn playable_profile(x: f64, width: f64, t: f64) -> f64 {
    let a = x / width;
    let vals = [
        BOX_LOBES[0].2 * (1.0 - ((a - BOX_LOBES[0].0) / BOX_LOBES[0].1).powi(2)),
        BOX_LOBES[1].2 * (1.0 - ((a - BOX_LOBES[1].0) / BOX_LOBES[1].1).powi(2)),
        BOX_LOBES[2].2 * (1.0 - ((a - BOX_LOBES[2].0) / BOX_LOBES[2].1).powi(2)),
    ];
    let p = softmax_height(&vals, 15.0);
    let early = 44.0 + 4.0 * (x / 41.0 + 0.4).sin() + 4.0 * (x / 97.0 + 2.6).sin();
    let h = (p + (early - p) * 0.55 * (1.0 - t)) * t.powf(0.8);
    h * edge(x.min(width - 1.0 - x), 12.0 + h * 1.1)
}

pub fn ground_profile_factor(x: f64, width: f64) -> f64 {
    let mut vals = [0.0f64; 6];
    for (i, p) in GROUND_PEAKS.iter().enumerate() {
        let d = x / width - p.at;
        let sw = if d < 0.0 { p.left } else { p.right };
        vals[i] = 0.85 * p.amp * (-(d / sw).powi(2)).exp();
    }
    1.39 * (0.032 + softmax_height(&vals, 0.011)) / 0.23
}

/// Lower convex envelope rounding for staged curves (reference function `E`).
fn convex_envelope(stage: &mut [f64], curv: &[f64]) {
    let len = stage.len();
    if len < 3 {
        return;
    }
    let mut n = vec![0.0f64; len];
    for i in 2..len {
        n[i] = 2.0 * n[i - 1] - n[i - 2] + curv[i - 1];
    }
    let r: Vec<f64> = stage.iter().zip(&n).map(|(&s, &nv)| s + nv).collect();
    let slope = |a: usize, b: usize| (r[b] - r[a]) / (b - a) as f64;
    let mut pred = vec![0usize; len];
    for b in 1..len {
        let mut a = b - 1;
        while a > 0 && slope(pred[a], a) > slope(a, b) {
            a = pred[a];
        }
        pred[b] = a;
    }
    let mut b = len - 1;
    while b > 0 {
        let a = pred[b];
        let m = slope(a, b);
        for s in (a + 1)..b {
            stage[s] = r[a] + m * (s - a) as f64 - n[s];
        }
        b = a;
    }
}

/// 33-point staged snow pile (reference class `D`).
/// Stored stage-major (`stages_flat[stage * width + col]`) for L1 cache locality.
#[derive(Clone, Debug)]
pub struct StagedPile {
    pub width: usize,
    pub depth: Vec<f64>,
    pub stage: Vec<f64>,
    pub scale: Vec<f64>,
    pub fall_speed: Vec<f64>,
    pub cut_to: Vec<f64>,
    pub full_depth: Vec<f64>,
    pub(crate) max_depth: f64,
    pub(crate) max_depth_col: usize,
    pub(crate) has_cuts: bool,
    stages_flat: Vec<f64>,
}

impl StagedPile {
    pub fn new(width: usize, profile: impl Fn(usize, f64) -> f64, prev: Option<&Self>) -> Self {
        let mut stage = vec![0.0f64; width];
        let mut scale = vec![1.0f64; width];
        if let Some(p) = prev {
            for i in 0..width {
                let src = i as f64 * p.width as f64 / width as f64;
                let si = src.floor() as usize;
                let frac = src.fract();
                let a = p.stage.get(si).copied().unwrap_or(0.0);
                let b = p.stage.get(si + 1).copied().unwrap_or(a);
                stage[i] = a + (b - a) * frac;
                scale[i] = p.scale.get(si).copied().unwrap_or(1.0);
            }
        }
        let mut stages_flat = vec![0.0f64; 33 * width];
        let mut full_depth = Vec::with_capacity(width);
        for i in 0..width {
            let mut prev_val = 0.0f64;
            for r in 1..=32 {
                let val = (prev_val + 1e-4).max(profile(i, r as f64 / 32.0));
                stages_flat[r * width + i] = val;
                prev_val = val;
            }
            full_depth.push(prev_val);
        }
        let mut pile = Self {
            width,
            depth: vec![0.0; width],
            stage,
            scale,
            fall_speed: vec![0.0; width],
            cut_to: vec![f64::INFINITY; width],
            full_depth,
            max_depth: 0.0,
            max_depth_col: 0,
            has_cuts: false,
            stages_flat,
        };
        pile.round_dug_snow();
        pile.grow(0.0);
        pile
    }

    pub fn peak(&self, lo: usize, hi: usize) -> f64 {
        let lo = lo.min(self.width);
        let hi = hi.min(self.width);
        self.full_depth[lo..hi].iter().copied().fold(1.0f64, f64::max)
    }

    pub fn recompute_max(&mut self) {
        let mut best = 0.0f64;
        let mut best_col = 0usize;
        for (i, &d) in self.depth.iter().enumerate() {
            if d > best {
                best = d;
                best_col = i;
            }
        }
        self.max_depth = best;
        self.max_depth_col = best_col;
    }

    pub fn grow(&mut self, factor: f64) {
        let w = self.width;
        let mut best = 0.0f64;
        let mut best_col = 0usize;
        for i in 0..w {
            let st = self.stage[i] + (32.0 - self.stage[i]) * factor;
            self.stage[i] = st;
            let idx = (st.floor() as usize).min(31);
            let lo = self.stages_flat[idx * w + i];
            let hi = self.stages_flat[(idx + 1) * w + i];
            let d = self.scale[i] * (lo + (hi - lo) * (st - idx as f64));
            self.depth[i] = d;
            if d > best {
                best = d;
                best_col = i;
            }
        }
        self.max_depth = best;
        self.max_depth_col = best_col;
    }

    pub fn dig(&mut self, a: f64, b: f64, z: f64) {
        if z < -14.0 || self.width == 0 {
            return;
        }
        let lo = (a - 14.0).max(0.0) as usize;
        let hi = ((b + 14.0).max(0.0) as usize).min(self.width);
        let thresh = 0.5f64.max(z - 12.0);
        if lo >= hi || !self.depth[lo..hi].iter().any(|&d| d > thresh) {
            return;
        }
        // Outside this interval the curved tool lies above the tallest pile.
        let reach = 20.0 + self.max_depth.max(0.0) / 1.5;
        let start = (a - reach).max(0.0) as usize;
        let end = ((b + reach).ceil() as usize).min(self.width);
        for i in start..end {
            let fi = i as f64;
            let side = (a - 10.0 - fi).max(fi - b - 10.0).max(0.0);
            let cut = (z - 26.0).max(0.0) + 1.5 * (side.hypot(9.0) - 9.0);
            if cut < self.depth[i] {
                self.cut_to[i] = self.cut_to[i].min(cut);
                self.has_cuts = true;
            }
        }
    }

    pub fn spare(&mut self, center: f64, radius: f64, min_h: f64) {
        if !self.has_cuts {
            return;
        }
        for i in 0..self.width {
            let dist = ((i as f64 - center).abs() - radius).max(0.0);
            self.cut_to[i] = self.cut_to[i].max(min_h - 0.9 * dist);
        }
    }

    pub fn cave_in(&mut self, dt: f64, mut emit: impl FnMut(usize, f64, f64, f64)) {
        if !self.has_cuts {
            return;
        }
        let Some(first) = self.cut_to.iter().position(|v| v.is_finite()) else {
            self.has_cuts = false;
            return;
        };
        let last = self.cut_to.iter().rposition(|v| v.is_finite()).unwrap_or(first);
        let mut any_finite = false;
        for i in first..=last {
            if !self.cut_to[i].is_finite() {
                continue;
            }
            let rem = self.depth[i] - self.cut_to[i];
            self.fall_speed[i] += 4200.0 * dt;
            let step = rem.min((170.0 + self.fall_speed[i]) * dt);
            if step > 0.0 {
                emit(i, step, self.depth[i], rem * 0.7);
                self.depth[i] -= step;
            }
            if step >= rem {
                self.cut_to[i] = f64::INFINITY;
                self.fall_speed[i] = 0.0;
            } else {
                any_finite = true;
            }
        }
        self.has_cuts = any_finite;
        let s0 = first.saturating_sub(50).max(1);
        let s1 = (last + 50).min(self.width.saturating_sub(1));
        let mut act_lo = s0;
        let mut act_hi = s1;
        for _ in 0..144 {
            if act_lo >= act_hi {
                break;
            }
            let mut next_lo = usize::MAX;
            let mut next_hi = 0usize;
            let mut cur_hi = act_hi;
            let mut i = act_lo;
            while i < cur_hi {
                let lim = (self.depth[i - 1] + self.depth[i + 1]) * 0.5 + 0.012;
                if lim < self.depth[i] {
                    self.depth[i] = lim;
                    if next_lo == usize::MAX {
                        next_lo = i;
                    }
                    next_hi = i + 1;
                    if i + 1 == cur_hi && cur_hi < s1 {
                        cur_hi += 1;
                    }
                }
                i += 1;
            }
            if next_lo == usize::MAX {
                break;
            }
            act_lo = next_lo.saturating_sub(1).max(s0);
            act_hi = (next_hi + 1).min(s1);
        }
        let lo = first.min(s0);
        let hi = last.max(s1.saturating_sub(1)).min(self.width - 1);
        for i in lo..=hi {
            let d = self.depth[i];
            self.lower(i, d);
        }
        self.recompute_max();
    }

    pub fn take(&mut self, i: usize, amount: f64) -> f64 {
        let taken = amount.min(self.depth[i]);
        if taken <= 0.0 {
            return 0.0;
        }
        let next = self.depth[i] - taken;
        self.lower(i, next);
        taken
    }

    pub fn add(&mut self, i: usize, amount: f64) {
        let headroom = self.full_depth[i] * self.scale[i] - self.depth[i];
        self.stage[i] = 32.0;
        let next = self.depth[i] + headroom.min(amount * (headroom / 20.0).min(1.0));
        self.lower(i, next);
    }

    pub fn round_dug_snow(&mut self) {
        let curv: Vec<f64> = self
            .full_depth
            .iter()
            .zip(&self.scale)
            .map(|(&fd, &sc)| 32.0 / (fd * sc * 24.0))
            .collect();
        convex_envelope(&mut self.stage, &curv);
    }

    pub fn lower(&mut self, i: usize, to_depth: f64) {
        let w = self.width;
        let r = to_depth / self.scale[i];
        let cur = (self.stage[i].floor() as usize).min(31);
        let idx = if self.stages_flat[cur * w + i] <= r {
            cur
        } else if r < self.stages_flat[w + i] {
            0
        } else {
            let mut lo_s = 1usize;
            let mut hi_s = cur - 1;
            while lo_s < hi_s {
                let mid = (lo_s + hi_s).div_ceil(2);
                if self.stages_flat[mid * w + i] > r {
                    hi_s = mid - 1;
                } else {
                    lo_s = mid;
                }
            }
            lo_s
        };
        let lo = self.stages_flat[idx * w + i];
        let hi = self.stages_flat[(idx + 1) * w + i];
        self.stage[i] = idx as f64 + (r - lo).max(0.0) / (hi - lo);
        self.depth[i] = to_depth;
        if to_depth > self.max_depth {
            self.max_depth = to_depth;
            self.max_depth_col = i;
        }
    }
}

/// Dual slow-pile owner (`on_box` + delayed panoramic `ground`) and spray grains.
#[derive(Clone, Debug)]
pub struct SnowPiles {
    pub on_box: StagedPile,
    pub ground: StagedPile,
    pub grains: Vec<ExcavationGrain>,
    emitted_scratch: Vec<(f64, f64, f64, f64)>,
    pub ground_depth: usize,
    pub hand: HandKinematics,
    pub unthrown_area: f64,
}

impl Default for SnowPiles {
    fn default() -> Self {
        Self::new()
    }
}

impl SnowPiles {
    pub fn new() -> Self {
        Self {
            on_box: StagedPile::new(0, |_, _| 0.0, None),
            ground: StagedPile::new(0, |_, _| 0.0, None),
            grains: Vec::new(),
            emitted_scratch: Vec::new(),
            ground_depth: 0,
            hand: HandKinematics::default(),
            unthrown_area: 0.0,
        }
    }

    pub fn fit_box(&mut self, width: usize) {
        let wf = width as f64;
        let prev = std::mem::replace(&mut self.on_box, StagedPile::new(0, |_, _| 0.0, None));
        self.on_box = StagedPile::new(
            width,
            |i, t| playable_profile(i as f64, wf, t),
            if prev.width > 0 { Some(&prev) } else { None },
        );
    }

    pub fn fit_ground(&mut self, width: usize, height: f64) {
        let gd = round_js(height * 0.23) as usize;
        if width == self.ground.width && gd == self.ground_depth {
            return;
        }
        self.ground_depth = gd;
        let gdf = gd as f64;
        let wf = width as f64;
        let factors: Vec<f64> = (0..width).map(|i| ground_profile_factor(i as f64, wf)).collect();
        let prev = std::mem::replace(&mut self.ground, StagedPile::new(0, |_, _| 0.0, None));
        self.ground = StagedPile::new(
            width,
            |i, t| gdf * factors[i] * t,
            if prev.width > 0 { Some(&prev) } else { None },
        );
    }

    pub fn grow(&mut self, dt_grow: f64, exposure_s: f64) {
        let gdt = (exposure_s - 600.0).clamp(0.0, dt_grow);
        self.on_box.grow(approach(dt_grow, 360.0));
        self.ground.grow(approach(gdt, 1080.0));
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_grains(
        &mut self, dt: f64, sim_s: f64, ground_y: f64, wind: f64,
        drift: &mut LooseDrift, rng: &mut dyn SnowRng,
        wakes: &super::WakeGrid, space: &super::workspace::Workspace, ledges: &mut super::LedgeCaps,
    ) {
        if !self.on_box.has_cuts && !self.ground.has_cuts && self.grains.is_empty() {
            return;
        }
        let a = dt.min(1.0 / 30.0);
        let mut emitted = std::mem::take(&mut self.emitted_scratch);
        emitted.clear();
        self.on_box.cave_in(a, |col, area, d, spread| {
            emitted.push((area, col as f64, ground_y - 7.0 - d, spread));
        });
        self.ground.cave_in(a, |col, area, d, spread| {
            emitted.push((area, col as f64, ground_y - d, spread));
        });
        for &(area, x, y, spread) in &emitted {
            self.throw_grain(area, x, y, spread, rng);
        }
        emitted.clear();
        self.emitted_scratch = emitted;
        let mut i = 0;
        while i < self.grains.len() {
            let mut g = self.grains[i];
            let (wx, wy) = wakes.sample(g.x, g.y, drift.width as f64 - 5.);
            let (eddy, lift) = space.air(g.x, g.y, sim_s);
            let old_y = g.y;
            g.vx += (wx + eddy + wind + 34.0 * (g.y / 37.0 + sim_s * 1.7).sin() - g.vx) * g.drag * a;
            g.vy += ((wy + lift + 26.0 * (g.x / 43.0 - sim_s).sin() - g.vy) * g.drag + 430.0) * a;
            g.x += g.vx * a;
            g.y += g.vy * a;
            g.seconds_left -= a;
            let col = g.x as usize;
            if g.x < 0.0 || col >= drift.width {
                self.grains.swap_remove(i);
                continue;
            }
            if ledges.try_land(col / 4, old_y / 4., g.y / 4.) {
                self.grains.swap_remove(i);
                continue;
            }
            let height = visible_height(drift, &[], &self.on_box, col);
            if g.vy > 0.0 && g.y >= ground_y - height {
                drift.heap(g.shape.size, g.x, 7.0, 1.0);
                self.grains.swap_remove(i);
            } else if g.seconds_left > 0.0 {
                self.grains[i] = g;
                i += 1;
            } else {
                self.grains.swap_remove(i);
            }
        }
    }

    fn throw_grain(&mut self, area: f64, x: f64, y: f64, spread: f64, rng: &mut dyn SnowRng) {
        let speed = self.hand.vx.hypot(self.hand.vy);
        self.unthrown_area += area * 0.23;
        while self.unthrown_area > 0.0 && self.grains.len() < 7000 {
            let r1 = rng.next_f64();
            let n = (1.0 + r1 * r1 * r1 * 12.0).floor();
            let k = 0.2 + rng.next_f64() * 0.6;
            let gy = y + rng.next_f64() * spread;
            let gvx = self.hand.vx * k + (x - self.hand.x) * 1.1 + (rng.next_f64() - 0.5) * 70.0;
            let gvy = self.hand.vy.min(0.0) * k - (50.0 + speed * 0.36) * (0.25 + rng.next_f64() * 0.75);
            if let Some(shape) = make_debris_shape(n, rng) {
                let drag = if n < 3.0 {
                    4.0 + rng.next_f64() * 4.0
                } else {
                    2.2 + rng.next_f64() * 0.5
                };
                let life = 0.32 + rng.next_f64() * 0.4 + rng.next_f64() * 0.11;
                self.grains.push(ExcavationGrain {
                    shape,
                    x,
                    y: gy,
                    vx: gvx * 0.32,
                    vy: gvy * 0.53,
                    drag,
                    seconds_left: life,
                });
            }
            self.unthrown_area -= n * 5.0;
        }
        self.unthrown_area = self.unthrown_area.min(0.0);
    }
}

/// Combined visible surface height profile (reference function `j`).
pub fn visible_height(drift: &LooseDrift, bank_depth: &[f64], pile: &StagedPile, i: usize) -> f64 {
    let p = pile.depth[i];
    let loose = drift.depth[i].max(bank_depth.get(i).copied().unwrap_or(0.0));
    let t = sat(p / 30.0);
    loose + (drift.edge7[i] - loose) * t + p
}

pub fn smooth_pair(a: f64, b: f64, x: f64) -> f64 {
    smooth(a, b, x)
}
