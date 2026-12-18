//! Ballistic free-fall waterfalls, parabolic ledge runoff, plunge foam,
//! and buoyant wobbling air bubbles.
use super::scene::DOT;
use super::{Pool, FULL};

const MAX_PARCELS: usize = 384;
const MAX_BUBBLES: usize = 160;
const FALL_GRAVITY: f32 = 0.24; // dots per step^2 (~250 dots/s^2)
const MAX_FALL_VY: f32 = 3.85;

pub(super) const WFX_STREAM: u8 = 1;
pub(super) const WFX_BUBBLE: u8 = 2;
pub(super) const WFX_FISH: u8 = 3;
pub(super) const WFX_FOWL: u8 = 4;
pub(super) const WFX_ICE: u8 = 5;
pub(super) const WFX_FROG: u8 = 6;
pub(super) const WFX_BOAT: u8 = 7;

#[derive(Clone, Copy, Default)]
pub(super) struct Parcel {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub volume: f32,
    pub slots: [(u32, f32); 3],
}

#[derive(Clone, Copy, Default)]
pub(super) struct Bubble {
    pub x: f32,
    pub y: f32,
    pub vy: f32,
    pub phase: f32,
    pub life: u16,
}

impl Pool {
    pub(super) fn clear_overlay(&mut self) {
        let cells = (self.w / 2) * self.h;
        self.fx_dots.clear();
        self.fx_dots.resize(cells, 0);
        self.fx_kind.clear();
        self.fx_kind.resize(cells, 0);
        self.fx_tone.clear();
        self.fx_tone.resize(cells, 0);
        self.foam_energy.resize(cells, 0.);
        for f in &mut self.foam_energy {
            *f *= 0.84;
            if *f < 0.008 {
                *f = 0.;
            }
        }
    }

    pub(super) fn plot_wfx(&mut self, dot_x: i32, dot_y: i32, kind: u8, tone: u8) {
        if dot_x < 0 || dot_y < 0 {
            return;
        }
        let (dx, dy) = (dot_x as usize, dot_y as usize);
        let cols = self.w / 2;
        if dx >= self.w || dy >= self.h * 4 || cols == 0 {
            return;
        }
        let cell = (dy / 4) * cols + (dx / 2);
        let bit = DOT[(dy % 4) * 2 + (dx % 2)];
        self.fx_dots[cell] |= bit;
        if self.fx_kind[cell] == 0 || tone >= self.fx_tone[cell] || kind >= self.fx_kind[cell] {
            self.fx_kind[cell] = kind;
            self.fx_tone[cell] = self.fx_tone[cell].max(tone);
        }
    }

    pub(super) fn plot_wfx_line(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        kind: u8,
        tone: u8,
    ) {
        let (dx, dy) = (x1 - x0, y1 - y0);
        let steps = dx.abs().max(dy.abs()).ceil() as i32;
        let n = steps.max(1);
        for k in 0..=n {
            let u = k as f32 / n as f32;
            self.plot_wfx((x0 + dx * u).floor() as i32, (y0 + dy * u).floor() as i32, kind, tone);
        }
    }

    pub(super) fn add_foam(&mut self, row: usize, half_x: usize, amount: f32) {
        let cols = self.w / 2;
        if row < self.h && half_x < self.w && cols > 0 {
            let idx = row * cols + half_x / 2;
            if idx < self.foam_energy.len() {
                self.foam_energy[idx] = (self.foam_energy[idx] + amount).min(1.5);
            }
        }
    }

    /// Lift parked airborne parcel volumes back out of `self.depth` before the
    /// Eulerian step so falling jets follow true parabolic trajectories while
    /// `self.depth` retains exact total volume between steps.
    pub(super) fn unpark_parcels(&mut self) {
        let len = self.depth.len();
        for p in &mut self.parcels {
            let mut recovered = 0_f32;
            for (idx, amt) in &mut p.slots {
                if *amt > 0. && (*idx as usize) < len {
                    let i = *idx as usize;
                    let take = amt.min(self.depth[i]);
                    self.depth[i] -= take;
                    recovered += take;
                }
                *amt = 0.;
            }
            p.volume = recovered;
        }
        self.parcels.retain(|p| p.volume > 1e-4);
    }

