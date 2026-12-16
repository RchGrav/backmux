//! Rainwater in a pane. Each half-column holds four dots per terminal row.
//! Water moves once per step under gravity. Lateral flow carries momentum
//! across steps so pressure changes travel along the surface.
use std::slice;
mod basin;
mod cover;
mod dividers;
mod dust;
mod local;
mod location;
mod nws;
mod outlet;
mod resize;
mod scene;

const FULL: f32 = 4.0;

#[derive(Default)]
struct Pool {
    w: usize,
    h: usize,
    depth: Vec<f32>,
    cover: Vec<u8>,
    flux: Vec<f32>,
    spill: Vec<f32>,
    surface: Vec<basin::Surface>,
    vortex: outlet::Vortex,
    first: usize,
    draining: bool,
}

impl Pool {
    fn add(&mut self, y: usize, x: usize, volume: f32) {
        if y >= self.h || x >= self.w {
            return;
        }
        self.first = self.first.min(y);
        let i = y * self.w + x;
        self.depth[i] += volume;
        if x > 0 {
            self.flux[i - 1] -= 0.35;
        }
        self.flux[i] += 0.35;
    }

    fn step(&mut self, w: usize, h: usize, solid: &[u8]) {
        if self.w != w || self.h != h {
            self.resize(w, h);
        }
        let first = self.first;
        self.first = h;
        let mut carry = false;
        for y in (0..h).rev() {
            if y < first && !carry {
                break;
            }
            carry = false;
            let base = y * w;
            let mut wet = false;
            let mut gap = false;
            for x in 0..w {
                let i = base + x;
                let mut amount = self.depth[i] + self.spill[x];
                if amount == 0. {
                    gap |= y > 0 && solid[(i - w) / 2] != 0 && solid[i / 2] == 0;
                    continue;
                }
                let blocked = solid[i / 2] != 0;
                if !blocked && y + 1 < h {
                    if solid[(i + w) / 2] == 0 {
                        let mut space = FULL - self.depth[i + w];
                        if self.vortex.vented(x, h - y) {
                            // Air and descending water share the throat. Only part
                            // of a void travels up to the next row in one step.
                            space *= 0.18;
                        }
                        let fall = amount.min(space);
                        self.depth[i + w] += fall;
                        amount -= fall;
                        if fall > 0. {
                            self.first = self.first.min(y + 1);
                        }
                    } else if self.draining && solid[(i + w) / 2] == 1 && y + 2 < h {
                        // Only while DRAIN is open: seep trapped water down
                        // through text lines so water flows fast to the floor
                        // while letters still shape and slow it. Never exits
                        // below the bottom row (`dst < h`).
                        let mut dst = y + 2;
                        while dst < h && solid[(dst * w + x) / 2] == 1 {
                            dst += 1;
                        }
                        if dst < h && solid[(dst * w + x) / 2] == 0 {
                            let seep = amount.min(0.24).min(FULL - self.depth[dst * w + x]);
                            if seep > 0. {
                                self.depth[dst * w + x] += seep;
                                amount -= seep;
                                self.first = self.first.min(dst);
                            }
                        }
                    }
                }
                let keep = if blocked { 0. } else { amount.min(FULL) };
                self.depth[i] = keep;
                self.spill[x] = amount - keep;
                carry |= self.spill[x] > 0.;
                wet |= keep > 0.;
                gap |= keep < FULL && !blocked && y > 0 && solid[(i - w) / 2] != 0;
                if blocked {
                    self.flux[i] = 0.;
                }
            }
            if !wet {
                self.flux[base..base + w].fill(0.);
                continue;
            }
            self.first = y;
            if gap {
                self.refill(base, solid);
            }
            // Read every pressure difference from the same surface. An
            // in-place sweep lets a transfer cross multiple edges in one
            // step and can amplify a ripple each time the sweep reverses.
            for i in base..base + w - 1 {
                let a = self.depth[i];
                let b = self.depth[i + 1];
                if a + b == 0.
                    || solid[i / 2] != 0
                    || solid[(i + 1) / 2] != 0
                    || self.vortex.surface_edge(i - base, h - y)
                {
                    self.flux[i] = 0.;
                    continue;
                }
                // The surface solver owns momentum in connected deep water.
                // Keep this transfer for ledges and thin films.
                if y + 1 < h
                    && a > 0.
                    && b > 0.
                    && self.depth[i + w] == FULL
                    && self.depth[i + w + 1] == FULL
                    && ((a == FULL && b == FULL)
                        || y == 0
                        || (self.depth[i - w] == 0.
                            && self.depth[i + 1 - w] == 0.
                            && solid[(i - w) / 2] == 0
                            && solid[(i + 1 - w) / 2] == 0))
                {
                    self.flux[i] = 0.;
                    continue;
                }
                let mut pressure = a - b;
                // Drain from ledges even when both neighbouring depths match.
                if y + 1 < h {
                    let open = |j: usize| solid[j / 2] == 0 && self.depth[j] < FULL - 0.1;
                    if open(i + w) {
                        pressure -= 1.;
                    }
                    if open(i + w + 1) {
                        pressure += 1.;
                    }
                }
                self.flux[i] = (0.96 * self.flux[i] + 0.38 * pressure)
                    .clamp(-b.min(FULL - a), a.min(FULL - b));
            }
            // Two edges can drain or fill the same sample. Share its
            // available volume or free space before applying any transfers.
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
                if total > capacity {
                    let share = capacity * (left.abs() / total);
                    self.flux[i - 1] = share.copysign(left);
                    self.flux[i] = (capacity - share).copysign(right);
                }
            }
            self.flux[base + w - 1] = 0.;
            let mut left = 0.;
            for i in base..base + w {
                // Roundoff at a saturated edge must not become negative water.
                self.depth[i] = (self.depth[i] + (left - self.flux[i])).clamp(0., FULL);
                left = self.flux[i];
            }
        }
        // A column newly filled with text can push water out of its top.
        // Pour that overflow into remaining capacity before spilling overboard.
        if carry {
            let mut extra = self.spill.iter().sum::<f32>();
            self.spill.fill(0.);
            for i in (0..w * h).rev() {
                if extra <= 0. {
                    break;
                }
                if solid[i / 2] != 0 {
                    continue;
                }
                let take = extra.min(FULL - self.depth[i]);
                self.depth[i] += take;
                self.first = self.first.min(i / w);
                extra -= take;
            }
        }
        self.level(solid);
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
unsafe extern "C" fn bm_pool_step(
    pool: &mut Pool,
    rows: i32,
    cols: i32,
    solid: *const u8,
) -> cover::Water {
    let solid = slice::from_raw_parts(solid, rows as usize * cols as usize);
    pool.step(cols as usize * 2, rows as usize, solid);
    pool.frame(solid)
}

#[no_mangle]
extern "C" fn bm_pool_add(pool: &mut Pool, row: i32, x: i32, volume: f32) {
    pool.add(row as usize, x as usize, volume);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_isolated_splash_spreads_symmetrically_and_settles() {
        let mut pool = Pool::default();
        let solid = [0; 24];
        pool.step(48, 1, &solid);
        pool.depth.fill(1.);
        pool.add(0, 24, 0.7);
        pool.step(48, 1, &solid);
        assert!(pool.depth[23] > 1.);
        assert_eq!(pool.depth[23], pool.depth[25]);
        assert_eq!(pool.depth[22], 1.);
        assert_eq!(pool.depth[26], 1.);
        for _ in 0..1000 {
            pool.step(48, 1, &solid);
        }
        assert!(pool.depth.iter().all(|d| (d - 48.7 / 48.).abs() < 0.0001));
    }

    #[test]
    fn water_falls_into_new_rows_and_a_rising_floor_lifts_it() {
        let mut pool = Pool::default();
        let solid = [0; 32 * 8];
        pool.step(16, 2, &solid);
        for x in 0..16 {
            pool.add(1, x, 2.);
        }
        pool.step(16, 32, &solid);
        assert_eq!(&pool.depth[32..48], &[2.; 16]);
        assert!(pool.depth[48..].iter().all(|&d| d == 0.));
        for _ in 0..29 {
            pool.step(16, 32, &solid);
        }
        assert_eq!(&pool.depth[31 * 16..], &[2.; 16]);
        pool.step(16, 2, &solid);
        assert_eq!(&pool.depth[16..], &[2.; 16]);
    }

    #[test]
    fn water_passes_through_a_single_space() {
        let mut pool = Pool::default();
        let mut solid = [0; 80];
        solid[40..50].fill(1);
        pool.step(20, 8, &solid);
        for x in 0..20 {
            pool.add(3, x, 2.);
        }
        pool.step(20, 8, &solid);
        assert_eq!(pool.depth[80..].iter().sum::<f32>(), 0.);
        solid[45] = 0;
        for _ in 0..180 {
            pool.step(20, 8, &solid);
            assert!((pool.depth.iter().sum::<f32>() - 40.).abs() < 0.01);
            assert!(pool.depth[80..100]
                .iter()
                .enumerate()
                .all(|(x, &depth)| depth == 0. || x == 10 || x == 11));
        }
        assert!(pool.depth[140..].iter().sum::<f32>() > 39.);
    }

    #[test]
    fn a_moving_wall_launches_a_wave_across_still_water() {
        let mut pool = Pool::default();
        let solid = [0; 60];
        pool.step(40, 3, &solid);
        pool.depth[80..].fill(1.);
        pool.first = 2;
        pool.step(32, 3, &solid);
        assert_eq!(pool.depth[64], 1.);
        assert!(pool.depth[93..].iter().any(|&d| d > 1.));
        let mut wave = false;
        for _ in 0..100 {
            pool.step(32, 3, &solid);
            wave |= pool.depth[64] > 1.3;
            assert!((pool.depth.iter().sum::<f32>() - 40.).abs() < 0.01);
        }
        assert!(wave);
    }

    #[test]
    fn text_stays_watertight_when_closed_and_seeps_gently_while_draining() {
        let mut pool = Pool::default();
        let mut solid = [0; 40];
        solid[10..20].fill(1);
        pool.step(20, 4, &solid);
        for x in 0..20 {
            pool.add(0, x, 2.);
        }
        for _ in 0..20 {
            pool.step(20, 4, &solid);
        }
        assert_eq!(pool.depth[40..].iter().sum::<f32>(), 0.);
        pool.draining = true;
        pool.step(20, 4, &solid);
        let first_step = pool.depth[40..].iter().sum::<f32>();
        assert!(first_step > 2. && first_step < 6., "drain-only seep: {first_step}");
        // Next step with drain closed stops seeping again.
        pool.step(20, 4, &solid);
        assert!((pool.depth[40..].iter().sum::<f32>() - first_step).abs() < 0.01);
    }

    #[test]
    fn ledge_drain_displacement_and_resize() {
        let mut p = Pool::default();
        let mut solid = [0; 80];
        solid[40..50].fill(1);
        p.step(20, 8, &solid);
        for x in 0..20 {
            p.add(3, x, 2.);
        }
        for _ in 0..40 {
            p.step(20, 8, &solid);
        }
        assert_eq!(p.depth[60..80].iter().sum::<f32>(), 40.);
        solid[35] = 1;
        p.step(20, 8, &solid);
        assert_eq!(p.depth[70], 0.);
        solid.fill(0);
        for _ in 0..20 {
            p.step(20, 8, &solid);
        }
        assert!(p.depth[140..].iter().sum::<f32>() > 39.);
        for w in [12, 32, 14, 20] {
            p.step(w, 8, &vec![0; w * 4]);
            assert!((p.depth.iter().sum::<f32>() - 40.).abs() < 0.01);
            assert!(p.depth.iter().all(|v| (0.0..=FULL).contains(v)));
        }
    }
}
