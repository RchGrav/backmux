//! Compactable loose snow drift layer (§5.2), crumb physics (§6.3), rounding pass,
//! and windward-to-leeward saltation mass conservation.
use super::math::{approach, edge, make_debris_shape, round_js, DebrisShape, SnowRng};
use std::f64::consts::PI;

const SPRAY_COST: f64 = 1.3;
const CRUMB_DRAG: f64 = 1.6;

#[derive(Clone, Copy, Debug)]
pub struct Crumb {
    pub shape: DebrisShape,
    pub x: f64,
    pub z: f64,
    pub vx: f64,
    pub vz: f64,
}

/// Compactable loose drift layer (`Backmux-Snow-Physics-and-Interactions.md` §5.2).
#[derive(Clone, Debug)]
pub struct LooseDrift {
    pub width: usize,
    pub floor: Vec<f64>,
    pub full_depth: Vec<f64>,
    pub depth: Vec<f64>,
    pub mass: Vec<f64>,
    pub loose: Vec<f64>,
    pub edge7: Vec<f64>,
    pub crumbs: Vec<Crumb>,
    heaps_scratch: Vec<f64>,
    pub unthrown_mass: f64,
    pub cluster_size: f64,
    pub seconds: f64,
}

impl LooseDrift {
    pub fn new(box_width: f64, corner_radius: f64, fill: f64) -> Self {
        let width = (box_width.floor() as isize - 6 + 1).max(0) as usize;
        let mut floor = Vec::with_capacity(width);
        let mut full_depth = Vec::with_capacity(width);
        let mut depth = Vec::with_capacity(width);
        let mut edge7 = Vec::with_capacity(width);
        for i in 0..width {
            let d = i.min(width - 1 - i) as f64;
            let corner = (corner_radius - 3.0 - d).max(0.0);
            floor.push(
                1.0 - corner_radius
                    + (corner_radius * corner_radius - corner * corner)
                        .max(0.0)
                        .sqrt(),
            );
            let ti = i as f64;
            let e = edge(d, 26.0);
            let fd = 10.0
                * (0.72
                    + (0.16 * (ti / 31.0).sin()
                        + 0.09 * (ti / 13.0 + 2.0).sin()
                        + 0.03 * (ti / 5.3).sin()))
                * e;
            edge7.push(7.0 * e);
            full_depth.push(fd);
            depth.push(fd * fill);
        }
        let mass = depth.clone();
        Self {
            width,
            floor,
            full_depth,
            depth,
            mass,
            loose: vec![0.0; width],
            edge7,
            crumbs: Vec::new(),
            heaps_scratch: Vec::new(),
            unthrown_mass: 0.0,
            cluster_size: 6.0,
            seconds: 0.0,
        }
    }

    pub fn fill(&self) -> f64 {
        let cur: f64 = self.depth.iter().sum();
        let full: f64 = self.full_depth.iter().sum();
        (cur / if full != 0.0 { full } else { 1.0 }).min(1.0)
    }

    pub fn total_mass(&self) -> f64 {
        self.mass.iter().sum()
    }

    #[inline]
    pub fn has(&self, x: f64) -> bool {
        x >= 0.0 && x < self.width as f64
    }

    #[inline]
    pub fn has_idx(&self, i: isize) -> bool {
        i >= 0 && (i as usize) < self.width
    }

    #[inline]
    pub fn depth_at(&self, x: f64) -> f64 {
        let idx = round_js(x) as isize;
        if idx >= 0 && (idx as usize) < self.width {
            self.depth[idx as usize]
        } else {
            0.0
        }
    }

    #[inline]
    pub fn packed_depth(&self, i: usize) -> f64 {
        self.depth[i].min(self.mass[i] / 3.4)
    }

    #[inline]
    pub fn around(&mut self, center: f64, radius: f64, mut f: impl FnMut(&mut Self, usize)) {
        let hi = (self.width as f64).min(center + radius);
        let mut i = (center - radius).ceil().max(0.0) as isize;
        while (i as f64) < hi {
            f(self, i as usize);
            i += 1;
        }
    }

    pub fn cut(&mut self, i: usize, to_height: f64, looseness: f64) -> f64 {
        if i >= self.width {
            return 0.0;
        }
        let q = self.depth[i] - to_height.max(0.0);
        if q <= 0.0 || self.depth[i] <= 0.0 {
            return 0.0;
        }
        let removed_mass = self.mass[i] * q / self.depth[i];
        self.depth[i] -= q;
        self.mass[i] = (self.mass[i] - removed_mass).max(0.0);
        self.loose[i] = self.loose[i].max(looseness);
        removed_mass
    }

    pub fn pack(&mut self, i: usize, to_height: f64) -> f64 {
        if i >= self.width {
            return 0.0;
        }
        let delta = (self.depth[i] - to_height.max(self.packed_depth(i))).max(0.0);
        self.depth[i] -= delta;
        delta
    }

    pub fn add(&mut self, i: usize, h: f64, density: f64) {
        if i >= self.width || h <= 0.0 {
            return;
        }
        self.depth[i] += h;
        self.mass[i] += h * density;
    }

