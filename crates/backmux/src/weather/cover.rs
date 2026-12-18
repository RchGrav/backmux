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

        if self.first >= self.h && self.parcels.is_empty() {
            self.cover.fill(0);
            self.foam.fill(0);
            self.sub_depth.fill(0);
            return self.view();
        }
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
                        if self.cover[i] == 255 {
                            continue;
                        }
                        if between {
                            self.cover[i] = 255;
                        } else if y > 0 && self.cover[i - cols] > 36 {
                            // A prompt can occupy several consecutive rows
                            // of solid glyphs. Trace light through the entire
                            // stack only when the far side is wet.
                            let mut end = i + cols;
                            while end < n && solid[end] != 0 {
                                end += cols;
                            }
                            if end >= n || self.cover[end] > 196 {
                                for j in (i..end).step_by(cols) {
                                    self.cover[j] = 255;
                                }
                            }
                        }
                    }
                }
            }
        }

        // Diffuse light down through connected water. An air gap resets
        // depth locally, without casting a hard stripe all the way down.
        for i in 0..n {
            self.sub_depth[i] = 0;
            if i < cols || self.cover[i] == 0 || self.cover[i - cols] < 16 {
                continue;
            }
            let above = i - cols;
            let optical = |j: usize| u16::from(self.sub_depth[j])
                + (u16::from(self.cover[j]) * 4 + 127) / 255;
            let center = optical(above);
            let mut sum = 2 * center;
            let mut weight = 2;
            if i % cols != 0 && self.cover[above - 1] > 0 && self.cover[i - 1] > 0 {
                sum += optical(above - 1);
                weight += 1;
            }
            if (i + 1) % cols != 0 && self.cover[above + 1] > 0 && self.cover[i + 1] > 0 {
                sum += optical(above + 1);
                weight += 1;
            }
            self.sub_depth[i] = ((sum + weight / 2) / weight).min(255) as u8;
        }

        self.view()
    }

    fn view(&self) -> Water {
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

#[test]
fn a_small_surface_gap_does_not_project_a_stripe_to_the_floor() {
    let mut p = Pool::default();
    let mask = [0; 32 * 20];
    p.step(64, 20, &mask);
    p.depth.fill(FULL);
    p.first = 0;
    p.depth[8 * 64 + 30..8 * 64 + 32].fill(0.);
    p.frame(&mask);
    assert_eq!(p.sub_depth[9 * 32 + 15], 0);
    let bottom = &p.sub_depth[19 * 32..];
    assert!(bottom[15].abs_diff(bottom[14]) <= 2);
}

#[test]
fn submerged_prompt_transmits_light_without_filling_air() {
    let mut p = Pool::default();
    let mut mask = [0; 20 * 20];
    p.step(40, 20, &mask);
    p.first = 2;
    p.depth[80..].fill(FULL);
    for y in [11, 12, 13] {
        for x in 0..20 {
            if y != 12 || (6..14).contains(&x) {
                mask[y * 20 + x] = 1;
                p.depth[y * 40 + 2 * x..y * 40 + 2 * x + 2].fill(0.);
            }
        }
    }
    p.frame(&mask);
    for row in p.sub_depth[11 * 20..].chunks(20) {
        assert!(row.iter().all(|d| *d == row[0] && *d > 0));
    }
    p.depth[14 * 40..15 * 40].fill(0.);
    p.frame(&mask);
    assert_eq!(p.cover[14 * 20 + 9], 0);
}