    pub(super) fn spawn_parcel(&mut self, x: f32, y: f32, vx: f32, vy: f32, volume: f32) -> bool {
        if volume <= 1e-4 {
            return false;
        }
        // Coalesce with a very close airborne parcel to keep particle count compact.
        for p in self.parcels.iter_mut().rev().take(12) {
            if (p.x - x).abs() < 0.85 && (p.y - y).abs() < 1.8 && p.volume + volume <= FULL {
                let total = p.volume + volume;
                p.vx = (p.vx * p.volume + vx * volume) / total;
                p.vy = (p.vy * p.volume + vy * volume) / total;
                p.volume = total;
                return true;
            }
        }
        if self.parcels.len() >= MAX_PARCELS {
            return false;
        }
        self.parcels.push(Parcel {
            x,
            y,
            vx,
            vy,
            volume,
            slots: [(0, 0.); 3],
        });
        true
    }

    pub(super) fn spawn_drip(&mut self, half_x: usize, row_y: usize, volume: f32) {
        let x = half_x as f32 + 0.5;
        let y = (row_y * 4) as f32 + 0.4;
        if !self.spawn_parcel(x, y, self.wind * 0.12, 0.75, volume) {
            let i = row_y * self.w + half_x;
            self.depth[i] += volume;
            self.first = self.first.min(row_y);
        }
    }

    /// Detach horizontal runoff crossing a ledge lip into ballistic parcels
    /// carrying horizontal launch speed `vx` so waterfalls form parabolic arcs.
    pub(super) fn detach_ledge_waterfalls(&mut self, y: usize, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if y + 2 >= h {
            return;
        }
        let base = y * w;
        for x in 0..w {
            let i = base + x;
            let amt = self.depth[i];
            if amt < 0.14 || solid[i / 2] != 0 {
                continue;
            }
            // Check whether cell (x, y) is over open multi-row air AND adjacent
            // horizontally to a solid ledge on row y + 1 (just crossed a lip!).
            let open_below = solid[(i + w) / 2] == 0
                && self.depth[i + w] < 0.18
                && solid[(i + 2 * w) / 2] == 0
                && self.depth[i + 2 * w] < 0.5;
            if !open_below {
                continue;
            }
            let from_left_ledge = x > 0 && solid[(i + w - 1) / 2] != 0;
            let from_right_ledge = x + 1 < w && solid[(i + w).div_ceil(2)] != 0;
            if !from_left_ledge && !from_right_ledge {
                continue;
            }
            // Compute horizontal launch speed from local flux + head over the ledge.
            let raw_flux = if from_left_ledge && !from_right_ledge {
                let f = self.flux[i - 1].max(0.);
                (0.55 + 1.15 * f / amt.max(0.25)).clamp(0.42, 2.05)
            } else if from_right_ledge && !from_left_ledge {
                let f = (-self.flux[i]).max(0.);
                -(0.55 + 1.15 * f / amt.max(0.25)).clamp(0.42, 2.05)
            } else {
                // Single-hole vertical gap bounded on both sides: drop straight through.
                0.0
            };
            // Verify the target horizontal trajectory isn't immediately blocked.
            let next_x = ((x as f32 + 0.5 + raw_flux).floor() as isize).clamp(0, w as isize - 1) as usize;
            let vx = if solid[(y * w + next_x) / 2] != 0 || solid[((y + 1) * w + next_x) / 2] != 0 {
                0.0
            } else {
                raw_flux
            };
            let take = amt.min(2.4);
            let py = (y * 4) as f32 + (4. - amt * 0.5).clamp(0.5, 3.5);
            if self.spawn_parcel(x as f32 + 0.5, py, vx, 1.15, take) {
                self.depth[i] -= take;
            }
        }
    }

