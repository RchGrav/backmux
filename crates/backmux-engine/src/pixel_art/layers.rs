//! Per-effect isolated `LayerStack` with O(words) sparse `8×8` tile + `2×4`
//! sub-block compositing and zero per-frame heap allocations.
//!
//! Each effect owns its own `PixelSurface` layer so clearing or moving one effect's
//! pixels can never erase overlapping pixels belonging to another effect.
use super::surface::{PixelSurface, TILE_SIZE};
use crate::vt::Rgb;

struct Layer {
    name: &'static str,
    surface: PixelSurface,
    enabled: bool,
    pending_toggled_on: bool,
    pending_toggled_off: bool,
}

pub struct LayerStack {
    width: usize,
    height: usize,
    layers: Vec<Layer>,
    composite: PixelSurface,
    dirty_fg: Vec<u64>,
    dirty_bg: Vec<u64>,
    dirty_fg_sub: Vec<u8>,
    dirty_bg_sub: Vec<u8>,
    fg_layers: Vec<usize>,
    bg_layers: Vec<usize>,
}

impl LayerStack {
    pub fn new(width: usize, height: usize) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let composite = PixelSurface::new(width, height);
        let nw = composite.damage.words().len();
        let n_tiles = composite.damage.tiles_x() * composite.damage.tiles_y();
        Self {
            width,
            height,
            layers: Vec::new(),
            composite,
            dirty_fg: vec![0u64; nw],
            dirty_bg: vec![0u64; nw],
            dirty_fg_sub: vec![0u8; n_tiles],
            dirty_bg_sub: vec![0u8; n_tiles],
            fg_layers: Vec::with_capacity(8),
            bg_layers: Vec::with_capacity(8),
        }
    }

    pub fn width(&self) -> usize { self.width }
    pub fn height(&self) -> usize { self.height }
    pub fn len(&self) -> usize { self.layers.len() }
    pub fn is_empty(&self) -> bool { self.layers.is_empty() }

    pub fn add_layer(&mut self, name: &'static str) -> usize {
        let idx = self.layers.len();
        self.layers.push(Layer {
            name,
            surface: PixelSurface::new(self.width, self.height),
            enabled: true,
            pending_toggled_on: false,
            pending_toggled_off: false,
        });
        idx
    }

    pub fn layer_name(&self, idx: usize) -> &'static str {
        self.layers[idx].name
    }

    pub fn layer(&self, idx: usize) -> &PixelSurface {
        &self.layers[idx].surface
    }

    pub fn layer_mut(&mut self, idx: usize) -> &mut PixelSurface {
        &mut self.layers[idx].surface
    }

    pub fn is_layer_enabled(&self, idx: usize) -> bool {
        self.layers[idx].enabled
    }

    pub fn set_layer_enabled(&mut self, idx: usize, enabled: bool) {
        let layer = &mut self.layers[idx];
        if layer.enabled == enabled {
            return;
        }
        layer.enabled = enabled;
        if enabled {
            layer.pending_toggled_on = true;
            layer.pending_toggled_off = false;
        } else {
            layer.pending_toggled_off = true;
            layer.pending_toggled_on = false;
        }
    }

    pub fn composite(&self) -> &PixelSurface {
        &self.composite
    }

    pub fn memory_bytes(&self) -> usize {
        self.composite.memory_bytes()
            + self.layers.iter().map(|l| l.surface.memory_bytes()).sum::<usize>()
    }

    /// Composite only dirty `2×4` sub-blocks across enabled layers into the
    /// retained composite surface. Returns in O(words) with zero pixel reads when idle.
    pub fn compose_dirty(&mut self) -> &PixelSurface {
        self.composite.damage.clear();
        let nw = self.dirty_fg.len();
        let n_tiles = self.dirty_fg_sub.len();
        self.dirty_fg.fill(0);
        self.dirty_bg.fill(0);

        let mut any_fg = false;
        let mut any_bg = false;

        for layer in &mut self.layers {
            if layer.pending_toggled_off {
                layer.pending_toggled_off = false;
                layer.surface.clear_all();
                merge_damage(
                    &layer.surface,
                    nw,
                    n_tiles,
                    &mut self.dirty_fg,
                    &mut self.dirty_fg_sub,
                    &mut self.dirty_bg,
                    &mut self.dirty_bg_sub,
                    &mut any_fg,
                    &mut any_bg,
                );
                layer.surface.damage.clear();
                continue;
            }
            if layer.pending_toggled_on {
                layer.pending_toggled_on = false;
                mark_occupied_tiles(
                    &layer.surface,
                    &mut self.dirty_fg,
                    &mut self.dirty_fg_sub,
                    &mut self.dirty_bg,
                    &mut self.dirty_bg_sub,
                    &mut any_fg,
                    &mut any_bg,
                );
            }
            if !layer.enabled {
                if !layer.surface.damage.is_empty() {
                    layer.surface.damage.clear();
                }
                continue;
            }
            merge_damage(
                &layer.surface,
                nw,
                n_tiles,
                &mut self.dirty_fg,
                &mut self.dirty_fg_sub,
                &mut self.dirty_bg,
                &mut self.dirty_bg_sub,
                &mut any_fg,
                &mut any_bg,
            );
            layer.surface.damage.clear();
        }

        if !any_fg && !any_bg {
            return &self.composite;
        }

        let tx_count = self.composite.damage.tiles_x();
        let ty_count = self.composite.damage.tiles_y();
        let total_tiles = tx_count * ty_count;
        let w = self.width;
        let h = self.height;

        self.fg_layers.clear();
        self.bg_layers.clear();
        for (i, l) in self.layers.iter().enumerate() {
            if l.enabled {
                if l.surface.has_any_fg() {
                    self.fg_layers.push(i);
                }
                if l.surface.has_any_bg() {
                    self.bg_layers.push(i);
                }
            }
        }

        for wi in 0..nw {
            let mut fg_bits = self.dirty_fg[wi];
            let mut bg_bits = self.dirty_bg[wi];
            let base = wi * 64;

            while fg_bits != 0 {
                let tidx = base + fg_bits.trailing_zeros() as usize;
                fg_bits &= fg_bits - 1;
                if tidx >= total_tiles {
                    break;
                }
                let tx0 = (tidx % tx_count) * TILE_SIZE;
                let ty0 = (tidx / tx_count) * TILE_SIZE;
                let mut sub = self.dirty_fg_sub[tidx];
                if sub == 0xFF {
                    copy_fg_rect(
                        &self.layers,
                        &self.fg_layers,
                        &mut self.composite,
                        tx0,
                        ty0,
                        (tx0 + TILE_SIZE).min(w),
                        (ty0 + TILE_SIZE).min(h),
                    );
                    continue;
                }
                if (sub & 0x0F) == 0x0F {
                    copy_fg_rect(
                        &self.layers,
                        &self.fg_layers,
                        &mut self.composite,
                        tx0,
                        ty0,
                        (tx0 + TILE_SIZE).min(w),
                        (ty0 + 4).min(h),
                    );
                    sub &= !0x0F;
                }
                if (sub & 0xF0) == 0xF0 && ty0 + 4 < h {
                    copy_fg_rect(
                        &self.layers,
                        &self.fg_layers,
                        &mut self.composite,
                        tx0,
                        ty0 + 4,
                        (tx0 + TILE_SIZE).min(w),
                        (ty0 + TILE_SIZE).min(h),
                    );
                    sub &= !0xF0;
                }
                while sub != 0 {
                    let sb = sub.trailing_zeros() as usize;
                    sub &= sub - 1;
                    let x0 = tx0 + (sb & 3) * 2;
                    let y0 = ty0 + (sb >> 2) * 4;
                    if x0 >= w || y0 >= h {
                        continue;
                    }
                    copy_fg_rect(
                        &self.layers,
                        &self.fg_layers,
                        &mut self.composite,
                        x0,
                        y0,
                        (x0 + 2).min(w),
                        (y0 + 4).min(h),
                    );
                }
            }

            while bg_bits != 0 {
                let tidx = base + bg_bits.trailing_zeros() as usize;
                bg_bits &= bg_bits - 1;
                if tidx >= total_tiles {
                    break;
                }
                let tx0 = (tidx % tx_count) * TILE_SIZE;
                let ty0 = (tidx / tx_count) * TILE_SIZE;
                let mut sub = self.dirty_bg_sub[tidx];
                if sub == 0xFF {
                    copy_bg_rect(
                        &self.layers,
                        &self.bg_layers,
                        &mut self.composite,
                        tx0,
                        ty0,
                        (tx0 + TILE_SIZE).min(w),
                        (ty0 + TILE_SIZE).min(h),
                    );
                    continue;
                }
                if (sub & 0x0F) == 0x0F {
                    copy_bg_rect(
                        &self.layers,
                        &self.bg_layers,
                        &mut self.composite,
                        tx0,
                        ty0,
                        (tx0 + TILE_SIZE).min(w),
                        (ty0 + 4).min(h),
                    );
                    sub &= !0x0F;
                }
                if (sub & 0xF0) == 0xF0 && ty0 + 4 < h {
                    copy_bg_rect(
                        &self.layers,
                        &self.bg_layers,
                        &mut self.composite,
                        tx0,
                        ty0 + 4,
                        (tx0 + TILE_SIZE).min(w),
                        (ty0 + TILE_SIZE).min(h),
                    );
                    sub &= !0xF0;
                }
                while sub != 0 {
                    let sb = sub.trailing_zeros() as usize;
                    sub &= sub - 1;
                    let x0 = tx0 + (sb & 3) * 2;
                    let y0 = ty0 + (sb >> 2) * 4;
                    if x0 >= w || y0 >= h {
                        continue;
                    }
                    copy_bg_rect(
                        &self.layers,
                        &self.bg_layers,
                        &mut self.composite,
                        x0,
                        y0,
                        (x0 + 2).min(w),
                        (y0 + 4).min(h),
                    );
                }
            }
        }

        &self.composite
    }
}

