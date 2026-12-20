//! Ambient pane effects and weather scenes. Positions use the 2 by 4 Braille lattice.
use std::slice;

mod air;
mod boids;
mod catalog;
mod daylight;
mod wildlife;
use super::local::Sky;

const SNOW: i32 = 0;
const SAND: i32 = 1;
const FLOCK: i32 = 2;
const SUN: i32 = 3;
const FOG: i32 = 4;
const BREEZE: i32 = 5;
pub(super) const DOT: [u8; 8] = [1, 8, 2, 16, 4, 32, 64, 128];

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
struct Cell {
    dots: u8,
    tone: u8,
    light: u8,
    flakes: u8,
    kind: u8,
    tint: u8,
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
    hops: Vec<(usize, u8)>,
    birds: Vec<boids::Boid>,
    leaves: Vec<air::Leaf>,
    life: bool,
    sand_source: Option<(usize, usize)>,
    sparrow: wildlife::Sparrow,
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
        self.dot_kind(x, y, tone, 0);
    }

    fn dot_kind(&mut self, x: i32, y: i32, tone: u8, kind: u8) {
        if x < 0 || y < 0 {
            return;
        }
        let (x, y) = (x as usize, y as usize);
        if x >= self.w || y >= self.h {
            return;
        }
        let c = &mut self.cells[(y / 4) * (self.w / 2) + x / 2];
        c.dots |= DOT[(y % 4) * 2 + x % 2];
        if tone >= c.tone || kind > c.kind {
            c.tone = c.tone.max(tone);
            if kind != 0 {
                c.kind = kind;
            }
        }
    }

    fn size(&mut self, w: usize, h: usize) {
        self.cells.resize(w * h / 8, Cell::default());
        if self.kind == SNOW || self.kind == SAND || !self.grains.is_empty() {
            let mut next = vec![0; w * h];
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
        if self.kind == BREEZE {
            self.leaves.clear();
        }
        self.w = w;
        self.h = h;
    }

    #[cfg(test)]
    fn advance(&mut self, mask: &[u8], steps: u32) {
        self.advance_over(mask, &[], steps);
    }

    fn advance_over(&mut self, mask: &[u8], depth: &[f32], steps: u32) {
        self.cells.fill(Cell::default());
        for k in 0..steps {
            self.tick = self.tick.wrapping_add(1);
            let draw = k + 1 == steps;
            match self.kind {
                SNOW | SAND => self.granular(mask, depth, draw),
                FLOCK => self.fly(depth, draw),
                FOG => {
                    if draw {
                        let t = self.tick as f32 * 0.016;
                        self.draw_fog(1.0);
                        self.draw_wildlife(mask, depth, t);
                    }
                }
                BREEZE => {
                    self.step_breeze(mask, depth, draw, 1.0);
                    if draw {
                        let t = self.tick as f32 * 0.016;
                        self.draw_wildlife(mask, depth, t);
                    }
                }
                SUN => {
                    if draw {
                        self.sun(mask, depth);
                    }
                    if self.sky.snow != 0 || !self.grains.is_empty() {
                        if self.grains.is_empty() {
                            self.grains.resize(self.w * self.h, 0);
                        }
                        self.granular(mask, depth, draw);
                    }
                }
                _ => {}
            }
        }
    }

    // Find the top of the first continuous pool below this column.
    // Ignore thin films and airborne parcels when steering above the water.
    fn surface(&self, depth: &[f32], x: usize) -> f32 {
        if depth.is_empty() {
            return self.h as f32;
        }
        let mut y = self.h as f32;
        for row in depth.rchunks_exact(self.w) {
            let d = row[x.min(self.w - 1)];
            if d < 0.5 {
                break;
            }
            y -= d;
            if d < 3.5 {
                break;
            }
        }
        y
    }

    fn granular(&mut self, mask: &[u8], depth: &[f32], draw: bool) {
        let (w, h) = (self.w, self.h);
        if w == 0 || h == 0 {
            return;
        }
        let sand = self.kind == SAND;
        let time = self.tick as f32 * 0.016;
        let gust = (time * 0.87).sin() + 0.6 * (time * 1.73).cos() + self.sky.wind * 1.8;
        let amount = if self.kind == SUN && self.sky.snow == 0 {
            0
        } else if self.sky.air == super::nws::Air::Blizzard {
            (w / 24).clamp(4, 30)
        } else if sand {
            (w / 18).clamp(1, 32)
        } else {
            (w / 100).clamp(1, 10)
        };
        let origin = (0.5 + 0.38 * (time * 0.62).sin()) * w as f32;
        let source = self.sand_source.map(|(x, y)| (x.min(w - 1), y.min(h - 1)));
        for _ in 0..amount {
            let x = if let Some((x, _)) = source {
                (x + self.random() % 5).saturating_sub(2).min(w - 1)
            } else if sand {
                (origin as usize + self.random() % 9).min(w - 1)
            } else {
                self.random() % w
            };
            let y = source.map_or(0, |(_, y)| y);
            self.grains[y * w + x] = 100 + (self.random() % 150) as u8;
        }
        let wall = |i: usize| !mask.is_empty() && mask[i / w / 4 * (w / 2) + i % w / 2] != 0;
        for y in (0..h).rev() {
            for x in 0..w {
                let i = y * w + x;
                let tone = self.grains[i];
                if tone < 2 {
                    continue;
                }
                let random = self.random();
                let mut j = i;
                let blocked = wall(i);
                if blocked {
                    self.grains[i] = 0;
                    j = i - y % 4 * w;
                    if j < w || wall(j - w) || self.grains[j - w] != 0 {
                        continue;
                    }
                    self.grains[j - w] = 1;
                    self.hops.push((j - w, tone));
                    continue;
                }
                let falling = y + 1 < h && !wall(i + w) && self.grains[i + w] == 0;
                // The pool stores two depths per cell, measured up from the bottom.
                let wet = !depth.is_empty() && depth[y / 4 * w + x] > 3.5 - (y % 4) as f32;
                if wet && !sand {
                    // Snow leaves the frozen layer on contact. Only rain feeds the pool.
                    self.grains[i] = 0;
                    continue;
                }
                if wet && falling {
                    if self.tick.is_multiple_of(3) {
                        j = i + w;
                    }
                } else if falling && (sand || (random & 255) < tone as usize / 2) {
                    j = i + w;
                    let wind_push = if sand { 45 } else { 115 };
                    if (random >> 8 & 255) < wind_push {
                        let right = (random >> 16 & 255) as f32 + gust * 85. > 128.;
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
                    // Wind-driven dune saltation: gusts hop exposed crest grains downwind!
                    if sand
                        && !wet
                        && gust.abs() > 1.2
                        && j == i
                        && y > 1
                        && self.grains[i - w] == 0
                        && (random & 63) == 0
                    {
                        let right = gust >= 0.;
                        if (right && x + 1 < w) || (!right && x > 0) {
                            let hop = if right { i - w + 1 } else { i - w - 1 };
                            if !wall(hop) && self.grains[hop] == 0 {
                                j = hop;
                            }
                        }
                    }
                }
                if !sand
                    && !depth.is_empty()
                    && depth[j / w / 4 * w + j % w] > 3.5 - (j / w % 4) as f32
                {
                    self.grains[i] = 0;
                    continue;
                }
                if j != i {
                    self.grains[i] = 0;
                    if j < i {
                        // Reserve an upward hop until the bottom-up sweep
                        // finishes. Each grain moves once per step.
                        self.grains[j] = 1;
                        self.hops.push((j, tone));
                        continue;
                    }
                    self.grains[j] = tone;
                }
                if !falling && random.is_multiple_of(if sand { 1100 } else { 3200 }) {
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
        for k in 0..self.hops.len() {
            let (j, tone) = self.hops[k];
            self.grains[j] = tone;
            if draw {
                let (x, y) = (j % w, j / w);
                if self.kind == SUN {
                    self.cells[y / 4 * (w / 2) + x / 2].flakes |= DOT[y % 4 * 2 + x % 2];
                } else {
                    self.dot(x as i32, y as i32, tone);
                }
            }
        }
        self.hops.clear();
    }

    fn sun(&mut self, mask: &[u8], depth: &[f32]) {
        let t = self.tick as f32 * 0.016;
        self.sky_light(t);
        self.draw_atmosphere(mask, depth);
        self.draw_wildlife(mask, depth, t);
    }
}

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
extern "C" fn bm_scene_set_life(s: &mut Scene, enabled: bool) {
    s.life = enabled;
}

#[no_mangle]
extern "C" fn bm_scene_disturb(s: &mut Scene, row: i32, col: i32) {
    let (x, y) = (col * 2 + 1, row * 4 + 2);
    if s.kind == SAND {
        s.sand_source = Some((x as usize, y as usize));
    } else {
        s.startle_sparrow(x as f32, y as f32);
    }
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
        hops: vec![],
        birds: vec![],
        leaves: vec![],
        life: true,
        sand_source: None,
        sparrow: wildlife::Sparrow::Absent,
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
    depth: *const f32,
    steps: u32,
) -> *const Cell {
    let (w, h) = (cols as usize * 2, rows as usize * 4);
    if (s.w, s.h) != (w, h) {
        s.size(w, h);
    }
    let mask_slice = if mask.is_null() {
        &[]
    } else {
        slice::from_raw_parts(mask, w * h / 8)
    };
    let water = if depth.is_null() {
        &[]
    } else {
        slice::from_raw_parts(depth, w * (h / 4))
    };
    s.advance_over(mask_slice, water, steps);
    s.cells.as_ptr()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_frames_match_separate_steps() {
        for kind in [SNOW, SAND, SUN, FLOCK, FOG, BREEZE] {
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
    fn sand_follows_the_pointer_and_sinks_to_the_floor() {
        let mut s = unsafe { Box::from_raw(bm_scene_create(SAND, 42)) };
        s.size(80, 48);
        bm_scene_disturb(&mut s, 6, 4);
        let mut depth = [0.; 80 * 12];
        depth[6 * 80..].fill(4.);
        s.advance_over(&[], &depth, 1);
        assert!(s.grains[26 * 80 + 7..26 * 80 + 12].iter().any(|&g| g > 0));
        assert!(s.grains[27 * 80..].iter().all(|&g| g == 0));
        bm_scene_disturb(&mut s, 4, 35);
        s.advance_over(&[], &depth, 1);
        assert!(s.grains[19 * 80 + 68..19 * 80 + 75].iter().any(|&g| g > 0));
        s.advance_over(&[], &depth, 65);
        assert!(s.grains[47 * 80..47 * 80 + 16].iter().any(|&g| g > 0));
        s.size(12, 8);
        s.advance(&[], 2);
    }

    #[test]
    fn snow_melts_and_leaves_drift_at_the_waterline() {
        let mut depth = [0.; 80 * 12];
        depth[6 * 80..].fill(4.);
        let mut s = unsafe { Box::from_raw(bm_scene_create(SNOW, 42)) };
        s.size(80, 48);
        s.grains[28 * 80] = 250;
        s.advance_over(&[], &depth, 200);
        assert!(s.grains[..24 * 80].iter().any(|&g| g != 0));
        assert!(s.grains[24 * 80..].iter().all(|&g| g == 0));
        let mut b = unsafe { Box::from_raw(bm_scene_create(BREEZE, 42)) };
        b.size(80, 48);
        b.advance_over(&[], &depth, 200);
        assert!(b.leaves.iter().all(|l| l.y < 24.));
        assert!(b.leaves.iter().any(|l| l.y >= 22. && l.vx != 0.));
    }

    #[test]
    fn fog_drifts_across_text_without_outlining_it() {
        let mut scene = unsafe { Box::from_raw(bm_scene_create(FOG, 42)) };
        scene.life = false;
        scene.size(240, 120);
        let mut text = [0; 120 * 30];
        text[24 * 120 + 20..24 * 120 + 100].fill(1);
        scene.advance(&text, 1);
        let first = scene.cells.clone();
        assert!(first.iter().all(|c| c.dots == 0));
        for half in [0, 60] {
            assert!(first
                .as_chunks::<120>()
                .0
                .iter()
                .any(|row| row[half..half + 60].iter().any(|c| c.light > 20)));
        }
        scene.tick = 0;
        scene.advance(&[], 1);
        assert_eq!(first, scene.cells);
        scene.advance(&[], 64);
        assert_ne!(first, scene.cells);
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
