//! Dual slow-pile owner (`on_box` + delayed panoramic `ground`), excavation spray grains,
//! and combined visible surface height (§5.3–§6.2).
use super::math::{approach, make_debris_shape, round_js, sat, DebrisShape, SnowRng};
pub use super::staged_pile::{ground_profile_factor, playable_profile, StagedPile};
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
        let factors: Vec<f64> = (0..width)
            .map(|i| ground_profile_factor(i as f64, wf))
            .collect();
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
    pub(crate) fn step_grains(
        &mut self,
        dt: f64,
        sim_s: f64,
        ground_y: f64,
        wind: f64,
        drift: &mut LooseDrift,
        rng: &mut dyn SnowRng,
        wakes: &super::wakes::WakeGrid,
        flow: &super::supports::WorkspaceFlow,
        ledges: &mut super::supports::LedgeCaps,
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
            let (wx, wy) = wakes.sample(g.x, g.y, (drift.width as f64 - 5.0).max(1.0));
            let (eddy, lift) = flow.air(g.x, g.y, sim_s);
            let old_y = g.y;
            g.vx +=
                (wx + eddy + wind + 34.0 * (g.y / 37.0 + sim_s * 1.7).sin() - g.vx) * g.drag * a;
            g.vy += ((wy + lift + 26.0 * (g.x / 43.0 - sim_s).sin() - g.vy) * g.drag + 430.0) * a;
            g.x += g.vx * a;
            g.y += g.vy * a;
            g.seconds_left -= a;
            let col = g.x as usize;
            if g.x < 0.0 || col >= drift.width {
                self.grains.swap_remove(i);
                continue;
            }
            if ledges.try_land(col / 4, old_y / 4.0, g.y / 4.0, 1.0) {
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
            let gvy =
                self.hand.vy.min(0.0) * k - (50.0 + speed * 0.36) * (0.25 + rng.next_f64() * 0.75);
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

/// Combined visible surface height profile (§5.4).
pub fn visible_height(drift: &LooseDrift, bank_depth: &[f64], pile: &StagedPile, i: usize) -> f64 {
    let p = pile.depth.get(i).copied().unwrap_or(0.0);
    let loose = drift
        .depth
        .get(i)
        .copied()
        .unwrap_or(0.0)
        .max(bank_depth.get(i).copied().unwrap_or(0.0));
    let t = sat(p / 30.0);
    let e7 = drift.edge7.get(i).copied().unwrap_or(0.0);
    loose + (e7 - loose) * t + p
}
