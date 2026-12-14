//! Project liquid and submerged obstacles separately. A glyph displaces
//! real water. Coloring its background must never fill the wake it leaves.
use super::{Pool, FULL};

#[repr(C)]
pub(super) struct Water {
    depth: *const f32,
    cover: *const u8,
    full: u8,
}

impl Pool {
    pub(super) fn frame(&mut self, solid: &[u8]) -> Water {
        let cols = self.w / 2;
        self.cover.resize(cols * self.h, 0);
        let mut space = 0.;
        let mut water = false;
        for (i, cell) in self.cover.iter_mut().enumerate() {
            let amount = self.depth[2 * i] + self.depth[2 * i + 1];
            *cell = (amount * (255. / (FULL * 2.)) + 0.5) as u8;
            if solid[i] == 0 {
                space += FULL * 2. - amount;
                water |= amount > 0.;
            }
        }
        // Round away sub-dot gaps at the top. An all-text pane has no pool.
        let full = water && space < 0.04 * self.w as f32;
        if full {
            self.cover.fill(255);
        } else {
            for y in self.first..self.h {
                let base = y * cols;
                let mut x = 0;
                while x < cols {
                    if solid[base + x] == 0 {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    while x < cols && solid[base + x] != 0 {
                        x += 1;
                    }
                    let left = start == 0 || self.cover[base + start - 1] > 246;
                    let right = x == cols || self.cover[base + x] > 246;
                    let between = left && right && (start > 0 || x < cols);
                    for i in base + start..base + x {
                        let above = y > 0 && self.cover[i - cols] > 36;
                        let below = y + 1 == self.h || self.cover[i + cols] > 196;
                        if between || (above && below) {
                            self.cover[i] = 255;
                        }
                    }
                }
            }
        }
        Water {
            depth: self.depth.as_ptr(),
            cover: self.cover.as_ptr(),
            full: full as u8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_text_leaves_an_air_gap_under_the_new_line() {
        let mut p = Pool::default();
        let mut mask = [0; 12 * 8];
        mask[6 * 12 + 2..6 * 12 + 10].fill(1);
        p.step(24, 8, &mask);
        for x in 0..24 {
            p.add(7, x, if (4..20).contains(&x) { 12. } else { 16. });
        }
        p.step(24, 8, &mask);
        assert_eq!(p.frame(&mask).full, 0);
        assert_eq!(p.cover[6 * 12 + 6], 255);
        assert_eq!(p.depth[6 * 24 + 12], 0.);
        mask.rotate_left(12);
        p.step(24, 8, &mask);
        p.frame(&mask);
        assert_eq!(p.cover[6 * 12 + 6], 0);
        assert_eq!(p.cover[5 * 12 + 6], 255);
        for _ in 0..30 {
            p.step(24, 8, &mask);
        }
        p.frame(&mask);
        assert!(p.cover[6 * 12 + 6] > 200);
    }
}
