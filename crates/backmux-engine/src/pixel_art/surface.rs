//! Retained dual-plane pixel surface with `8×8` dirty-tile damage tracking,
//! `2×4` cell-aligned sub-tile bitmasks (`fg_sub`/`bg_sub`), and separate
//! foreground (`fg_words`) and explicit background (`bg_words`) damage bitmaps.
use crate::vt::Rgb;
use crate::AtomicU64;
use std::sync::atomic::Ordering;

pub const TILE_SIZE: usize = 8;

static NEXT_SURFACE_ID: AtomicU64 = AtomicU64::new(1);

#[inline]
fn subblock_bit(x: usize, y: usize) -> u8 {
    1u8 << ((((y >> 2) & 1) << 2) | ((x >> 1) & 3))
}

/// Dirty-tile bitmap tracking changed `8×8` pixel tiles and `2×4` sub-blocks
/// in O(1) bit operations. `words` is the union of `fg_words` and `bg_words`.
/// Sub-masks are lazily initialized on the first touch of a clean tile bit, so
/// `clear()` never scans `fg_sub` or `bg_sub`.
#[derive(Clone, Debug)]
pub struct TileDamage {
    tiles_x: usize,
    tiles_y: usize,
    words: Vec<u64>,
    fg_words: Vec<u64>,
    bg_words: Vec<u64>,
    fg_sub: Vec<u8>,
    bg_sub: Vec<u8>,
    any_fg: bool,
    any_bg: bool,
    pub pixels_changed: usize,
}

impl TileDamage {
    pub fn new(width: usize, height: usize) -> Self {
        let tiles_x = width.div_ceil(TILE_SIZE).max(1);
        let tiles_y = height.div_ceil(TILE_SIZE).max(1);
        let n_tiles = tiles_x * tiles_y;
        let nw = n_tiles.div_ceil(64);
        Self {
            tiles_x,
            tiles_y,
            words: vec![0u64; nw],
            fg_words: vec![0u64; nw],
            bg_words: vec![0u64; nw],
            fg_sub: vec![0u8; n_tiles],
            bg_sub: vec![0u8; n_tiles],
            any_fg: false,
            any_bg: false,
            pixels_changed: 0,
        }
    }

    pub fn tiles_x(&self) -> usize { self.tiles_x }
    pub fn tiles_y(&self) -> usize { self.tiles_y }
    pub fn words(&self) -> &[u64] { &self.words }
    pub fn fg_words(&self) -> &[u64] { &self.fg_words }
    pub fn bg_words(&self) -> &[u64] { &self.bg_words }
    pub fn fg_sub_masks(&self) -> &[u8] { &self.fg_sub }
    pub fn bg_sub_masks(&self) -> &[u8] { &self.bg_sub }
    pub fn has_fg_damage(&self) -> bool { self.any_fg }
    pub fn has_bg_damage(&self) -> bool { self.any_bg }

    #[inline]
    pub fn fg_sub_mask(&self, tile_idx: usize) -> u8 {
        if tile_idx >= self.fg_sub.len() {
            return 0;
        }
        if (self.fg_words[tile_idx / 64] & (1u64 << (tile_idx % 64))) == 0 {
            0
        } else {
            self.fg_sub[tile_idx]
        }
    }

    #[inline]
    pub fn bg_sub_mask(&self, tile_idx: usize) -> u8 {
        if tile_idx >= self.bg_sub.len() {
            return 0;
        }
        if (self.bg_words[tile_idx / 64] & (1u64 << (tile_idx % 64))) == 0 {
            0
        } else {
            self.bg_sub[tile_idx]
        }
    }

    #[inline]
    pub fn mark_pixel(&mut self, x: usize, y: usize) {
        self.mark_fg_pixel(x, y);
    }

    #[inline]
    pub fn mark_fg_pixel(&mut self, x: usize, y: usize) {
        let raw_tx = x / TILE_SIZE;
        let raw_ty = y / TILE_SIZE;
        let oob = raw_tx >= self.tiles_x || raw_ty >= self.tiles_y;
        let tx = raw_tx.min(self.tiles_x - 1);
        let ty = raw_ty.min(self.tiles_y - 1);
        let idx = ty * self.tiles_x + tx;
        let wi = idx / 64;
        let bit = 1u64 << (idx % 64);
        let sbit = if oob { 0xFF } else { subblock_bit(x, y) };
        if (self.fg_words[wi] & bit) == 0 {
            self.fg_sub[idx] = sbit;
        } else {
            self.fg_sub[idx] |= sbit;
        }
        self.words[wi] |= bit;
        self.fg_words[wi] |= bit;
        self.any_fg = true;
        self.pixels_changed += 1;
    }

