//! Atmospheric phenomena: standalone `fog` and `breeze` effects, plus all
//! National Weather Service atmospheric conditions (`Fog`, `Haze`, `Smoke`,
//! `Dust`, `Heat`, `Cold`, `Ice`, `Wind`, `Tornado`, `Hurricane`, `Tropical`).
use super::super::nws::Air;
use super::{hash, Scene};

pub(super) const CELL_LEAF: u8 = 6;
pub(super) const CELL_FROST: u8 = 7;
pub(super) const CELL_MIST: u8 = 8;
pub(super) const CELL_DUST_MOTE: u8 = 9;
pub(super) const CELL_FUNNEL: u8 = 10;

pub(super) const TINT_FOG: u8 = 2;
pub(super) const TINT_HAZE: u8 = 3;
pub(super) const TINT_SMOKE: u8 = 4;
pub(super) const TINT_HEAT: u8 = 5;
pub(super) const TINT_FROST: u8 = 6;
pub(super) const TINT_TORNADO: u8 = 7;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Leaf {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub spin: f32,
    pub resting: u16,
}

fn smooth_noise(seed: u32, x: f32, y: f32) -> f32 {
    let (xi, yi) = (x.floor() as i32, y.floor() as i32);
    let (xf, yf) = (x - xi as f32, y - yi as f32);
    let ux = xf * xf * (3. - 2. * xf);
    let uy = yf * yf * (3. - 2. * yf);
    let corner = |dx: i32, dy: i32| {
        let h = hash(
            seed ^ ((xi + dx) as u32).wrapping_mul(0x8da6_b343)
                ^ ((yi + dy) as u32).wrapping_mul(0xd816_3841),
        );
        (h & 0xffff) as f32 / 65535.
    };
    let a = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * ux;
    let b = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * ux;
    a + (b - a) * uy
}

impl Scene {
    /// Mist drifts behind terminal content. Text edits must not move a bank.
    pub(super) fn draw_fog(&mut self, intensity: f32) {
        let (cols, rows) = (self.w / 2, self.h / 4);
        if cols == 0 || rows == 0 {
            return;
        }
        let t = self.tick as f32 * 0.016;
        let wind = if self.sky.wind.abs() < 0.05 {
            0.22
        } else {
            self.sky.wind * 1.35
        };

        for r in 0..rows {
            let v = (r as f32 + 0.5) / rows as f32;
            // Valley fog hugs the ground (bottom of screen) with softer upper decks.
            let vertical = 0.25 + 0.75 * v.powf(1.35);
            for c in 0..cols {
                let i = r * cols + c;
                let x = c as f32;
                let y = r as f32;
                let base = smooth_noise(0xf061, x * 0.035 - t * wind * 0.35, y * 0.12 + t * 0.025);
                let veil = smooth_noise(0xf062, x * 0.075 - t * wind * 0.65, y * 0.19 - t * 0.045);
                let density = 0.7 * base + 0.3 * veil;
                let light = (density * density * vertical * intensity * 170.).round() as u8;
                let cell = &mut self.cells[i];
                cell.tint = TINT_FOG;
                cell.light = light.saturating_add(cell.light / 3);
            }
        }
    }

