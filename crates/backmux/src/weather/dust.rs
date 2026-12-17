//! Glyph disintegration. Keep the original pixel coordinates until projection
//! onto the terminal's Braille grid. Evaluate trajectories once per draw.
use super::scene::{hash, DOT};
use std::slice;

#[derive(Default, Clone, Copy)]
#[repr(C)]
struct Ink {
    bits: [u8; 16],
    rgb: [u8; 3],
    span: u8,
}

#[derive(Default, Clone, Copy)]
#[repr(C)]
struct Fragment {
    dots: u8,
    rgb: [u8; 3],
    tone: u8,
    erase: u8,
}

struct Pixel {
    x: f32,
    y: f32,
    start: f32,
    delay: f32,
    vx: f32,
    vy: f32,
    life: f32,
    rgb: [u8; 3],
}

struct Dust {
    cols: usize,
    frame: Vec<Fragment>,
    release: Vec<(usize, f32)>,
    pixels: Vec<Pixel>,
}

const LIMIT: usize = 48_000;

fn settled(start: f32) -> f32 {
    3.11 + start * 0.65
}

impl Dust {
    fn new(cols: usize, ink: &[Ink], seed: u32) -> Self {
        let mut release = Vec::new();
        let count: usize = ink
            .iter()
            .flat_map(|g| g.bits)
            .map(|b| b.count_ones() as usize)
            .sum();
        // Sample the ink uniformly on dense screens. Large inverted regions
        // can otherwise emit millions of overlapping particles.
        let budget = count.min(LIMIT);
        let mut pixels = Vec::with_capacity(budget);
        let mut accumulator = 0;
        let mut start = 0.;
        for (i, g) in ink.iter().enumerate() {
            let x = (i % cols) as f32 * 2.;
            let y = (i / cols) as f32 * 4.;
            if g.span > 0 {
                start = x / (cols as f32 * 2.) * 1.58 + 0.16 * (y * 0.11).sin() + 0.18;
                release.push((i, start));
                if g.span == 2 && i % cols + 1 < cols {
                    release.push((i + 1, start));
                }
            }
            for (row, &line) in g.bits.iter().enumerate() {
                let mut bits = line;
                while bits != 0 {
                    let col = bits.trailing_zeros();
                    bits &= bits - 1;
                    accumulator += budget;
                    if accumulator < count {
                        continue;
                    }
                    accumulator -= count;
                    let r = hash(seed ^ (i as u32).wrapping_mul(128) ^ (row as u32 * 8 + col));
                    let jitter = |shift: u32| ((r >> shift) & 255) as f32 / 255.;
                    pixels.push(Pixel {
                        x: x + (col as f32 + 0.5) * 0.25,
                        y: y + (row as f32 + 0.5) * 0.25,
                        start,
                        delay: jitter(0) * 0.33,
                        vx: jitter(8) * 19. - 12.,
                        vy: jitter(16) * 28. - 19.,
                        life: 0.45 + jitter(24) * 1.05,
                        rgb: g.rgb,
                    });
                }
            }
        }
        Self {
            cols,
            frame: vec![Fragment::default(); ink.len()],
            release,
            pixels,
        }
    }

    fn draw(&mut self, t: f32) {
        self.frame.fill(Fragment::default());
        for &(i, start) in &self.release {
            self.frame[i].erase = u8::from(t >= start && t < settled(start));
        }
        let width = (self.cols * 2) as f32;
        let height = (self.frame.len() / self.cols * 4) as f32;
        for p in &self.pixels {
            let remaining = settled(p.start) - t;
            if t < p.start || remaining <= 0. {
                continue;
            }
            let age = (t - p.start - p.delay).max(0.);
            let (x, y, brightness) = if age < p.life {
                (
                    p.x + age * (p.vx - age * 16.),
                    p.y + age * (p.vy + age * 31.),
                    1. - age / p.life,
                )
            } else {
                // Fragments drift back from above and slow down at the glyph.
                let u = (remaining - p.delay * 0.45).max(0.);
                if u >= 1. {
                    continue;
                }
                (
                    p.x + u * u * (p.vx + 11.),
                    p.y - u * u * (36. + p.vy),
                    1. - u,
                )
            };
            if x < 0. || y < 0. || x >= width || y >= height {
                continue;
            }
            let (x, y) = (x as usize, y as usize);
            let c = &mut self.frame[y / 4 * self.cols + x / 2];
            c.dots |= DOT[y % 4 * 2 + x % 2];
            let tone = (255. * brightness) as u8;
            if tone > c.tone {
                c.tone = tone;
                c.rgb = p.rgb;
            }
        }
    }
}

#[no_mangle]
unsafe extern "C" fn bm_dust_create(rows: i32, cols: i32, ink: *const Ink, seed: u32) -> *mut Dust {
    let ink = slice::from_raw_parts(ink, rows as usize * cols as usize);
    Box::into_raw(Box::new(Dust::new(cols as usize, ink, seed)))
}

#[no_mangle]
unsafe extern "C" fn bm_dust_draw(dust: &mut Dust, seconds: f32) -> *const Fragment {
    dust.draw(seconds);
    dust.frame.as_ptr()
}

#[no_mangle]
unsafe extern "C" fn bm_dust_free(dust: *mut Dust) {
    drop(Box::from_raw(dust));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_pixels_in_one_dot_have_independent_paths() {
        let mut ink = [Ink::default(); 64];
        ink[26].span = 2;
        ink[26].bits[1] = 3;
        ink[27].bits[4] = 8;
        let mut s = Dust::new(8, &ink, 42);
        assert_eq!(s.pixels.len(), 3);
        assert_ne!(s.pixels[0].vx, s.pixels[1].vx);
        assert_ne!(s.pixels[0].delay, s.pixels[1].delay);
        s.draw(0.);
        assert!(s.frame.iter().all(|c| c.erase == 0 && c.dots == 0));
        s.draw(1.1);
        assert_eq!(s.frame[26].erase + s.frame[27].erase, 2);
        assert!(s.frame.iter().any(|c| c.dots != 0));
        s.draw(3.3);
        assert!(s.frame.iter().any(|c| c.dots != 0));
        s.draw(4.4);
        assert!(s.frame.iter().all(|c| c.erase == 0 && c.dots == 0));
    }

    #[test]
    fn dense_screens_bound_the_number_of_fragments() {
        let ink = [Ink {
            bits: [255; 16],
            span: 1,
            ..Ink::default()
        }; 800];
        let s = Dust::new(40, &ink, 42);
        assert_eq!(s.pixels.len(), LIMIT);
        assert_eq!(s.release.len(), ink.len());
    }
}
