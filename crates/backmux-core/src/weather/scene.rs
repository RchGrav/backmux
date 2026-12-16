//! Ambient pane effects. Positions use the 2 by 4 Braille lattice.
use std::slice;

mod boids;
mod catalog;
mod daylight;
use super::local::Sky;

const SNOW: i32 = 0;
const SAND: i32 = 1;
const FLOCK: i32 = 2;
const SUN: i32 = 3;
pub(super) const DOT: [u8; 8] = [1, 8, 2, 16, 4, 32, 64, 128];

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
struct Cell {
    dots: u8,
    tone: u8,
    light: u8,
    flakes: u8,
}

struct Scene {
    kind: i32,
    seed: u32,
    tick: u32,
    sky: Sky,
    w: usize,
    h: usize,
    cells: Vec<Cell>,
    grains: Vec<u8>,
    birds: Vec<boids::Boid>,
}

pub(super) fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^ (x >> 16)
}

impl Scene {
    fn random(&mut self) -> usize {
        self.seed = self.seed.wrapping_add(0x9e3779b9);
        hash(self.seed) as usize
    }
    fn dot(&mut self, x: i32, y: i32, tone: u8) {
        let (x, y) = (x as usize, y as usize);
        if x >= self.w || y >= self.h {
            return;
        }
        let c = &mut self.cells[(y / 4) * (self.w / 2) + x / 2];
        c.dots |= DOT[(y % 4) * 2 + x % 2];
        c.tone = c.tone.max(tone);
    }
    fn size(&mut self, w: usize, h: usize) {
        self.cells.resize(w * h / 8, Cell::default());
        if self.kind == SNOW || self.kind == SAND || !self.grains.is_empty() {
            let mut next = vec![0; w * h];
            // A rising floor lifts only grains in its path. When it drops,
            // the old pile keeps its coordinates until gravity moves it.
            for x in 0..self.w.min(w) {
                let mut ceiling = h;
                for y in (0..self.h).rev() {
                    let tone = self.grains[y * self.w + x];
                    if tone != 0 {
                        ceiling = y.min(ceiling - 1);
                        next[ceiling * w + x] = tone;
                        if ceiling == 0 {
                            break;
                        }
                    }
                }
            }
            self.grains = next;
        }
        if self.kind == FLOCK {
            self.resize_flock(w, h);
        }
        self.w = w;
        self.h = h;
    }

    // A fast frame can contain several physics steps. Only the final
    // positions and sunbeams need projection onto terminal cells.
    fn advance(&mut self, mask: &[u8], steps: u32) {
        self.cells.fill(Cell::default());
        for k in 0..steps {
            self.tick = self.tick.wrapping_add(1);
            let draw = k + 1 == steps;
            match self.kind {
                SNOW | SAND => self.granular(mask, draw),
                FLOCK => self.fly(draw),
                SUN => {
                    if draw {
                        self.sun();
                    }
                    if self.sky.snow != 0 || !self.grains.is_empty() {
                        if self.grains.is_empty() {
                            self.grains.resize(self.w * self.h, 0);
                        }
                        self.granular(mask, draw);
                    }
                }
                _ => {}
            }
        }
    }