    /// Step wind-carried leaves and drifting seeds (`breeze` effect and `Air::Wind`).
    pub(super) fn step_breeze(
        &mut self,
        mask: &[u8],
        depth: &[f32],
        draw: bool,
        density_scale: f32,
    ) {
        let (w, h) = (self.w, self.h);
        let (cols, rows) = (w / 2, h / 4);
        if cols == 0 || rows == 0 {
            return;
        }
        let target = (((cols * rows) as f32 / 140. * density_scale).round() as usize).clamp(3, 36);
        while self.leaves.len() < target {
            let r = self.random() as u32;
            self.leaves.push(Leaf {
                x: (r as usize % w) as f32,
                y: ((r >> 8) as usize % h) as f32,
                vx: 0.35,
                vy: 0.08,
                spin: ((r >> 16) & 255) as f32 * 0.025,
                resting: 0,
            });
        }
        self.leaves.truncate(target);

        let t = self.tick as f32 * 0.016;
        let base_wind = if self.sky.wind.abs() < 0.08 {
            0.55 + 0.25 * (t * 0.42).sin()
        } else {
            self.sky.wind * (1.1 + 0.35 * (t * 0.65).sin())
        };

        for idx in 0..self.leaves.len() {
            let mut lf = self.leaves[idx];
            let gust = base_wind + 0.32 * (t * 1.3 + lf.y * 0.06 + idx as f32).sin();

            if lf.resting > 0 {
                lf.resting -= 1;
                // A strong gust or vanishing ledge lifts the resting leaf back into flight!
                let ix = (lf.x as usize).min(w - 1);
                let below_y = ((lf.y as usize) + 1).min(h - 1);
                let supported = below_y + 1 == h
                    || (!mask.is_empty() && mask[(below_y / 4) * cols + (ix / 2)] != 0);
                if !supported || gust.abs() > 0.95 || lf.resting == 0 {
                    lf.resting = 0;
                    lf.vy = -0.28;
                    lf.vx = gust * 0.65;
                }
            } else {
                lf.spin += 0.14 + 0.08 * lf.vx.abs();
                let flutter_x = 0.16 * lf.spin.cos();
                let flutter_y = 0.09 * (lf.spin * 1.7).sin();

                // Lift aerodynamically ahead of solid text blocks!
                let look_x =
                    ((lf.x + gust.signum() * 4.) as isize).clamp(0, w as isize - 1) as usize;
                let cur_r = ((lf.y as usize) / 4).min(rows - 1);
                let obstacle_ahead = !mask.is_empty() && mask[cur_r * cols + look_x / 2] != 0;
                let lift = if obstacle_ahead { -0.18 } else { 0.024 };

                lf.vx += 0.08 * (gust * 0.78 + flutter_x - lf.vx);
                lf.vy = (lf.vy + lift + flutter_y * 0.25).clamp(-0.55, 0.48);

                let mut nx = lf.x + lf.vx;
                let mut ny = lf.y + lf.vy;

                if nx < 0. {
                    nx += w as f32;
                } else if nx >= w as f32 {
                    nx -= w as f32;
                }
                if ny < 1. {
                    ny = 1.;
                    lf.vy = 0.12;
                }

                let ix = (nx as usize).min(w - 1);
                let iy = (ny as usize).min(h - 1);
                let blocked = !mask.is_empty() && mask[(iy / 4) * cols + ix / 2] != 0;

                if ny >= h as f32 - 1.2 {
                    ny = h as f32 - 1.2;
                    if gust.abs() < 0.68 {
                        lf.resting = 35 + (hash(self.tick ^ idx as u32) % 75) as u16;
                        lf.vx = 0.;
                        lf.vy = 0.;
                    } else {
                        lf.vy = -0.22;
                    }
                } else if blocked {
                    let prev_r = ((lf.y as usize) / 4).min(rows - 1);
                    if prev_r < iy / 4 && mask[prev_r * cols + ix / 2] == 0 {
                        ny = (iy / 4 * 4) as f32 - 0.5;
                        lf.resting = 28 + (hash(self.tick ^ idx as u32) % 60) as u16;
                        lf.vx = 0.;
                        lf.vy = 0.;
                    } else {
                        ny = (lf.y - 0.45).max(1.);
                        lf.vy = -0.25;
                    }
                }
                lf.x = nx;
                lf.y = ny;
            }
            let surface = self.surface(depth, lf.x as usize);
            if surface < h as f32 && lf.y >= surface - 1. {
                lf.y = surface - 1.;
                lf.vy = 0.;
                lf.vx = gust * 0.24;
                lf.resting = 0;
            }
            self.leaves[idx] = lf;

            if draw {
                let cx = lf.x.round() as i32;
                let cy = lf.y.round() as i32;
                let tone = 155 + ((idx * 29) % 95) as u8;
                self.dot_kind(cx, cy, tone, CELL_LEAF);
                if lf.resting == 0 {
                    let tilt_x = if lf.spin.cos() >= 0. { 1 } else { -1 };
                    let tilt_y = if lf.spin.sin() > 0.35 {
                        1
                    } else if lf.spin.sin() < -0.35 {
                        -1
                    } else {
                        0
                    };
                    self.dot_kind(cx + tilt_x, cy + tilt_y, tone.saturating_sub(25), CELL_LEAF);
                }
            }
        }
    }

