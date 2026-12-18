//! Ballistic free-fall waterfalls, parabolic ledge runoff, plunge foam,
//! and buoyant wobbling air bubbles.
use super::scene::DOT;
use super::{Pool, FULL};

const MAX_PARCELS: usize = 384;
const MAX_BUBBLES: usize = 160;
const FALL_GRAVITY: f32 = 0.24;
const FLIGHT_DT: f32 = 0.48;
const MAX_FALL_VY: f32 = 3.85;

pub(super) const WFX_STREAM: u8 = 1;
pub(super) const WFX_BUBBLE: u8 = 2;
pub(super) const WFX_FISH: u8 = 3;
pub(super) const WFX_FOWL: u8 = 4;
pub(super) const WFX_ICE: u8 = 5;

#[derive(Clone, Copy, Default)]
pub(super) struct Parcel {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub volume: f32,
    pub(super) age: u8,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Bubble {
    pub x: f32,
    pub y: f32,
    pub vy: f32,
    pub phase: f32,
    pub life: u16,
    slide: f32,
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
        if kind == super::ocean::ANGLER && self.actor.is_none() {
            self.actor = Some((dot_x / 2, dot_y / 4));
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

    /// The crown takes a small fraction of the incident drop. Its two
    /// droplets return through the ordinary collision path without splitting again.
    pub(super) fn rain_impact(&mut self, row: usize, x: usize, volume: f32, speed: f32) {
        if row >= self.h || x >= self.w || volume <= 0. {
            return;
        }
        let i = row * self.w + x;
        let surface = ((row + 1) * 4) as f32 - self.depth[i].min(FULL);
        if let Some(island) = self.ocean.as_mut() {
            island.rescue.hit(x, volume * speed);
            // The sea has an open boundary. Displace an equal volume
            // locally before applying the impulse and airborne fraction.
            let mut displaced = 0.;
            for y in row..self.h {
                let v = &mut self.depth[y * self.w + x];
                let share = (volume - displaced).min(*v);
                *v -= share;
                displaced += share;
                if displaced >= volume {
                    break;
                }
            }
            self.spilled += f64::from(displaced);
        }
        let mut landed = volume;
        if speed > 1.25 && surface > 1. {
            // A fast impact entrains part of the top two dots. Deeper
            // water contributes inertia but cannot be ejected directly.
            let share = volume * 0.08;
            let skim = self.depth[i].min(2.) * (speed - 1.25).min(1.5) * volume.min(1.) * 0.10;
            for sign in [-1., 1.] {
                let spread = (self.next_rand() & 255) as f32 / 255.;
                let vx = sign * speed * (0.14 + 0.16 * spread) + self.wind * 0.12;
                let vy = -speed * (0.48 + 0.18 * (1. - spread));
                if self.spawn_parcel(x as f32 + 0.5, surface - 0.6, vx, vy, share + skim) {
                    self.depth[i] -= skim;
                    landed -= share;
                }
            }
        }
        if !self.wet_floor(row, x, landed) {
            self.impact(row, x, landed, speed);
        }
    }

    pub(super) fn spawn_parcel(&mut self, x: f32, y: f32, vx: f32, vy: f32, volume: f32) -> bool {
        if volume <= 1e-4 {
            return false;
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
            age: 0,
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
            // Divide a pour into droplets with different trajectories. Any
            // water that cannot launch this step stays on the lip.
            let count = (take / 1.2).ceil();
            let share = take / count;
            for k in 0..count as usize {
                let spread = (k as f32 + 0.5) / count - 0.5;
                if !self.spawn_parcel(x as f32 + 0.5, py, vx * (1. + spread), 1.15 - spread, share) {
                    break;
                }
                self.depth[i] = (self.depth[i] - share).max(0.);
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

        let mut parcels = std::mem::take(&mut self.parcels);
        let mut live = 0;
        for i in 0..parcels.len() {
            let mut p = parcels[i];
            if p.volume <= 1e-4 {
                continue;
            }
            let (x0, y0) = (p.x, p.y);
            p.vy = (p.vy + FLIGHT_DT * FALL_GRAVITY).min(MAX_FALL_VY);
            if p.vx.abs() > 0.01 || wind.abs() > 0.05 {
                p.vx += FLIGHT_DT * 0.035 * (wind * 1.35 - p.vx);
            }
            let steps = (FLIGHT_DT * p.vx.abs().max(p.vy.abs())).ceil().clamp(1., 6.) as usize;
            let dx = FLIGHT_DT * p.vx / steps as f32;
            let dy = FLIGHT_DT * p.vy / steps as f32;
            let mut landed = false;
            let mut cur_x = x0;
            let mut cur_y = y0;

            for _ in 0..steps {
                let mut nx = cur_x + dx;
                let ny = (cur_y + dy).max(0.);
                if ny == 0. {
                    p.vy = 0.;
                }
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
                if supported && dy > 0. && d > 0.05 {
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

            p.age = p.age.saturating_add(1);
            let brightness = 65. + 90. * p.volume.min(1.) + 150. / (1. + 0.22 * f32::from(p.age));
            let tone = if landed { 255 } else { brightness as u8 };
            // Keep the mass of a fine spray, but fade the smallest
            // fragments after the crown instead of drawing a solid jet.
            if p.volume >= 0.14 || p.age <= 16 || landed {
                self.plot_wfx(cur_x as i32, cur_y as i32, WFX_STREAM, tone);
            }

            if !landed {
                p.x = cur_x;
                p.y = cur_y;
                parcels[live] = p;
                live += 1;
            }
        }
        parcels.truncate(live);
        self.parcels = parcels;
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
        if self.wet_floor(iy, ix, volume) {
            return;
        }
        let incoming = volume;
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
            self.spread_excess(solid, ix, iy, volume);
        }

        // Convert vertical plunge kinetic energy into outward crater-and-crown surface waves,
        // horizontal jet momentum, foam turbulence, and entrained underwater air bubbles!
        let strength = (0.34 * vy.abs() * incoming.min(FULL).sqrt()).min(2.2);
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
            self.add_foam(iy, ix, (0.19 * vy * incoming.min(2.)).min(0.85));
        }
        if incoming > 0.12 && vy > 2.2 && iy + 1 < h && self.depth[(iy + 1) * w + ix] >= FULL - 0.2 {
            self.spawn_bubble(ix as f32 + 0.5 + vx * 0.2, ((iy + 1) * 4 + 2) as f32);
        }
    }

    fn spread_excess(&mut self, solid: &[u8], ix: usize, iy: usize, mut volume: f32) {
        let (w, h) = (self.w, self.h);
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
            }
        }
        // The volume balance places any remaining overflow in free space.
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
            slide: 0.,
        });
    }

