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

pub(super) fn glyph(material: u8) -> bool {
    matches!(material, 1 | 3..=5)
}

impl Pool {
    // Let a bead grow before it detaches. A continuous leak of tiny
    // fractions would draw a full column of dots below the same edge.
    pub(super) fn ledge_flux(&self, i: usize, solid: &[u8], flow: f32, pressure: f32) -> f32 {
        let from = i + usize::from(flow < 0.);
        let to = i + usize::from(flow > 0.);
        if !glyph(solid[(from + self.w) / 2]) || self.flow_mode == FlowMode::Porous {
            return flow;
        }
        if solid[(to + self.w) / 2] == 0 {
            let excess = self.depth[from] - 2.3;
            return if excess < 0.30 {
                0.
            } else {
                flow.clamp(-excess, excess)
            };
        }
        let (a, b) = (self.depth[i], self.depth[i + 1]);
        let inertia = 1. + 0.35 * (a.max(b) - 2.).max(0.);
        ((0.68 * self.flux[i] + 0.18 * pressure) / inertia).clamp(-b.min(FULL - a), a.min(FULL - b))
    }

    fn drain_drip(&mut self, material: u8) -> f32 {
        // One opening per successful trial. Adjacent water runs
        // toward the emptied space, preferentially feeding vowels
        // and punctuation. Even uninterrupted rules eventually dry.
        let chance = match material {
            3 => 100,
            5 => 75,
            4 => 14,
            _ => 30,
        };
        if self.next_rand() % 1000 < chance {
            1.
        } else {
            0.
        }
    }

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
                if !glyph(s) {
                    self.wet_steps[slot] = Beads::default();
                    continue;
                }
                let pressure = head;
                head = 0.;
                let mut row = y + 2;
                while row < h && glyph(solid[(row * w + x) / 2]) {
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
                        (true, _) => self.drain_drip(s),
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
                if row + 1 < h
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

    #[test]
    fn slow_overflow_releases_separated_drops_from_the_lip() {
        let mut p = Pool::default();
        let mut mask = [0; 16 * 20];
        mask[2 * 16..2 * 16 + 6].fill(1);
        p.step(32, 20, &mask);
        p.first = 1;
        p.depth[32..44].fill(2.5);
        let mut releases = 0;
        for _ in 0..480 {
            p.depth[32] += 0.02;
            p.step(32, 20, &mask);
            releases += p.parcels.iter().filter(|drop| drop.age == 1).count();
        }
        assert!(
            (6..=24).contains(&releases),
            "{releases} releases for 9.6 dots"
        );
        assert!((p.volume() - 39.6).abs() < 0.001);
    }
}
