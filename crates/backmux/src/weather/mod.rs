//! Two-dimensional rainwater physics in a pane or zone. Each half-column holds
//! four Braille dots per terminal row. Includes hydrostatic pressure across
//! connected basins, dispersive shallow-water surface waves, parabolic
//! free-fall waterfalls, porous glyph seepage, rising air bubbles, multi-basin
//! smart floor drains, and aquatic inhabitants.
use std::slice;

mod alerts;
mod aquatic;
mod balance;
mod basin;
mod cover;
mod dividers;
mod dust;
mod ground;
mod local;
mod location;
mod nws;
mod ocean;
mod octopus;
mod outlet;
mod pressure;
mod rain;
mod resize;
mod scene;
mod waterfall;

const FULL: f32 = 4.0;

#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FlowMode {
    #[default]
    Zone = 0,
    Pane = 1,
    Porous = 2,
}

impl FlowMode {
    fn from_c(v: i32) -> Self {
        match v {
            1 => Self::Pane,
            2 => Self::Porous,
            _ => Self::Zone,
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DrainMode {
    #[default]
    Manual = 0,
    Overflow = 1,
    Open = 2,
    Soil = 3,
}

impl DrainMode {
    fn from_c(v: i32) -> Self {
        match v {
            1 => Self::Overflow,
            2 => Self::Open,
            3 => Self::Soil,
            _ => Self::Manual,
        }
    }
}

pub struct Pool {
    w: usize,
    h: usize,
    depth: Vec<f32>,
    remainder: f64,
    spilled: f64,
    ground: ground::Ground,
    ocean: Option<ocean::Island>,
    actor: Option<(i32,i32)>,
    octopus: Option<octopus::Octopus>,
    cover: Vec<u8>,
    foam: Vec<u8>,
    sub_depth: Vec<u8>,
    fx_dots: Vec<u8>,
    fx_kind: Vec<u8>,
    fx_tone: Vec<u8>,
    foam_energy: Vec<f32>,
    flux: Vec<f32>,
    fall_speed: Vec<f32>,
    wet_steps: Vec<u8>,
    impulse: Vec<f32>,
    surge: Vec<f32>,
    comp: Vec<u16>,
    dist: Vec<u16>,
    visited: Vec<u32>,
    visit_stamp: u32,
    surface: Vec<basin::Surface>,
    splits: Vec<dividers::Divider>,
    parcels: Vec<waterfall::Parcel>,
    bubbles: Vec<waterfall::Bubble>,
    fish: Vec<aquatic::Fish>,
    fowl: aquatic::Waterfowl,
    active_drains: Vec<outlet::DrainSite>,
    vortex: outlet::Vortex,
    first: usize,
    draining: bool,
    auto_draining: bool,
    flow_mode: FlowMode,
    drain_mode: DrainMode,
    life_enabled: bool,
    wind: f32,
    air: u8,
    rng: u32,
    tick: u32,
}

impl Default for Pool {
    fn default() -> Self {
        Self {
            w: 0,
            h: 0,
            depth: Vec::new(),
            remainder: 0.,
            spilled: 0.,
            ground: ground::Ground::default(),
            ocean: None,
            actor: None,
            octopus: None,
            cover: Vec::new(),
            foam: Vec::new(),
            sub_depth: Vec::new(),
            fx_dots: Vec::new(),
            fx_kind: Vec::new(),
            fx_tone: Vec::new(),
            foam_energy: Vec::new(),
            flux: Vec::new(),
            fall_speed: Vec::new(),
            wet_steps: Vec::new(),
            impulse: Vec::new(),
            surge: Vec::new(),
            comp: Vec::new(),
            dist: Vec::new(),
            visited: Vec::new(),
            visit_stamp: 0,
            surface: Vec::new(),
            splits: Vec::new(),
            parcels: Vec::new(),
            bubbles: Vec::new(),
            fish: Vec::new(),
            fowl: aquatic::Waterfowl::default(),
            active_drains: Vec::new(),
            vortex: outlet::Vortex::default(),
            first: 0,
            draining: false,
            auto_draining: false,
            flow_mode: FlowMode::Zone,
            drain_mode: DrainMode::Manual,
            life_enabled: true,
            wind: 0.,
            air: 0,
            rng: 0x9e37_79b9,
            tick: 0,
        }
    }
}

impl Pool {
    pub(super) fn next_rand(&mut self) -> u32 {
        let mut x = if self.rng == 0 { 0x9e37_79b9 } else { self.rng };
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    fn add(&mut self, y: usize, x: usize, volume: f32) {
        self.impact(y, x, volume, 1.0);
    }

    fn impact(&mut self, y: usize, x: usize, volume: f32, speed: f32) {
        if y >= self.h || x >= self.w || volume <= 0. {
            return;
        }
        self.first = self.first.min(y);
        let i = y * self.w + x;
        let exact = f64::from(self.depth[i]) + f64::from(volume);
        self.depth[i] = exact as f32;
        self.remainder += exact - f64::from(self.depth[i]);
        let kick = (0.35 * speed.max(0.4) * (0.3 + 0.7 * volume.min(2.))).clamp(0.25, 1.85);
        if x > 0 {
            self.flux[i - 1] -= kick;
            self.add_impulse(x - 1, -kick);
        }
        if x + 1 < self.w {
            self.flux[i] += kick;
            self.add_impulse(x, kick);
        }
        if speed > 1.8 {
            self.add_foam(y, x, (0.08 * speed * volume.min(1.5)).min(0.45));
        }
    }

    fn disturb(&mut self, row: usize, col: usize, strength: f32, make_bubbles: bool) {
        if row >= self.h || col * 2 >= self.w {
            return;
        }
        let hx = col * 2;
        let amp = strength.clamp(0.15, 2.8);
        if hx > 0 {
            self.add_impulse(hx - 1, -amp);
        }
        if hx + 2 < self.w {
            self.add_impulse(hx + 1, amp);
        }
        self.add_foam(row, hx, (0.22 * amp).min(0.6));
        if make_bubbles {
            for k in 0..2 {
                self.spawn_bubble(hx as f32 + 0.5 + k as f32, (row * 4 + 2) as f32);
            }
        }
        self.startle_aquatic(hx as f32 + 1.0, (row * 4 + 2) as f32);
    }

    #[cfg(test)]
    fn step(&mut self, w: usize, h: usize, solid: &[u8]) {
        self.step_with_paths(w, h, solid, &[]);
    }

    fn step_with_paths(&mut self, w: usize, h: usize, solid: &[u8], paths: &[u8]) {
        let mut budget = self.volume();
        if self.w != w || self.h != h {
            self.resize(w, h);
        }
        if w == 0 || h == 0 {
            self.spilled += budget;
            return;
        }
        if self.ocean.is_some() {
            if self.tick == 0 {
                self.fill_sea(solid);
                budget = self.volume();
            }
            self.swell();
        }
        self.tick = self.tick.wrapping_add(1);
        self.visited.resize(w * h, 0);
        self.fall_speed.resize(w * h, 0.);
        self.clear_overlay();
        if self.drain_mode == DrainMode::Soil && self.first == h && self.parcels.is_empty() {
            self.soil(solid);
            self.draining = false;
            return;
        }

        // 1. Displace any water trapped inside newly appeared obstacles locally.
        self.displace_obstacles(solid);

        // 2. Seep water through porous glyphs under hydrostatic head or open drain.
        self.seep_porous(solid);

        // 3. Bottom-up gravity & thin-film ledge sweep.
        let mut first = self.first.min(h);
        self.first = h;
        let mut overflow = 0_f32;

        for y in (0..h).rev() {
            if y < first {
                break;
            }
            let base = y * w;
            let mut wet = false;
            for x in 0..w {
                let i = base + x;
                let mut amount = self.depth[i];
                if amount <= 0. {
                    self.fall_speed[i] = 0.;
                    continue;
                }
                if solid[i / 2] != 0 {
                    overflow += amount;
                    self.depth[i] = 0.;
                    self.flux[i] = 0.;
                    self.fall_speed[i] = 0.;
                    continue;
                }

                // A thin bead losing its support falls from its actual
                // height. Bulk water still compacts into the basin below.
                if amount <= 1. && amount > 0.01 && !self.draining && self.ocean.is_none()
                    && y + 2 < h && solid[(i + w) / 2] == 0 && self.depth[i + w] == 0.
                    && (y == 0 || self.depth[i - w] == 0.)
                    && self.spawn_parcel(x as f32 + 0.5, (4 * y + 4) as f32 - amount,
                                         self.flux[i] * 0.3, 0.35, amount)
                {
                    self.depth[i] = 0.;
                    self.fall_speed[i] = 0.;
                    self.flux[i] = 0.;
                    continue;
                }
                let mut v_fall = self.fall_speed[i];
                self.fall_speed[i] = 0.;
                if y + 1 < h && solid[(i + w) / 2] == 0 {
                    let max_rows = if v_fall >= 1.0 && y + 2 < h && solid[(i + 2 * w) / 2] == 0 && self.depth[i + w] == 0. {
                        2
                    } else {
                        1
                    };
                    let mut cur_y = y;
                    for step_r in 0..max_rows {
                        let dst_y = cur_y + 1;
                        let dst_i = dst_y * w + x;
                        if dst_y >= h || solid[dst_i / 2] != 0 {
                            break;
                        }
                        let mut space = (FULL - self.depth[dst_i]).max(0.);
                        if step_r == 0 && self.vortex.vented(x, h - y) {
                            space *= 0.18;
                        }
                        let fall = amount.min(space);
                        if fall > 0. {
                            self.depth[dst_i] += fall;
                            amount -= fall;
                            self.first = self.first.min(dst_y);
                            let next_v = (v_fall + 0.45).min(2.4);
                            self.fall_speed[dst_i] = self.fall_speed[dst_i].max(next_v);
                            v_fall = next_v;
                            // Plunge wave kick when hitting a standing pool after accelerating!
                            if dst_y + 1 < h
                                && self.depth[dst_i + w] >= FULL - 0.1
                                && v_fall > 1.2
                            {
                                let kick = (0.18 * fall * v_fall).min(1.1);
                                if x > 0 {
                                    self.add_impulse(x - 1, -kick);
                                }
                                if x + 1 < w {
                                    self.add_impulse(x, kick);
                                }
                                self.add_foam(dst_y, x, (0.12 * fall * v_fall).min(0.5));
                            }
                            cur_y = dst_y;
                            if amount <= 1e-5 {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }

                let keep = amount.min(FULL);
                self.depth[i] = keep;
                let extra = amount - keep;
                if extra > 0. && y > 0 && solid[(i - w) / 2] == 0 {
                    self.depth[i - w] += extra;
                    first = first.min(y - 1);
                    self.first = self.first.min(y - 1);
                } else {
                    overflow += extra;
                }
                wet |= keep > 0.;
            }
            if !wet {
                self.flux[base..base + w].fill(0.);
                continue;
            }
            self.first = self.first.min(y);

            // Thin-film lateral flow along ledges and drainage toward ledge lips.
            // Free-surface pools are solved in `Pool::level` (`basin.rs`).
            for i in base..base + w - 1 {
                let a = self.depth[i];
                let b = self.depth[i + 1];
                let col_x = i - base;
                if a + b == 0.
                    || solid[i / 2] != 0
                    || solid[i.div_ceil(2)] != 0
                    || self.vortex.surface_edge(col_x, h - y)
                {
                    self.flux[i] = 0.;
                    continue;
                }
                // Let `basin.rs` own connected floor/deep pools; keep `self.flux`
                // specifically for ledge runoff lips and unsupported films.
                let on_floor_or_deep = if y + 1 == h {
                    true
                } else {
                    a > 0.
                        && b > 0.
                        && self.depth[i + w] >= FULL - 0.08
                        && self.depth[i + w + 1] >= FULL - 0.08
                };
                if on_floor_or_deep {
                    self.flux[i] = 0.;
                    continue;
                }

                let mut pressure = a - b;
                if y + 1 < h {
                    let open = |j: usize| solid[j / 2] == 0 && self.depth[j] < FULL - 0.1;
                    if open(i + w) {
                        pressure -= 1.15;
                    }
                    if open(i + w + 1) {
                        pressure += 1.15;
                    }
                }
                let mut flow = (0.95 * self.flux[i] + 0.38 * pressure)
                    .clamp(-b.min(FULL - a), a.min(FULL - b));
                // Surface tension holds a bead on a fresh letter. Excess
                // water spills immediately. A wet edge releases the rest.
                if y + 1 < h && !self.draining && self.drain_mode != DrainMode::Open
                    && self.flow_mode != FlowMode::Porous
                {
                    let from = i + usize::from(flow < 0.);
                    let to = i + usize::from(flow > 0.);
                    let age = self.wet_steps.get((h - 2 - y) * w + from - base).copied().unwrap_or(0);
                    // On a letter, a thin film flows downhill without
                    // bouncing back and forth across the entire word.
                    if matches!(solid[(from + w) / 2], 1 | 4) && matches!(solid[(to + w) / 2], 1 | 4)
                        && age < 64 && a.max(b) < 2.5
                    {
                        let cap = 0.18 * (a + b).min(1.);
                        flow = (0.65 * self.flux[i] + 0.14 * pressure)
                            .clamp(-cap.min(b), cap.min(a));
                    }
                    if matches!(solid[(from + w) / 2], 1 | 4) && solid[(to + w) / 2] == 0 {
                        if age < 64 {
                            let excess = (self.depth[from] - 1.).max(0.);
                            flow = flow.clamp(-excess, excess);
                        }
                    }
                }
                self.flux[i] = flow;
            }
            for i in base + 1..base + w - 1 {
                let left = self.flux[i - 1];
                let right = self.flux[i];
                if left * right >= 0. {
                    continue;
                }
                let capacity = if left > 0. {
                    FULL - self.depth[i]
                } else {
                    self.depth[i]
                };
                let total = (left - right).abs();
                if total > capacity && total > 1e-6 {
                    let share = capacity * (left.abs() / total);
                    self.flux[i - 1] = share.copysign(left);
                    self.flux[i] = (capacity - share).copysign(right);
                }
            }
            self.flux[base + w - 1] = 0.;
            let mut left = 0.;
            for i in base..base + w {
                self.depth[i] = (self.depth[i] + (left - self.flux[i])).clamp(0., FULL);
                left = self.flux[i];
            }

            // Detach water pouring horizontally off a ledge lip into parabolic waterfalls!
            self.detach_ledge_waterfalls(y, solid);
        }

        if overflow > 1e-5 {
            for i in (0..w * h).rev() {
                if overflow <= 1e-5 {
                    break;
                }
                if solid[i / 2] != 0 {
                    continue;
                }
                let take = overflow.min((FULL - self.depth[i]).max(0.));
                if take > 0. {
                    self.depth[i] += take;
                    self.first = self.first.min(i / w);
                    overflow -= take;
                }
            }
        }

        // 4. Advance airborne parabolic waterfall parcels.
        self.advance_parcels(solid);

        // 5. Equalize 2D hydrostatic pressure across submerged channels (U-tubes)
        //    and refill underwater cavities under scrolled text.
        self.equalize_pressure(solid);

        // 6. Advance dispersive shallow-water surface waves across all depths.
        self.level(solid);

        self.balance(solid, budget);
        if self.drain_mode == DrainMode::Soil {
            self.soil(solid);
        }

        // 7. Advance rising air bubbles and aquatic inhabitants.
        self.draw_vortex(solid);
        self.advance_bubbles(solid, paths);
        self.advance_aquatic(solid);

        self.vortex.decay();
        self.draining = false;
    }
}

#[no_mangle]
extern "C" fn bm_pool_create() -> *mut Pool {
    Box::into_raw(Box::default())
}

#[no_mangle]
unsafe extern "C" fn bm_pool_free(pool: *mut Pool) {
    if !pool.is_null() {
        drop(Box::from_raw(pool));
    }
}

#[no_mangle]
extern "C" fn bm_pool_configure(
    pool: &mut Pool,
    flow_mode: i32,
    drain_mode: i32,
    life: bool,
    wind: f32,
    air: i32,
    light: f32,
    rain: f32,
) {
    pool.flow_mode = FlowMode::from_c(flow_mode);
    pool.drain_mode = DrainMode::from_c(drain_mode);
    pool.life_enabled = life;
    pool.ground.light = light.clamp(0., 1.);
    pool.ground.rain = rain.clamp(0., 1.);
    pool.wind = wind.clamp(-1.5, 1.5);
    pool.air = air.clamp(0, 255) as u8;
}

#[no_mangle]
unsafe extern "C" fn bm_pool_step(
    pool: &mut Pool,
    rows: i32,
    cols: i32,
    solid: *const u8,
    paths: *const u8,
) -> cover::Water {
    let solid = slice::from_raw_parts(solid, rows as usize * cols as usize);
    let paths = slice::from_raw_parts(paths, solid.len());
    pool.step_with_paths(cols as usize * 2, rows as usize, solid, paths);
    pool.frame(solid)
}

#[no_mangle]
extern "C" fn bm_pool_add(pool: &mut Pool, row: i32, x: i32, volume: f32) {
    if row >= 0 && x >= 0 {
        pool.add(row as usize, x as usize, volume);
    }
}

#[no_mangle]
extern "C" fn bm_pool_impact(pool: &mut Pool, row: i32, x: i32, volume: f32, speed: f32) {
    if row >= 0 && x >= 0 {
        pool.rain_impact(row as usize, x as usize, volume, speed);
    }
}

#[no_mangle]
extern "C" fn bm_pool_disturb(
    pool: &mut Pool,
    row: i32,
    col: i32,
    strength: f32,
    bubbles: bool,
) {
    if row >= 0 && col >= 0 {
        pool.disturb(row as usize, col as usize, strength, bubbles);
    }
}

#[cfg(test)]
mod tests;
