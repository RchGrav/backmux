//! Water retained against a glyph's lower edge. Each occupied dot of
//! depth has its own clock. Drying or replacing the support resets it.
use super::{DrainMode, FlowMode, Pool, FULL};

const STEP_MS: u16 = 16;
const HOLD_MS: u16 = 60_000;

#[derive(Default, Clone, Copy)]
pub(super) struct Beads {
    age: [u16; 4],
    material: u8,
}

impl Pool {
    fn retained_drip(&mut self, slot: usize, material: u8, depth: f32, room: f32) -> f32 {
        let percent = match material {
            3 => 30,
            4 => 5,
            _ => 10,
        };
        let old = self.wet_steps[slot];
        let mut kept = Beads {
            material,
            ..Beads::default()
        };
        let mut released = 0.;
        let mut n = 0;
        for k in 0..4 {
            let amount = (depth - k as f32).min(1.);
            if amount <= 0. {
                break;
            }
            let mut age = STEP_MS;
            if old.material == material {
                age += old.age[k];
            }
            if age >= HOLD_MS {
                age -= 1000;
                if released + amount <= room && self.next_rand() % 100 < percent {
                    released += amount;
                    continue;
                }
            }
            kept.age[n] = age;
            n += 1;
        }
        self.wet_steps[slot] = kept;
        released
    }

    pub(super) fn seep_porous(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        let drain = self.draining || self.drain_mode == DrainMode::Open;
        let porous = self.flow_mode == FlowMode::Porous;
        // Index from the floor so receding water drops the dry rows' clocks.
        self.wet_steps
            .resize(h.saturating_sub(self.first + 1) * w, Beads::default());
        if self.first + 1 >= h {
            return;
        }
        for x in 0..w {
            let mut head = 0.;
            for y in self.first..h - 1 {
                let src = y * w + x;
                let slot = (h - 2 - y) * w + x;
                let d = self.depth[src];
                let s = solid[(src + w) / 2];
                if solid[src / 2] != 0 || d <= 0. {
                    self.wet_steps[slot] = Beads::default();
                    head = 0.;
                    continue;
                }
                head += d;
                if !matches!(s, 1 | 3 | 4) {
                    self.wet_steps[slot] = Beads::default();
                    continue;
                }
                let pressure = head;
                head = 0.;
                let mut row = y + 2;
                while row < h && matches!(solid[(row * w + x) / 2], 1 | 3 | 4) {
                    row += 1;
                }
                let dst = row * w + x;
                let room = if row < h && solid[dst / 2] == 0 {
                    (FULL - self.depth[dst]).max(0.)
                } else {
                    0.
                };
                let seep = if drain || porous {
                    self.wet_steps[slot] = Beads::default();
                    let rate = match (drain, s) {
                        (true, 3) => 0.34,
                        (true, _) => 0.24,
                        (_, 3) => 0.22 + 0.015 * pressure,
                        _ => 0.08 + 0.012 * pressure,
                    };
                    d.min(rate).min(room)
                } else {
                    self.retained_drip(slot, s, d, room)
                };
                if seep <= 0. {
                    continue;
                }
                self.depth[src] -= seep;
                if !drain
                    && row + 1 < h
                    && solid[(dst + w) / 2] == 0
                    && self.depth[dst] < 0.15
                    && self.depth[dst + w] < 0.25
                {
                    self.spawn_drip(x, row, seep);
                } else {
                    self.depth[dst] += seep;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_layer_waits_a_minute_and_retries_once_a_second() {
        const N: usize = 4096;
        for (material, percent) in [(1, 10), (3, 30), (4, 5)] {
            let mut pool = Pool::default();
            pool.wet_steps.resize(
                N,
                Beads {
                    age: [HOLD_MS - STEP_MS, 0, 0, 0],
                    material,
                },
            );
            let mut drops = 0;
            for slot in 0..N {
                let release = pool.retained_drip(slot, material, 2., FULL);
                assert!(release == 0. || release == 1.);
                drops += release as usize;
                let remaining = 2. - release;
                for _ in 0..62 {
                    assert_eq!(pool.retained_drip(slot, material, remaining, FULL), 0.);
                }
            }
            assert!((drops * 100).abs_diff(N * percent) < 2 * N);
            assert!((0..N).any(|slot| pool.retained_drip(slot, material, 1., FULL) > 0.));
        }
    }
}
