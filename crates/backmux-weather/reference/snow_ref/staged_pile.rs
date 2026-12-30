//! 33-point staged snow pile with lower convex envelope rounding (`E`) and `144`-pass
//! `cave_in` overhang relaxation (§5.3).
use super::math::{edge, softmax_height};

struct GroundPeak {
    at: f64,
    amp: f64,
    left: f64,
    right: f64,
}

const GROUND_PEAKS: [GroundPeak; 6] = [
    GroundPeak {
        at: 0.040,
        amp: 0.155,
        left: 0.220,
        right: 0.135,
    },
    GroundPeak {
        at: 0.335,
        amp: 0.062,
        left: 0.130,
        right: 0.075,
    },
    GroundPeak {
        at: 0.425,
        amp: 0.037,
        left: 0.060,
        right: 0.050,
    },
    GroundPeak {
        at: 0.560,
        amp: 0.006,
        left: 0.100,
        right: 0.100,
    },
    GroundPeak {
        at: 0.795,
        amp: 0.128,
        left: 0.115,
        right: 0.200,
    },
    GroundPeak {
        at: 0.972,
        amp: 0.190,
        left: 0.140,
        right: 0.160,
    },
];

const BOX_LOBES: [(f64, f64, f64); 3] =
    [(0.13, 0.27, 50.0), (0.43, 0.28, 68.0), (0.79, 0.33, 82.0)];

pub fn playable_profile(x: f64, width: f64, t: f64) -> f64 {
    let a = x / width.max(1.0);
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
    let wf = width.max(1.0);
    for (i, p) in GROUND_PEAKS.iter().enumerate() {
        let d = x / wf - p.at;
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

/// 33-point staged snow pile (stage-major flat layout for cache locality).
#[derive(Clone, Debug)]
pub struct StagedPile {
    pub width: usize,
    pub depth: Vec<f64>,
    pub stage: Vec<f64>,
    pub scale: Vec<f64>,
    pub fall_speed: Vec<f64>,
    pub cut_to: Vec<f64>,
    pub full_depth: Vec<f64>,
    pub max_depth: f64,
    pub max_depth_col: usize,
    pub has_cuts: bool,
    stages_flat: Vec<f64>,
}

impl StagedPile {
    pub fn new(width: usize, profile: impl Fn(usize, f64) -> f64, prev: Option<&Self>) -> Self {
        let mut stage = vec![0.0f64; width];
        let mut scale = vec![1.0f64; width];
        if let Some(p) = prev {
            if p.width > 0 && width > 0 {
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
        if !self.has_cuts || self.width == 0 {
            return;
        }
        let Some(first) = self.cut_to.iter().position(|v| v.is_finite()) else {
            self.has_cuts = false;
            return;
        };
        let last = self
            .cut_to
            .iter()
            .rposition(|v| v.is_finite())
            .unwrap_or(first);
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
        let (mut act_lo, mut act_hi) = (s0, s1);
        for _ in 0..backmux_weather::recipes::SNOW_V1.relaxation_passes {
            if act_lo >= act_hi {
                break;
            }
            let (mut next_lo, mut next_hi) = (usize::MAX, 0usize);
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
        if i >= self.width || amount <= 0.0 {
            return 0.0;
        }
        let taken = amount.min(self.depth[i]);
        if taken <= 0.0 {
            return 0.0;
        }
        let next = self.depth[i] - taken;
        self.lower(i, next);
        taken
    }

    pub fn add(&mut self, i: usize, amount: f64) {
        if i >= self.width || amount <= 0.0 {
            return;
        }
        let headroom = (self.full_depth[i] * self.scale[i] - self.depth[i]).max(0.0);
        self.stage[i] = 32.0;
        let next = self.depth[i] + headroom.min(amount * (headroom / 20.0).min(1.0));
        self.lower(i, next);
    }

    pub fn round_dug_snow(&mut self) {
        let curv: Vec<f64> = self
            .full_depth
            .iter()
            .zip(&self.scale)
            .map(|(&fd, &sc)| 32.0 / (fd * sc * 24.0).max(1e-6))
            .collect();
        convex_envelope(&mut self.stage, &curv);
    }

    pub fn lower(&mut self, i: usize, to_depth: f64) {
        let w = self.width;
        if i >= w {
            return;
        }
        let r = to_depth / self.scale[i].max(1e-6);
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
        self.stage[i] = idx as f64 + (r - lo).max(0.0) / (hi - lo).max(1e-9);
        self.depth[i] = to_depth.max(0.0);
        if self.depth[i] > self.max_depth {
            self.max_depth = self.depth[i];
            self.max_depth_col = i;
        }
    }
}