    fn granular(&mut self, mask: &[u8], draw: bool) {
        let (w, h) = (self.w, self.h);
        let sand = self.kind == SAND;
        let time = self.tick as f32 * 0.016;
        let gust = (time * 0.87).sin() + 0.6 * (time * 1.73).cos() + self.sky.wind * 1.8;
        let amount = if self.kind == SUN && self.sky.snow == 0 {
            0
        } else if self.sky.air == super::nws::Air::Blizzard {
            (w / 32).clamp(3, 24)
        } else if sand {
            (w / 18).clamp(1, 32)
        } else {
            (w / 110).clamp(1, 8)
        };
        let origin = (0.5 + 0.38 * (time * 0.62).sin()) * w as f32;
        for _ in 0..amount {
            let x = if sand {
                (origin as usize + self.random() % 7).min(w - 1)
            } else {
                self.random() % w
            };
            self.grains[x] = 100 + (self.random() % 150) as u8;
        }
        let wall = |i: usize| mask[i / w / 4 * (w / 2) + i % w / 2] != 0;
        // Bottom up, so a falling grain advances only once. Snow adheres on
        // contact. Sand keeps sliding until both diagonals are supported.
        for y in (0..h).rev() {
            for x in 0..w {
                let i = y * w + x;
                let tone = self.grains[i];
                if tone == 0 {
                    continue;
                }
                let random = self.random();
                let mut j = i;
                let blocked = wall(i);
                if blocked {
                    // A new glyph pushes grains to the nearest face.
                    self.grains[i] = 0;
                    j = i - y % 4 * w;
                    if j < w || wall(j - w) || self.grains[j - w] != 0 {
                        continue;
                    }
                    self.grains[j - w] = tone;
                    continue;
                }
                let falling = y + 1 < h && !wall(i + w) && self.grains[i + w] == 0;
                if falling && (sand || (random & 255) < tone as usize / 2) {
                    j = i + w;
                    if !sand && (random >> 8 & 255) < 100 {
                        let right = (random >> 16 & 255) as f32 + gust * 80. > 128.;
                        let side = if right && x + 1 < w {
                            j + 1
                        } else if !right && x > 0 {
                            j - 1
                        } else {
                            j
                        };
                        if !wall(side) && self.grains[side] == 0 {
                            j = side;
                        }
                    }
                } else if !falling && y + 1 < h && (sand || random & 31 == 0) {
                    for right in [random & 32 == 0, random & 32 != 0] {
                        if (right && x + 1 == w) || (!right && x == 0) {
                            continue;
                        }
                        let side = if right { i + 1 } else { i - 1 };
                        if !wall(side)
                            && !wall(side + w)
                            && self.grains[side] == 0
                            && self.grains[side + w] == 0
                        {
                            j = side + w;
                            break;
                        }
                    }
                }
                if j != i {
                    self.grains[i] = 0;
                    self.grains[j] = tone;
                }
                if !falling && random % (if sand { 1100 } else { 3200 }) == 0 {
                    self.grains[j] = 0;
                    continue;
                }
                if !draw {
                    continue;
                }
                if self.kind == SUN {
                    let (x, y) = (j % w, j / w);
                    self.cells[y / 4 * (w / 2) + x / 2].flakes |= DOT[y % 4 * 2 + x % 2];
                    continue;
                }
                self.dot((j % w) as i32, (j / w) as i32, tone);
                if !sand && falling && tone > 243 && y > 0 {
                    self.dot(x as i32 - 1, y as i32, tone);
                    self.dot(x as i32 + 1, y as i32, tone);
                    self.dot(x as i32, y as i32 - 1, tone);
                }
            }
        }
    }

    fn sun(&mut self) {
        let (w, h) = (self.w as f32, self.h as f32);
        let t = self.tick as f32 * 0.016;

        self.sky_light(t);
        if self.sky.daylight < 0.5
            || self.sky.cloud > 0.9
            || self.sky.rain > 0.
            || self.sky.snow != 0
            || self.sky.air != super::nws::Air::Normal
        {
            return;
        }
        // Distant gulls cross the sky independently. Draw only the final
        // step, with the wings held level between short bursts of flapping.
        let count = (self.w * self.h / 5000).clamp(1, 9);
        for i in 0..count {
            let id = hash(self.seed.wrapping_add(i as u32));
            let phase = (id & 255) as f32 / 256.;
            let depth = ((id >> 8) & 255) as f32 / 255.;
            let height = ((id >> 16) & 255) as f32 / 255.;
            let span = if depth > 0.55 { 4 } else { 3 };
            let travel = (phase * (w + 10.) + t * (8. + 8. * depth)) % (w + 10.) - 5.;
            let x = if id >> 31 == 0 { travel } else { w - travel };
            let cycle = t * (0.82 + phase * 0.4) + phase * 16.;
            let y = h * (0.10 + 0.42 * height + 0.05 * cycle.sin());
            let flap = (cycle * 9.).sin() * (cycle.cos() * 2.).clamp(0., 1.);
            let tone = (110. + depth * 55.) as u8;
            let (x, y) = (x.round() as i32, y.round() as i32);
            self.dot(x, y, tone);
            for side in [-1, 1] {
                for d in 1..=span {
                    let arch = if d == span { 1. } else { d.min(2) as f32 };
                    let lift = (arch + d as f32 * 0.72 * flap).round() as i32;
                    self.dot(x + side * d, y - lift, tone);
                }
            }
        }
    }
}

// Precipitation owns the physics clock. Project the same sky behind it
// without advancing another simulation or treating stars as obstacles.
#[no_mangle]
extern "C" fn bm_scene_stars(
    s: &mut Scene,
    sky: Sky,
    rows: u16,
    cols: u16,
    time: f32,
) -> *const Cell {
    s.sky = sky;
    s.size(cols as usize * 2, rows as usize * 4);
    s.cells.fill(Cell::default());
    s.stars(time);
    s.cells.as_ptr()
}