    pub(super) fn advance_parcels(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if w == 0 || h == 0 || self.parcels.is_empty() {
            return;
        }
        let max_x = w as f32 - 0.01;
        let max_y = (h * 4) as f32 - 0.01;
        let wind = self.wind;

        let mut remaining = Vec::with_capacity(self.parcels.len());
        let parcels = std::mem::take(&mut self.parcels);

        for mut p in parcels {
            if p.volume <= 1e-4 {
                continue;
            }
            let (x0, y0) = (p.x, p.y);
            p.vy = (p.vy + FALL_GRAVITY).min(MAX_FALL_VY);
            if p.vx.abs() > 0.01 || wind.abs() > 0.05 {
                p.vx += 0.035 * (wind * 1.35 - p.vx);
            }
            let steps = (p.vx.abs().max(p.vy).ceil() as usize).clamp(1, 6);
            let dx = p.vx / steps as f32;
            let dy = p.vy / steps as f32;
            let mut landed = false;
            let mut cur_x = x0;
            let mut cur_y = y0;

            for _ in 0..steps {
                let mut nx = cur_x + dx;
                let ny = cur_y + dy;
                if nx < 0.05 {
                    nx = 0.05;
                    p.vx = -p.vx * 0.3;
                } else if nx > max_x {
                    nx = max_x;
                    p.vx = -p.vx * 0.3;
                }
                let ix = (nx as usize).min(w - 1);
                let iy = ((ny / 4.) as usize).min(h - 1);
                let cell_i = iy * w + ix;

                // Floor impact.
                if ny >= max_y {
                    self.deposit_impact(solid, ix, h - 1, p.volume, p.vx, p.vy);
                    cur_x = nx;
                    cur_y = max_y;
                    landed = true;
                    break;
                }

                // Obstacle collision: bounce off vertical face or land on top of ledge.
                if solid[cell_i / 2] != 0 {
                    let prev_ix = (cur_x as usize).min(w - 1);
                    let prev_iy = ((cur_y / 4.) as usize).min(h - 1);
                    if prev_iy < iy && solid[(prev_iy * w + ix) / 2] == 0 {
                        // Hit top of horizontal ledge: deposit & splatter sideways!
                        self.deposit_impact(solid, ix, prev_iy, p.volume, p.vx, p.vy * 0.85);
                        cur_x = nx;
                        cur_y = (iy * 4) as f32 - 0.2;
                        landed = true;
                        break;
                    } else if prev_ix != ix && solid[(iy * w + prev_ix) / 2] == 0 {
                        // Glanced off side wall of obstacle.
                        nx = cur_x;
                        p.vx = -p.vx * 0.25;
                    } else {
                        self.deposit_impact(solid, prev_ix, prev_iy, p.volume, p.vx, p.vy * 0.5);
                        landed = true;
                        break;
                    }
                }

                // Standing pool impact: check if cell holds supported water and parcel crossed waterline.
                let d = self.depth[cell_i];
                let supported = iy + 1 == h
                    || solid[(cell_i + w) / 2] != 0
                    || self.depth[cell_i + w] >= FULL - 0.15;
                if supported && d > 0.05 {
                    let surface_y = (iy * 4) as f32 + (FULL - d.min(FULL));
                    if ny >= surface_y {
                        self.deposit_impact(solid, ix, iy, p.volume, p.vx, p.vy);
                        cur_x = nx;
                        cur_y = surface_y;
                        landed = true;
                        break;
                    }
                }

                cur_x = nx;
                cur_y = ny;
            }

            let tone = (135. + (p.volume * 55.).min(115.)) as u8;
            if p.volume >= 0.55 {
                self.plot_wfx_line(x0, y0, cur_x, cur_y, WFX_STREAM, tone);
            } else if p.volume >= 0.14 {
                self.plot_wfx(cur_x.round() as i32, cur_y.round() as i32, WFX_STREAM, tone);
            }

            if !landed {
                p.x = cur_x;
                p.y = cur_y;
                remaining.push(p);
            }
        }
        self.parcels = remaining;
    }