    #[inline]
    pub fn mark_bg_pixel(&mut self, x: usize, y: usize) {
        let raw_tx = x / TILE_SIZE;
        let raw_ty = y / TILE_SIZE;
        let oob = raw_tx >= self.tiles_x || raw_ty >= self.tiles_y;
        let tx = raw_tx.min(self.tiles_x - 1);
        let ty = raw_ty.min(self.tiles_y - 1);
        let idx = ty * self.tiles_x + tx;
        let wi = idx / 64;
        let bit = 1u64 << (idx % 64);
        let sbit = if oob { 0xFF } else { subblock_bit(x, y) };
        if (self.bg_words[wi] & bit) == 0 {
            self.bg_sub[idx] = sbit;
        } else {
            self.bg_sub[idx] |= sbit;
        }
        self.words[wi] |= bit;
        self.bg_words[wi] |= bit;
        self.any_bg = true;
        self.pixels_changed += 1;
    }

    #[inline]
    pub fn mark_tile_fg(&mut self, tx: usize, ty: usize) {
        if tx < self.tiles_x && ty < self.tiles_y {
            let idx = ty * self.tiles_x + tx;
            let bit = 1u64 << (idx % 64);
            self.words[idx / 64] |= bit;
            self.fg_words[idx / 64] |= bit;
            self.fg_sub[idx] = 0xFF;
            self.any_fg = true;
        }
    }

    #[inline]
    pub fn mark_tile_bg(&mut self, tx: usize, ty: usize) {
        if tx < self.tiles_x && ty < self.tiles_y {
            let idx = ty * self.tiles_x + tx;
            let bit = 1u64 << (idx % 64);
            self.words[idx / 64] |= bit;
            self.bg_words[idx / 64] |= bit;
            self.bg_sub[idx] = 0xFF;
            self.any_bg = true;
        }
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
                self.mark_tile_fg(tx, ty);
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

    #[inline]
    pub fn is_empty(&self) -> bool {
        !self.any_fg && !self.any_bg
    }

    pub fn clear(&mut self) {
        if self.any_fg || self.any_bg {
            self.words.fill(0);
            self.fg_words.fill(0);
            self.bg_words.fill(0);
            self.any_fg = false;
            self.any_bg = false;
        }
        self.pixels_changed = 0;
    }

    pub fn dirty_tile_count(&self) -> usize {
        if self.is_empty() {
            return 0;
        }
        self.words.iter().map(|w| w.count_ones() as usize).sum()
    }
}

/// Dual-plane retained pixel buffer (alpha = 0 means transparent):
/// - `pixels`: sub-pixel foreground art (Braille dots, particles, sprites).
/// - `bg_pixels`: explicit continuous background color plane (washes, waves).
#[derive(Debug)]
pub struct PixelSurface {
    id: u64,
    generation: u64,
    width: usize,
    height: usize,
    pixels: Vec<(Rgb, u8)>,
    bg_pixels: Vec<(Rgb, u8)>,
    non_zero_fg: usize,
    non_zero_bg: usize,
    pub damage: TileDamage,
}

impl Clone for PixelSurface {
    fn clone(&self) -> Self {
        Self {
            id: NEXT_SURFACE_ID.fetch_add(1, Ordering::Relaxed),
            generation: self.generation,
            width: self.width,
            height: self.height,
            pixels: self.pixels.clone(),
            bg_pixels: self.bg_pixels.clone(),
            non_zero_fg: self.non_zero_fg,
            non_zero_bg: self.non_zero_bg,
            damage: self.damage.clone(),
        }
    }
}

impl PixelSurface {
    pub fn new(width: usize, height: usize) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        Self {
            id: NEXT_SURFACE_ID.fetch_add(1, Ordering::Relaxed),
            generation: 1,
            width,
            height,
            pixels: vec![(Rgb::BLACK, 0); width * height],
            bg_pixels: vec![(Rgb::BLACK, 0); width * height],
            non_zero_fg: 0,
            non_zero_bg: 0,
            damage: TileDamage::new(width, height),
        }
    }

    #[inline]
    pub fn id(&self) -> u64 { self.id }
    #[inline]
    pub fn generation(&self) -> u64 { self.generation }
    #[inline]
    pub fn width(&self) -> usize { self.width }
    #[inline]
    pub fn height(&self) -> usize { self.height }
    #[inline]
    pub fn has_any_fg(&self) -> bool { self.non_zero_fg > 0 }
    #[inline]
    pub fn has_any_bg(&self) -> bool { self.non_zero_bg > 0 }
    #[inline]
    pub(crate) fn fg_row(&self, y: usize) -> &[(Rgb, u8)] {
        let start = y * self.width;
        &self.pixels[start..start + self.width]
    }
    #[inline]
    pub(crate) fn bg_row(&self, y: usize) -> &[(Rgb, u8)] {
        let start = y * self.width;
        &self.bg_pixels[start..start + self.width]
    }

