//! Project liquid, submerged obstacles, depth below the waterline, plunge
//! foam, and Braille overlays (waterfalls, bubbles, aquatic life, surface ice)
//! for the C renderer.
use super::{Pool, FULL};

#[repr(C)]
pub(super) struct Water {
    depth: *const f32,
    cover: *const u8,
    foam: *const u8,
    sub_depth: *const u8,
    fx_dots: *const u8,
    fx_kind: *const u8,
    fx_tone: *const u8,
}

impl Pool {
    pub(super) fn frame(&mut self, solid: &[u8]) -> Water {
        let cols = self.w / 2;
        let n = cols * self.h;
        self.cover.resize(n, 0);
        self.foam.resize(n, 0);
        self.sub_depth.resize(n, 0);
        self.fx_dots.resize(n, 0);
        self.fx_kind.resize(n, 0);
        self.fx_tone.resize(n, 0);
        self.foam_energy.resize(n, 0.);

        let mut space = 0.;
        let mut water = false;
        for (i, cell) in self.cover.iter_mut().enumerate() {
            let amount = self.depth[2 * i] + self.depth[2 * i + 1];
            *cell = (amount * (255. / (FULL * 2.)) + 0.5).clamp(0., 255.) as u8;
            // Unsupported falling samples carry volume, but only the
            // current position of each bead contributes ink.
            if amount > 0. && i + cols < n && solid[i + cols] == 0
                && self.depth[2 * (i + cols)] + self.depth[2 * (i + cols) + 1] < 0.2
                && (i < cols || self.depth[2 * (i - cols)] + self.depth[2 * (i - cols) + 1] < 1.)
            {
                *cell = 0;
                if amount >= 0.07 {
                    let half = usize::from(self.depth[2 * i + 1] > self.depth[2 * i]);
                    self.fx_dots[i] |= super::scene::DOT[4 + half];
                    self.fx_kind[i] = super::waterfall::WFX_STREAM;
                    self.fx_tone[i] = (85. + amount * 37.).min(215.) as u8;
                }
            }
            self.foam[i] = (self.foam_energy[i] * 255.).round().clamp(0., 255.) as u8;
            if solid[i] == 0 {
                space += (FULL * 2. - amount).max(0.);
                water |= amount > 0.;
            }
        }

        let full = water && space < 0.04 * self.w as f32;
        if full {
            self.cover.fill(255);
        } else {
            for y in self.first.min(self.h)..self.h {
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

        // Compute distance below local waterline (`sub_depth` in dots, 0..=255)
        // for optical Beer-Lambert underwater depth attenuation.
        for c in 0..cols {
            let mut acc = 0_u16;
            for y in 0..self.h {
                let i = y * cols + c;
                let cov = self.cover[i];
                if cov == 0 {
                    acc = 0;
                    self.sub_depth[i] = 0;
                } else {
                    self.sub_depth[i] = acc.min(255) as u8;
                    let add = ((cov as u16 * 4 + 127) / 255).max(1);
                    acc = acc.saturating_add(add);
                }
            }
        }

        Water {
            depth: self.depth.as_ptr(),
            cover: self.cover.as_ptr(),
            foam: self.foam.as_ptr(),
            sub_depth: self.sub_depth.as_ptr(),
            fx_dots: self.fx_dots.as_ptr(),
            fx_kind: self.fx_kind.as_ptr(),
            fx_tone: self.fx_tone.as_ptr(),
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
        p.frame(&mask);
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