#[no_mangle]
extern "C" fn bm_scene_set_sky(s: &mut Scene, sky: Sky) {
    s.sky = sky;
}

#[no_mangle]
extern "C" fn bm_scene_create(kind: i32, seed: u32) -> *mut Scene {
    Box::into_raw(Box::new(Scene {
        kind,
        seed,
        w: 0,
        h: 0,
        tick: 0,
        sky: Sky::default(),
        cells: vec![],
        grains: vec![],
        birds: vec![],
    }))
}
#[no_mangle]
unsafe extern "C" fn bm_scene_free(scene: *mut Scene) {
    if !scene.is_null() {
        drop(Box::from_raw(scene));
    }
}
#[no_mangle]
unsafe extern "C" fn bm_scene_advance(
    s: &mut Scene,
    rows: i32,
    cols: i32,
    mask: *const u8,
    steps: u32,
) -> *const Cell {
    let (w, h) = (cols as usize * 2, rows as usize * 4);
    if (s.w, s.h) != (w, h) {
        s.size(w, h);
    }
    s.advance(slice::from_raw_parts(mask, w * h / 8), steps);
    s.cells.as_ptr()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_frames_match_separate_steps() {
        for kind in [SNOW, SAND, SUN, FLOCK] {
            let mut a = unsafe { Box::from_raw(bm_scene_create(kind, 42)) };
            let mut b = unsafe { Box::from_raw(bm_scene_create(kind, 42)) };
            for (w, h) in [(84, 72), (48, 84), (100, 52)] {
                let mut wall = vec![0; w * h / 8];
                wall[w..w + 10].fill(1);
                a.size(w, h);
                b.size(w, h);
                for _ in 0..20 {
                    a.advance(&wall, 4);
                    for _ in 0..4 {
                        b.advance(&wall, 1);
                    }
                    assert_eq!(a.cells, b.cells);
                    assert_eq!(a.grains, b.grains);
                }
            }
        }
    }

    #[test]
    fn sun_draws_moving_gulls_without_running_the_flock() {
        let mut s = unsafe { Box::from_raw(bm_scene_create(SUN, 42)) };
        s.size(200, 120);
        s.advance(&[], 1);
        let gulls = |s: &Scene| {
            s.cells
                .iter()
                .enumerate()
                .filter(|(_, c)| c.tone > 0 && c.tone < 255)
                .map(|(i, c)| (i, c.dots))
                .collect::<Vec<_>>()
        };
        assert!(s.cells.iter().any(|c| c.light > 0));
        assert!(s.cells.iter().all(|c| c.tone < 255));
        let before = gulls(&s);
        assert!(!before.is_empty());
        s.advance(&[], 60);
        assert!(s.birds.is_empty());
        assert_ne!(before, gulls(&s));
    }

    #[test]
    fn lowering_the_floor_releases_the_pile() {
        for kind in [SNOW, SAND] {
            let mut s = unsafe { Box::from_raw(bm_scene_create(kind, 42)) };
            s.size(32, 24);
            s.grains[23 * 32..].fill(240);
            s.size(32, 144);
            assert!(s.grains[24 * 32..].iter().all(|&v| v == 0));
            s.advance(&[0; 576], 8);
            assert!(s.grains[24 * 32..32 * 32].contains(&240));
            assert!(s.grains[32 * 32..].iter().all(|&v| v == 0));
            s.size(32, 24);
            assert!(s.grains[23 * 32..].contains(&240));
        }
    }

    #[test]
    fn grains_stop_at_a_ledge_and_fall_when_it_scrolls_away() {
        for kind in [SNOW, SAND] {
            let mut s = unsafe { Box::from_raw(bm_scene_create(kind, 42)) };
            s.size(32, 24);
            let mut mask = [0; 96];
            mask[48..64].fill(1);
            for _ in 0..160 {
                s.advance(&mask, 1);
            }
            assert!(s.grains[11 * 32..12 * 32].iter().any(|&g| g > 0));
            assert!(s.grains[12 * 32..].iter().all(|&g| g == 0));
            mask.fill(0);
            for _ in 0..160 {
                s.advance(&mask, 1);
            }
            assert!(s.grains[23 * 32..].iter().any(|&g| g > 0));
            s.size(16, 16);
            assert!(s.grains[15 * 16..].iter().any(|&g| g > 0));
        }
    }
}