    pub fn memory_bytes(&self) -> usize {
        (self.pixels.len() + self.bg_pixels.len()) * std::mem::size_of::<(Rgb, u8)>()
            + (self.damage.words.len() + self.damage.fg_words.len() + self.damage.bg_words.len())
                * std::mem::size_of::<u64>()
            + self.damage.fg_sub.len()
            + self.damage.bg_sub.len()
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
        let prev = self.pixels[idx];
        if prev != next {
            if prev.1 == 0 && alpha != 0 {
                self.non_zero_fg += 1;
            } else if prev.1 != 0 && alpha == 0 {
                self.non_zero_fg = self.non_zero_fg.saturating_sub(1);
            }
            self.pixels[idx] = next;
            self.damage.mark_fg_pixel(x, y);
            self.generation = self.generation.wrapping_add(1);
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
        let prev = self.bg_pixels[idx];
        if prev != next {
            if prev.1 == 0 && alpha != 0 {
                self.non_zero_bg += 1;
            } else if prev.1 != 0 && alpha == 0 {
                self.non_zero_bg = self.non_zero_bg.saturating_sub(1);
            }
            self.bg_pixels[idx] = next;
            self.damage.mark_bg_pixel(x, y);
            self.generation = self.generation.wrapping_add(1);
        }
    }

    #[inline]
    pub(crate) fn write_fg_span(&mut self, x0: usize, y: usize, src: &[(Rgb, u8)]) {
        if y >= self.height || x0 >= self.width || src.is_empty() {
            return;
        }
        let len = src.len().min(self.width - x0);
        let start = y * self.width + x0;
        let dst = &mut self.pixels[start..start + len];
        let mut any = false;
        for (k, &next) in src[..len].iter().enumerate() {
            let prev = dst[k];
            if prev != next {
                if prev.1 == 0 && next.1 != 0 {
                    self.non_zero_fg += 1;
                } else if prev.1 != 0 && next.1 == 0 {
                    self.non_zero_fg = self.non_zero_fg.saturating_sub(1);
                }
                dst[k] = next;
                self.damage.mark_fg_pixel(x0 + k, y);
                any = true;
            }
        }
        if any {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    #[inline]
    pub(crate) fn write_bg_span(&mut self, x0: usize, y: usize, src: &[(Rgb, u8)]) {
        if y >= self.height || x0 >= self.width || src.is_empty() {
            return;
        }
        let len = src.len().min(self.width - x0);
        let start = y * self.width + x0;
        let dst = &mut self.bg_pixels[start..start + len];
        let mut any = false;
        for (k, &next) in src[..len].iter().enumerate() {
            let prev = dst[k];
            if prev != next {
                if prev.1 == 0 && next.1 != 0 {
                    self.non_zero_bg += 1;
                } else if prev.1 != 0 && next.1 == 0 {
                    self.non_zero_bg = self.non_zero_bg.saturating_sub(1);
                }
                dst[k] = next;
                self.damage.mark_bg_pixel(x0 + k, y);
                any = true;
            }
        }
        if any {
            self.generation = self.generation.wrapping_add(1);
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
        if self.non_zero_bg == 0 {
            return;
        }
        for (i, px) in self.bg_pixels.iter_mut().enumerate() {
            if px.1 != 0 {
                *px = (Rgb::BLACK, 0);
                self.damage.mark_bg_pixel(i % self.width, i / self.width);
                self.generation = self.generation.wrapping_add(1);
            }
        }
        self.non_zero_bg = 0;
    }

    pub fn clear_all(&mut self) {
        let mut any = false;
        if self.non_zero_fg > 0 {
            for (i, px) in self.pixels.iter_mut().enumerate() {
                if px.1 != 0 {
                    *px = (Rgb::BLACK, 0);
                    self.damage.mark_fg_pixel(i % self.width, i / self.width);
                    any = true;
                }
            }
            self.non_zero_fg = 0;
        }
        if self.non_zero_bg > 0 {
            for (i, px) in self.bg_pixels.iter_mut().enumerate() {
                if px.1 != 0 {
                    *px = (Rgb::BLACK, 0);
                    self.damage.mark_bg_pixel(i % self.width, i / self.width);
                    any = true;
                }
            }
            self.non_zero_bg = 0;
        }
        if any {
            self.generation = self.generation.wrapping_add(1);
        } else {
            self.damage.clear();
        }
    }

    pub fn clear_dirty_tiles(&mut self) {
        if self.damage.is_empty() {
            return;
        }
        let w = self.width;
        let h = self.height;
        let tx_count = self.damage.tiles_x();
        let mut changed = false;
        for (wi, &word) in self.damage.words.iter().enumerate() {
            let mut bits = word;
            let base = wi * 64;
            while bits != 0 {
                let tidx = base + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let tx = tidx % tx_count;
                let ty = tidx / tx_count;
                let x0 = tx * TILE_SIZE;
                let y0 = ty * TILE_SIZE;
                let x1 = (x0 + TILE_SIZE).min(w);
                let y1 = (y0 + TILE_SIZE).min(h);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let i = y * w + x;
                        if self.pixels[i].1 != 0 {
                            self.pixels[i] = (Rgb::BLACK, 0);
                            self.non_zero_fg = self.non_zero_fg.saturating_sub(1);
                            changed = true;
                        }
                        if self.bg_pixels[i].1 != 0 {
                            self.bg_pixels[i] = (Rgb::BLACK, 0);
                            self.non_zero_bg = self.non_zero_bg.saturating_sub(1);
                            changed = true;
                        }
                    }
                }
            }
        }
        if changed {
            self.generation = self.generation.wrapping_add(1);
        }
    }
}