    pub(super) fn advance_bubbles(&mut self, solid: &[u8], paths: &[u8]) {
        let (w, h) = (self.w, self.h);
        if w == 0 || h == 0 || self.bubbles.is_empty() {
            return;
        }
        let mut live = 0;
        for index in 0..self.bubbles.len() {
            let mut b = self.bubbles[index];
            b.life += 1;
            if b.life > 220 {
                continue;
            }
            b.phase += 0.34;
            let mut ny = b.y - b.vy;
            if ny < 0.5 {
                continue;
            }
            let current = ((b.y / 4.) as usize).min(h - 1);
            let next = ((ny / 4.) as usize).min(h - 1);
            let cx = (b.x as usize).min(w - 1);
            let here = (current * w + cx) / 2;
            let above = (next * w + cx) / 2;
            let route = paths.get(above).copied().unwrap_or(0);
            let wall = matches!(solid[above], 2 | 4);
            let gate = route == 3 && !wall;
            let mut nx = b.x;
            if next != current && !gate && (route != 0 || solid[above] != 0) {
                // Latch the first consonant. Alternating letters must not
                // bounce the bubble in place under a submerged word.
                if b.slide == 0. {
                    b.slide = if route == 1 || route == 0 && b.phase.cos() < 0. {
                        -0.65
                    } else {
                        0.65
                    };
                }
                ny = b.y;
                for _ in 0..2 {
                    let x = b.x + b.slide;
                    if x >= 0.4 && x < w as f32 - 0.4 && solid[(current * w + x as usize) / 2] != 2
                    {
                        nx = x;
                        break;
                    }
                    b.slide = -b.slide;
                }
            } else {
                if next != current {
                    b.slide = 0.;
                }
                if !gate && next == current && solid[here] == 0 && b.slide == 0. {
                    let drift = 0.22 * b.phase.sin() + self.wind * 0.04;
                    let x = (b.x + drift).clamp(0.4, w as f32 - 0.4);
                    if solid[(current * w + x as usize) / 2] == 0 {
                        nx = x;
                    }
                }
            }
            let ix = nx as usize;
            let cur_iy = ((ny / 4.) as usize).min(h - 1);
            let ci = cur_iy * w + ix;
            let d = self.depth[ci];
            let surf_y = (cur_iy * 4) as f32 + (FULL - d.min(FULL));
            let submerged = cur_iy > 0 && self.depth[ci - w] >= 0.1;
            let passage = matches!(solid[ci / 2], 1 | 3 | 5)
                && paths.get(ci / 2) == Some(&3)
                && (submerged || cur_iy + 1 < h && self.depth[ci + w] > 0.1);
            let ceiling = cur_iy > 0 && solid[(ci - w) / 2] != 0;
            if !passage && (d < 0.25 || ny <= surf_y + 0.35 && !ceiling && !submerged) {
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
            self.bubbles[live] = b;
            live += 1;
        }
        self.bubbles.truncate(live);
    }
}

#[cfg(test)]
mod bubble_tests {
    use super::*;

    #[test]
    fn slide_follows_first_consonant_until_a_gap_even_under_reverse_letters() {
        for (direction, gap) in [(1, 2), (2, 6)] {
            for exit in [0, 3] {
                let mut p = Pool::default();
                let mut ceiling = [0; 9 * 6];
                let mut paths = ceiling;
                p.step(18, 6, &ceiling);
                p.depth.fill(4.);
                paths[18..27].fill(3 - direction);
                paths[22] = direction;
                paths[18 + gap] = exit;
                if exit == 3 {
                    ceiling[18 + gap] = 1;
                    p.depth[36 + gap * 2..38 + gap * 2].fill(0.);
                }
                p.spawn_bubble(9., 12.1);
                for _ in 0..20 {
                    p.advance_bubbles(&ceiling, &paths);
                    let b = p.bubbles[0];
                    if b.y < 12. {
                        assert_eq!(b.x as usize / 2, gap);
                    }
                    if b.y < 8. { break; }
                }
                assert!(p.bubbles[0].y < 8.);
            }
        }
    }
}