    fn deposit_impact(
        &mut self,
        solid: &[u8],
        ix: usize,
        iy: usize,
        mut volume: f32,
        vx: f32,
        vy: f32,
    ) {
        let (w, h) = (self.w, self.h);
        // Deposit volume upward from `(ix, iy)` first, then immediate neighbors if saturated.
        for y in (0..=iy.min(h - 1)).rev() {
            let i = y * w + ix;
            if solid[i / 2] != 0 {
                continue;
            }
            let take = volume.min((FULL - self.depth[i]).max(0.));
            if take > 0. {
                self.depth[i] += take;
                self.first = self.first.min(y);
                volume -= take;
                if volume <= 1e-5 {
                    break;
                }
            }
        }
        if volume > 1e-5 {
            let spill = self.park_excess(solid, ix, iy, volume, &mut [(0, 0.); 3]);
            if spill > 1e-5 {
                self.drained_dots += spill as f64;
            }
        }

        // Convert vertical plunge kinetic energy into outward crater-and-crown surface waves,
        // horizontal jet momentum, foam turbulence, and entrained underwater air bubbles!
        let strength = (0.34 * vy * (0.35 + volume.min(FULL) * 0.45)).min(2.2);
        if ix > 0 {
            self.add_impulse(ix - 1, -strength + 0.35 * vx);
            let li = iy * w + ix - 1;
            if solid[li / 2] == 0 {
                self.flux[li] = (self.flux[li] - 0.42 * strength).clamp(-FULL, FULL);
            }
        }
        if ix + 1 < w {
            self.add_impulse(ix, strength + 0.35 * vx);
            let ri = iy * w + ix;
            if solid[ri / 2] == 0 {
                self.flux[ri] = (self.flux[ri] + 0.42 * strength).clamp(-FULL, FULL);
            }
        }
        if vy > 1.35 {
            self.add_foam(iy, ix, (0.14 * vy * volume.min(2.)).min(0.85));
        }
        if vy > 2.2 && iy + 1 < h && self.depth[(iy + 1) * w + ix] >= FULL - 0.2 {
            self.spawn_bubble(ix as f32 + 0.5 + vx * 0.2, ((iy + 1) * 4 + 2) as f32);
        }
    }

    /// Park airborne parcels into `self.depth` at the end of `step()` so total
    /// `self.depth` sum equals 100% of water volume at every step boundary.
    pub(super) fn park_parcels(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if w == 0 || h == 0 {
            self.parcels.clear();
            return;
        }
        let mut kept = Vec::with_capacity(self.parcels.len());
        for mut p in std::mem::take(&mut self.parcels) {
            p.slots = [(0, 0.); 3];
            let ix = (p.x as usize).min(w - 1);
            let iy = ((p.y / 4.) as usize).min(h - 1);
            let leftover = self.park_excess(solid, ix, iy, p.volume, &mut p.slots);
            if leftover > 1e-5 {
                self.drained_dots += leftover as f64;
            }
            p.volume -= leftover;
            if p.volume > 1e-4 {
                kept.push(p);
            }
        }
        self.parcels = kept;
    }