#[inline]
fn copy_fg_rect(
    layers: &[Layer],
    fg_layers: &[usize],
    composite: &mut PixelSurface,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
) {
    match fg_layers.len() {
        0 => {
            for y in y0..y1 {
                for x in x0..x1 {
                    composite.set(x, y, Rgb::BLACK, 0);
                }
            }
        }
        1 => {
            let li = fg_layers[0];
            for y in y0..y1 {
                let slice = &layers[li].surface.fg_row(y)[x0..x1];
                composite.write_fg_span(x0, y, slice);
            }
        }
        _ => {
            for y in y0..y1 {
                for x in x0..x1 {
                    let (c, a) = blend_fg_at(layers, fg_layers, x, y);
                    composite.set(x, y, c, a);
                }
            }
        }
    }
}

#[inline]
fn copy_bg_rect(
    layers: &[Layer],
    bg_layers: &[usize],
    composite: &mut PixelSurface,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
) {
    match bg_layers.len() {
        0 => {
            for y in y0..y1 {
                for x in x0..x1 {
                    composite.set_bg(x, y, Rgb::BLACK, 0);
                }
            }
        }
        1 => {
            let li = bg_layers[0];
            for y in y0..y1 {
                let slice = &layers[li].surface.bg_row(y)[x0..x1];
                composite.write_bg_span(x0, y, slice);
            }
        }
        _ => {
            for y in y0..y1 {
                for x in x0..x1 {
                    let (c, a) = blend_bg_at(layers, bg_layers, x, y);
                    composite.set_bg(x, y, c, a);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn merge_plane(
    src_words: &[u64],
    src_sub: &[u8],
    nw: usize,
    n_tiles: usize,
    dst_words: &mut [u64],
    dst_sub: &mut [u8],
    any: &mut bool,
) {
    for (wi, &sw) in src_words.iter().enumerate().take(nw) {
        if sw == 0 {
            continue;
        }
        let mut dw = dst_words[wi];
        let mut bits = sw;
        let base = wi * 64;
        while bits != 0 {
            let b = bits.trailing_zeros() as usize;
            let bit = 1u64 << b;
            bits &= bits - 1;
            let tidx = base + b;
            if tidx >= n_tiles {
                break;
            }
            if (dw & bit) == 0 {
                dst_sub[tidx] = src_sub[tidx];
            } else {
                dst_sub[tidx] |= src_sub[tidx];
            }
            dw |= bit;
        }
        dst_words[wi] = dw;
        *any = true;
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn merge_damage(
    surf: &PixelSurface,
    nw: usize,
    n_tiles: usize,
    dirty_fg: &mut [u64],
    dirty_fg_sub: &mut [u8],
    dirty_bg: &mut [u64],
    dirty_bg_sub: &mut [u8],
    any_fg: &mut bool,
    any_bg: &mut bool,
) {
    if surf.damage.has_fg_damage() {
        merge_plane(
            surf.damage.fg_words(),
            surf.damage.fg_sub_masks(),
            nw,
            n_tiles,
            dirty_fg,
            dirty_fg_sub,
            any_fg,
        );
    }
    if surf.damage.has_bg_damage() {
        merge_plane(
            surf.damage.bg_words(),
            surf.damage.bg_sub_masks(),
            nw,
            n_tiles,
            dirty_bg,
            dirty_bg_sub,
            any_bg,
        );
    }
}

#[inline]
fn blend_fg_at(layers: &[Layer], enabled: &[usize], x: usize, y: usize) -> (Rgb, u8) {
    let mut out = (Rgb::BLACK, 0u8);
    for &li in enabled {
        let (c, a) = layers[li].surface.get(x, y);
        if a == 0 {
            continue;
        }
        if a == 255 || out.1 == 0 {
            out = (c, a);
        } else {
            out = (alpha_over(out.0, c, a), out.1.max(a));
        }
    }
    out
}

#[inline]
fn blend_bg_at(layers: &[Layer], enabled: &[usize], x: usize, y: usize) -> (Rgb, u8) {
    let mut out = (Rgb::BLACK, 0u8);
    for &li in enabled {
        let (c, a) = layers[li].surface.get_bg(x, y);
        if a == 0 {
            continue;
        }
        if a == 255 || out.1 == 0 {
            out = (c, a);
        } else {
            out = (alpha_over(out.0, c, a), out.1.max(a));
        }
    }
    out
}

#[inline]
fn alpha_over(dst: Rgb, src: Rgb, src_a: u8) -> Rgb {
    let a = src_a as u32;
    let inv = 255 - a;
    Rgb::new(
        ((src.r as u32 * a + dst.r as u32 * inv + 127) / 255) as u8,
        ((src.g as u32 * a + dst.g as u32 * inv + 127) / 255) as u8,
        ((src.b as u32 * a + dst.b as u32 * inv + 127) / 255) as u8,
    )
}

#[inline]
fn mark_sub_bit(words: &mut [u64], subs: &mut [u8], tidx: usize, sbit: u8) {
    let wi = tidx / 64;
    let bit = 1u64 << (tidx % 64);
    if (words[wi] & bit) == 0 {
        subs[tidx] = sbit;
    } else {
        subs[tidx] |= sbit;
    }
    words[wi] |= bit;
}

fn mark_occupied_tiles(
    surf: &PixelSurface,
    dirty_fg: &mut [u64],
    dirty_fg_sub: &mut [u8],
    dirty_bg: &mut [u64],
    dirty_bg_sub: &mut [u8],
    any_fg: &mut bool,
    any_bg: &mut bool,
) {
    let w = surf.width();
    let h = surf.height();
    let tx_count = surf.damage.tiles_x();
    let check_fg = surf.has_any_fg();
    let check_bg = surf.has_any_bg();
    if !check_fg && !check_bg {
        return;
    }
    for y in 0..h {
        let ty = y / TILE_SIZE;
        let sr = (y >> 2) & 1;
        let fg_r = check_fg.then(|| surf.fg_row(y));
        let bg_r = check_bg.then(|| surf.bg_row(y));
        for x in 0..w {
            let tx = x / TILE_SIZE;
            let tidx = ty * tx_count + tx;
            let sbit = 1u8 << ((sr << 2) | ((x >> 1) & 3));
            if let Some(r) = fg_r {
                if r[x].1 != 0 {
                    mark_sub_bit(dirty_fg, dirty_fg_sub, tidx, sbit);
                    *any_fg = true;
                }
            }
            if let Some(r) = bg_r {
                if r[x].1 != 0 {
                    mark_sub_bit(dirty_bg, dirty_bg_sub, tidx, sbit);
                    *any_bg = true;
                }
            }
        }
    }
}