    pub fn heap(&mut self, mass: f64, center: f64, radius: f64, density: f64) {
        if radius <= 0.0 || density <= 0.0 || mass <= 0.0 {
            return;
        }
        let scale = mass * 15.0 / (16.0 * radius * density);
        self.around(center, radius, |s, i| {
            let u = (i as f64 - center) / radius;
            let k = 1.0 - u * u;
            s.add(i, scale * k * k, density);
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spray(
        &mut self,
        mass: f64,
        x: f64,
        z: f64,
        vx: f64,
        vz: f64,
        radius: f64,
        spread: f64,
        rng: &mut dyn SnowRng,
    ) {
        self.unthrown_mass += mass * 0.14;
        while self.unthrown_mass >= self.cluster_size * SPRAY_COST {
            let ang = rng.next_f64() * 2.0 * PI;
            let rad = rng.next_f64().sqrt();
            let a = ang.cos() * rad;
            let b = ang.sin() * rad;
            let cvx = (vx * (0.5 + rng.next_f64() * 0.6) + a * spread) * 0.32;
            let cvz = (vz * (0.4 + rng.next_f64() * 0.8) + b * spread) * 0.32;
            let avail = self.cluster_size.min(2500.0 - self.crumbs.len() as f64);
            if let Some(shape) = make_debris_shape(avail, rng) {
                self.crumbs.push(Crumb {
                    shape,
                    x: x + a * radius,
                    z: z + b * radius,
                    vx: cvx,
                    vz: cvz,
                });
            }
            self.unthrown_mass -= self.cluster_size * SPRAY_COST;
            let r = rng.next_f64();
            self.cluster_size = (2.0 + r * r * 13.0).floor();
        }
    }

    pub fn step_crumbs(&mut self, dt: f64, hx: f64, hz: f64, hvx: f64, hvz: f64) {
        self.seconds += dt;
        if self.crumbs.is_empty() {
            return;
        }
        let sway = CRUMB_DRAG * (self.seconds * 2.4).sin();
        let width = self.width;
        let hi_clamp = (width as f64 - 12.0).max(11.0);
        self.heaps_scratch.clear();
        let mut i = 0;
        while i < self.crumbs.len() {
            let mut c = self.crumbs[i];
            let old_z = c.z;
            let dist_sq = (c.x - hx) * (c.x - hx) + (old_z - hz) * (old_z - hz);
            let inf = (1.0 - dist_sq / 3600.0).max(0.0) / 2.0;
            c.vx += (hvx * inf + sway - c.vx) * CRUMB_DRAG * dt;
            c.vz += ((hvz * inf - c.vz) * CRUMB_DRAG - 780.0) * dt;
            c.x += c.vx * dt;
            c.z += c.vz * dt;
            let idx = round_js(c.x) as isize;
            if idx >= 0 && (idx as usize) < width && old_z < self.floor[idx as usize] - 8.0 {
                c.x = if (idx as f64) < width as f64 / 2.0 {
                    -4.0
                } else {
                    width as f64 + 3.0
                };
                c.vx *= -0.2;
                if c.z > -110.0 {
                    self.crumbs[i] = c;
                    i += 1;
                } else {
                    self.crumbs.swap_remove(i);
                }
            } else if idx >= 0
                && (idx as usize) < width
                && c.vz < 0.0
                && c.z < self.floor[idx as usize] + self.depth[idx as usize]
            {
                self.heaps_scratch.push((idx as f64).clamp(11.0, hi_clamp));
                self.crumbs.swap_remove(i);
            } else if c.z > -110.0 {
                self.crumbs[i] = c;
                i += 1;
            } else {
                self.crumbs.swap_remove(i);
            }
        }
        let mut heaps = std::mem::take(&mut self.heaps_scratch);
        for &cx in &heaps {
            self.heap(SPRAY_COST * 0.6, cx, 9.0, 1.0);
        }
        heaps.clear();
        self.heaps_scratch = heaps;
    }

    pub fn round(&mut self, dt: f64) -> bool {
        let Some(first) = self.loose.iter().position(|&v| v > 0.0) else {
            return false;
        };
        let last = self.loose.iter().rposition(|&v| v > 0.0).unwrap_or(first);
        for v in &mut self.loose[first..=last] {
            *v = (*v - dt * 4.0).max(0.0);
        }
        let passes = round_js(dt * 240.0) as isize;
        let start = first.saturating_sub(1).max(1);
        let end = last.min(self.width.saturating_sub(3));
        for _ in 0..passes {
            if start > end {
                break;
            }
            for i in start..=end {
                let s = self.loose[i].max(self.loose[i + 1]);
                let hi = if self.depth[i] > self.depth[i + 1] {
                    i
                } else {
                    i + 1
                };
                let lo = 2 * i + 1 - hi;
                let transfer = (self.depth[hi] - self.depth[lo]) * 0.2 * s;
                if transfer > 0.05 {
                    self.loose[lo] = self.loose[lo].max(s * 0.9);
                }
                let cut_m = self.cut(hi, self.depth[hi] - transfer, 0.0);
                self.mass[lo] += cut_m;
                self.depth[lo] += transfer;
            }
        }
        true
    }

    pub fn build_up(&mut self, dt_grow: f64) {
        let f = approach(dt_grow, 38.0);
        for i in 0..self.width {
            let add = (self.full_depth[i] - self.depth[i]).max(0.0) * f;
            self.add(i, add, 1.0);
        }
    }
}