    fn park_excess(
        &mut self,
        solid: &[u8],
        ix: usize,
        iy: usize,
        mut volume: f32,
        slots: &mut [(u32, f32); 3],
    ) -> f32 {
        let (w, h) = (self.w, self.h);
        let mut slot_k = 0;
        let candidates = [
            (ix, iy),
            (ix, iy.saturating_sub(1)),
            (ix.saturating_sub(1), iy),
            ((ix + 1).min(w - 1), iy),
            (ix, (iy + 1).min(h - 1)),
        ];
        for (cx, cy) in candidates {
            if volume <= 1e-5 {
                break;
            }
            let i = cy * w + cx;
            if solid[i / 2] != 0 {
                continue;
            }
            let take = volume.min((FULL - self.depth[i]).max(0.));
            if take > 0. {
                self.depth[i] += take;
                self.first = self.first.min(cy);
                volume -= take;
                if slot_k < slots.len() {
                    slots[slot_k] = (i as u32, take);
                    slot_k += 1;
                }
            }
        }
        if volume > 1e-5 {
            for i in (0..w * h).rev() {
                if solid[i / 2] != 0 {
                    continue;
                }
                let take = volume.min((FULL - self.depth[i]).max(0.));
                if take > 0. {
                    self.depth[i] += take;
                    self.first = self.first.min(i / w);
                    volume -= take;
                    if slot_k < slots.len() {
                        slots[slot_k] = (i as u32, take);
                        slot_k += 1;
                    }
                    if volume <= 1e-5 {
                        break;
                    }
                }
            }
        }
        volume
    }

    pub(super) fn spawn_bubble(&mut self, x: f32, y: f32) {
        if self.bubbles.len() >= MAX_BUBBLES || self.w == 0 || self.h == 0 {
            return;
        }
        let seed = self.next_rand();
        let phase = (seed & 1023) as f32 * (std::f32::consts::TAU / 1024.);
        let vy = 0.58 + ((seed >> 10) & 255) as f32 / 255. * 0.42;
        self.bubbles.push(Bubble {
            x: x.clamp(0.5, self.w as f32 - 0.5),
            y: y.clamp(1.0, (self.h * 4) as f32 - 1.0),
            vy,
            phase,
            life: 0,
        });
    }

    pub(super) fn advance_bubbles(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if w == 0 || h == 0 || self.bubbles.is_empty() {
            return;
        }
        let mut live = Vec::with_capacity(self.bubbles.len());
        for mut b in std::mem::take(&mut self.bubbles) {
            b.life += 1;
            if b.life > 220 {
                continue;
            }
            b.phase += 0.34;
            let wobble = 0.22 * b.phase.sin() + self.wind * 0.04;
            let mut nx = (b.x + wobble).clamp(0.4, w as f32 - 0.4);
            let mut ny = b.y - b.vy;
            if ny < 0.5 {
                continue;
            }
            let mut ix = (nx as usize).min(w - 1);
            let iy = ((ny / 4.) as usize).min(h - 1);
            let cell_i = iy * w + ix;

            // Under a horizontal submerged text ceiling, slide sideways toward an edge!
            if solid[cell_i / 2] != 0 {
                ny = b.y;
                let dir = if (b.phase.cos()) >= 0. { 0.65 } else { -0.65 };
                let try_x = (b.x + dir).clamp(0.4, w as f32 - 0.4);
                let try_ix = (try_x as usize).min(w - 1);
                let cur_iy = ((b.y / 4.) as usize).min(h - 1);
                if solid[(cur_iy * w + try_ix) / 2] == 0 {
                    nx = try_x;
                    ix = try_ix;
                } else {
                    continue;
                }
            }

            let cur_iy = ((ny / 4.) as usize).min(h - 1);
            let ci = cur_iy * w + ix;
            let d = self.depth[ci];
            let surf_y = (cur_iy * 4) as f32 + (FULL - d.min(FULL));
            // Pop at the free surface with a gentle outward capillary ring!
            if d < 0.25 || ny <= surf_y + 0.35 && (cur_iy == 0 || self.depth[ci - w] < 0.1) {
                if ix > 0 {
                    self.add_impulse(ix - 1, -0.16);
                }
                if ix + 1 < w {
                    self.add_impulse(ix, 0.16);
                }
                self.add_foam(cur_iy, ix, 0.16);
                continue;
            }

            b.x = nx;
            b.y = ny;
            self.plot_wfx(b.x as i32, b.y as i32, WFX_BUBBLE, 205);
            live.push(b);
        }
        self.bubbles = live;
    }
}
