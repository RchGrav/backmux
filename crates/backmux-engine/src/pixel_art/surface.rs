//! Retained pixel surface with `8×8` dirty-tile damage tracking.
use crate::vt::Rgb;

pub const TILE_SIZE: usize = 8;

/// Dirty-tile bitmap tracking changed `8×8` pixel tiles in O(1) bit operations.
#[derive(Clone, Debug)]
pub struct TileDamage {
    tiles_x: usize,
    tiles_y: usize,
    words: Vec<u64>,
    pub pixels_changed: usize,
}

impl TileDamage {
    pub fn new(width: usize, height: usize) -> Self {
        let tiles_x = width.div_ceil(TILE_SIZE).max(1);
        let tiles_y = height.div_ceil(TILE_SIZE).max(1);
        let n_tiles = tiles_x * tiles_y;
        Self {
            tiles_x,
            tiles_y,
            words: vec![0u64; n_tiles.div_ceil(64)],
            pixels_changed: 0,
        }
    }

    pub fn tiles_x(&self) -> usize { self.tiles_x }
    pub fn tiles_y(&self) -> usize { self.tiles_y }

    #[inline]
    pub fn mark_pixel(&mut self, x: usize, y: usize) {
        let tx = (x / TILE_SIZE).min(self.tiles_x - 1);
        let ty = (y / TILE_SIZE).min(self.tiles_y - 1);
        let idx = ty * self.tiles_x + tx;
        self.words[idx / 64] |= 1u64 << (idx % 64);
        self.pixels_changed += 1;
    }

    pub fn mark_rect(&mut self, x: usize, y: usize, w: usize, h: usize) {
        if w == 0 || h == 0 {
            return;
        }
        let tx0 = (x / TILE_SIZE).min(self.tiles_x - 1);
        let ty0 = (y / TILE_SIZE).min(self.tiles_y - 1);
        let tx1 = (x.saturating_add(w - 1) / TILE_SIZE).min(self.tiles_x - 1);
        let ty1 = (y.saturating_add(h - 1) / TILE_SIZE).min(self.tiles_y - 1);
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let idx = ty * self.tiles_x + tx;
                self.words[idx / 64] |= 1u64 << (idx % 64);
            }
        }
    }

    pub fn is_tile_dirty(&self, tx: usize, ty: usize) -> bool {
        if tx >= self.tiles_x || ty >= self.tiles_y {
            return false;
        }
        let idx = ty * self.tiles_x + tx;
        (self.words[idx / 64] & (1u64 << (idx % 64))) != 0
    }

    pub fn is_empty(&self) -> bool {
        self.words.iter().all(|&w| w == 0)
    }

    pub fn clear(&mut self) {
        self.words.fill(0);
        self.pixels_changed = 0;
    }

    pub fn dirty_tile_count(&self) -> usize {
        self.words.iter().map(|w| w.count_ones() as usize).sum()
    }
}

/// Dual-plane retained pixel buffer (alpha = 0 means transparent):
/// - `pixels`: sub-pixel foreground art (Braille dots, particles, sprites).
/// - `bg_pixels`: explicit continuous background color plane (washes, waves).
#[derive(Clone, Debug)]
pub struct PixelSurface {
    width: usize,
    height: usize,
    pixels: Vec<(Rgb, u8)>,
    bg_pixels: Vec<(Rgb, u8)>,
    pub damage: TileDamage,
}

impl PixelSurface {
    pub fn new(width: usize, height: usize) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        Self {
            width,
            height,
            pixels: vec![(Rgb::BLACK, 0); width * height],
            bg_pixels: vec![(Rgb::BLACK, 0); width * height],
            damage: TileDamage::new(width, height),
        }
    }

    pub fn width(&self) -> usize { self.width }
    pub fn height(&self) -> usize { self.height }

    pub fn memory_bytes(&self) -> usize {
        (self.pixels.len() + self.bg_pixels.len()) * std::mem::size_of::<(Rgb, u8)>()
            + self.damage.words.len() * std::mem::size_of::<u64>()
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> (Rgb, u8) {
        if x < self.width && y < self.height {
            self.pixels[y * self.width + x]
        } else {
            (Rgb::BLACK, 0)
        }
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, color: Rgb, alpha: u8) {
        if x >= self.width || y >= self.height {
            return;
        }
        let idx = y * self.width + x;
        let next = (color, alpha);
        if self.pixels[idx] != next {
            self.pixels[idx] = next;
            self.damage.mark_pixel(x, y);
        }
    }

    #[inline]
    pub fn get_bg(&self, x: usize, y: usize) -> (Rgb, u8) {
        if x < self.width && y < self.height {
            self.bg_pixels[y * self.width + x]
        } else {
            (Rgb::BLACK, 0)
        }
    }

    #[inline]
    pub fn set_bg(&mut self, x: usize, y: usize, color: Rgb, alpha: u8) {
        if x >= self.width || y >= self.height {
            return;
        }
        let idx = y * self.width + x;
        let next = (color, alpha);
        if self.bg_pixels[idx] != next {
            self.bg_pixels[idx] = next;
            self.damage.mark_pixel(x, y);
        }
    }

    pub fn fill_bg_rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: Rgb, alpha: u8) {
        let x1 = x.saturating_add(w).min(self.width);
        let y1 = y.saturating_add(h).min(self.height);
        for py in y..y1 {
            for px in x..x1 {
                self.set_bg(px, py, color, alpha);
            }
        }
    }

    pub fn clear_bg(&mut self) {
        for (i, px) in self.bg_pixels.iter_mut().enumerate() {
            if px.1 != 0 {
                *px = (Rgb::BLACK, 0);
                self.damage.mark_pixel(i % self.width, i / self.width);
            }
        }
    }

    pub fn clear_all(&mut self) {
        let mut any = false;
        for (i, px) in self.pixels.iter_mut().enumerate() {
            if px.1 != 0 {
                *px = (Rgb::BLACK, 0);
                self.damage.mark_pixel(i % self.width, i / self.width);
                any = true;
            }
        }
        for (i, px) in self.bg_pixels.iter_mut().enumerate() {
            if px.1 != 0 {
                *px = (Rgb::BLACK, 0);
                self.damage.mark_pixel(i % self.width, i / self.width);
                any = true;
            }
        }
        if !any {
            self.damage.clear();
        }
    }

    pub fn clear_dirty_tiles(&mut self) {
        let w = self.width;
        let h = self.height;
        for ty in 0..self.damage.tiles_y() {
            for tx in 0..self.damage.tiles_x() {
                if !self.damage.is_tile_dirty(tx, ty) {
                    continue;
                }
                let x0 = tx * TILE_SIZE;
                let y0 = ty * TILE_SIZE;
                let x1 = (x0 + TILE_SIZE).min(w);
                let y1 = (y0 + TILE_SIZE).min(h);
                for y in y0..y1 {
                    for x in x0..x1 {
                        self.pixels[y * w + x] = (Rgb::BLACK, 0);
                        self.bg_pixels[y * w + x] = (Rgb::BLACK, 0);
                    }
                }
            }
        }
    }
}