    /// Overlay real-world NWS atmospheric conditions (`Air::*`) on top of `SUN`/weather sky.
    pub(super) fn draw_atmosphere(&mut self, mask: &[u8], depth: &[f32]) {
        let (cols, rows) = (self.w / 2, self.h / 4);
        if cols == 0 || rows == 0 {
            return;
        }
        let t = self.tick as f32 * 0.016;
        match self.sky.air {
            Air::Normal | Air::Blizzard | Air::Sleet => {}
            Air::Fog => self.draw_fog(0.92),
            Air::Wind => self.step_breeze(mask, depth, true, 0.75),
            Air::Haze => {
                for r in 0..rows {
                    let v = (r as f32 + 0.5) / rows as f32;
                    let strength = (45. + 95. * v.powf(1.2)) as u8;
                    for c in 0..cols {
                        let cell = &mut self.cells[r * cols + c];
                        cell.tint = TINT_HAZE;
                        cell.light = cell.light.max(strength);
                    }
                }
            }
            Air::Smoke => {
                for r in 0..rows {
                    let n = smooth_noise(0x510c, t * 0.18, r as f32 * 0.25);
                    let strength = (75. + 75. * n) as u8;
                    for c in 0..cols {
                        let i = r * cols + c;
                        self.cells[i].tint = TINT_SMOKE;
                        self.cells[i].light = self.cells[i].light.max(strength);
                        if (mask.is_empty() || mask[i] == 0)
                            && (hash(self.seed ^ i as u32 ^ (self.tick / 12)) & 63) == 0
                        {
                            let dx = c as i32 * 2 + ((self.tick as i32 + r as i32) & 1);
                            let dy = r as i32 * 4 + ((self.tick as i32 / 4 + c as i32) & 3);
                            self.dot_kind(dx, dy, 155, CELL_DUST_MOTE);
                        }
                    }
                }
            }
            Air::Dust => {
                let wind = if self.sky.wind.abs() < 0.1 {
                    0.7
                } else {
                    self.sky.wind
                };
                for r in (rows / 3)..rows {
                    let v = (r - rows / 3) as f32 / (rows - rows / 3).max(1) as f32;
                    let strength = (40. + 135. * v * v) as u8;
                    for c in 0..cols {
                        let i = r * cols + c;
                        self.cells[i].tint = TINT_HAZE;
                        self.cells[i].light = self.cells[i].light.max(strength);
                        if mask.is_empty() || mask[i] == 0 {
                            let streak = hash(
                                0xd057
                                    ^ ((c as i32 - (t * wind * 22.) as i32) as u32)
                                    ^ (r as u32 * 313),
                            );
                            if (streak & 15) == 0 {
                                let dx = c as i32 * 2;
                                let dy = r as i32 * 4 + ((streak >> 5) & 3) as i32;
                                self.dot_kind(dx, dy, (150. + 90. * v) as u8, CELL_DUST_MOTE);
                                self.dot_kind(dx + 1, dy, (130. + 80. * v) as u8, CELL_DUST_MOTE);
                            }
                        }
                    }
                }
            }
            Air::Heat => {
                // Shimmering thermal convection waves rising from the warm ground.
                let start_r = rows / 2;
                for r in start_r..rows {
                    let v = (r - start_r) as f32 / (rows - start_r).max(1) as f32;
                    for c in 0..cols {
                        let shimmer =
                            0.5 + 0.5 * (c as f32 * 0.35 + t * 4.2 - r as f32 * 0.9).sin();
                        let glow = (v * v * (55. + 75. * shimmer)) as u8;
                        if glow > 10 {
                            let cell = &mut self.cells[r * cols + c];
                            cell.tint = TINT_HEAT;
                            cell.light = cell.light.max(glow);
                        }
                    }
                }
            }
            Air::Cold | Air::Ice => {
                let icicles = self.sky.air == Air::Ice;
                for r in 0..rows {
                    let edge_chill = if r == 0 || r + 1 == rows { 70 } else { 0 };
                    for c in 0..cols {
                        let i = r * cols + c;
                        let border = c == 0 || c + 1 == cols || r + 1 == rows;
                        if border || edge_chill > 0 {
                            self.cells[i].tint = TINT_FROST;
                            self.cells[i].light = self.cells[i].light.max(68);
                        }
                        if !mask.is_empty() && mask[i] != 0 {
                            continue;
                        }
                        // Frost rime on the ground and atop text ledges; tiny icicles below ledges!
                        let on_ground = r + 1 == rows;
                        let on_ledge = r + 1 < rows && !mask.is_empty() && mask[i + cols] != 0;
                        let under_ledge =
                            icicles && r > 0 && !mask.is_empty() && mask[i - cols] != 0;
                        let h = hash(0xc01d ^ c as u32 ^ (r as u32 * 193));
                        if (on_ground || on_ledge) && (h & 1) == 0 {
                            self.dot_kind(
                                c as i32 * 2 + (h as i32 & 1),
                                r as i32 * 4 + 3,
                                215,
                                CELL_FROST,
                            );
                        }
                        if under_ledge && (h & 3) == 0 {
                            let dx = c as i32 * 2 + ((h >> 3) as i32 & 1);
                            self.dot_kind(dx, r as i32 * 4, 235, CELL_FROST);
                            if (h & 4) != 0 {
                                self.dot_kind(dx, r as i32 * 4 + 1, 195, CELL_FROST);
                            }
                        }
                    }
                }
            }
            Air::Hurricane | Air::Tropical => {
                let speed = if self.sky.air == Air::Hurricane {
                    38.
                } else {
                    24.
                };
                let dir = if self.sky.wind >= 0. { 1. } else { -1. };
                for r in (rows / 3)..rows {
                    for c in 0..cols {
                        let i = r * cols + c;
                        if !mask.is_empty() && mask[i] != 0 {
                            continue;
                        }
                        let h = hash(
                            0x8022
                                ^ ((c as i32 - (t * dir * speed) as i32) as u32)
                                ^ (r as u32 * 521),
                        );
                        if (h & 19) == 0 {
                            let dy = r as i32 * 4 + ((h >> 5) & 3) as i32;
                            self.dot_kind(c as i32 * 2, dy, 210, CELL_MIST);
                            self.dot_kind(c as i32 * 2 + 1, dy, 190, CELL_MIST);
                        }
                    }
                }
            }
            Air::Tornado => {
                for r in 0..rows {
                    for c in 0..cols {
                        let cell = &mut self.cells[r * cols + c];
                        cell.tint = TINT_TORNADO;
                        cell.light = cell.light.max(85);
                    }
                }
                // Distant swaying rotating condensation funnel from cloud base to ground!
                let base_x = (0.5 + 0.22 * (t * 0.23).sin()) * self.w as f32;
                let cloud_top = (self.h as f32 * 0.16) as i32;
                let ground_y = self.h as i32 - 2;
                for dy in cloud_top..=ground_y {
                    let u = (dy - cloud_top) as f32 / (ground_y - cloud_top).max(1) as f32;
                    let sway = 6.5 * (u * 2.6 - t * 1.4).sin() * u * (1. - 0.5 * u);
                    let cx = base_x + sway;
                    let half_w = (1.2 + 7.5 * (1. - u).powf(1.7)).round() as i32;
                    for dx in -half_w..=half_w {
                        let spin = hash((dy as u32 * 37) ^ ((dx + 16) as u32) ^ (self.tick / 2));
                        if (spin & 1) == 0 || dx.abs() == half_w {
                            let tone =
                                (135. + 95. * (1. - dx.abs() as f32 / (half_w + 1) as f32)) as u8;
                            self.dot_kind(cx.round() as i32 + dx, dy, tone, CELL_FUNNEL);
                        }
                    }
                }
            }
        }
    }
}
