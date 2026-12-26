//! Per-effect isolated `LayerStack` with O(words) sparse `8×8` dirty-tile compositing.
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
}

impl LayerStack {
    pub fn new(width: usize, height: usize) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let composite = PixelSurface::new(width, height);
        let nw = composite.damage.words().len();
        Self {
            width,
            height,
            layers: Vec::new(),
            composite,
            dirty_fg: vec![0u64; nw],
            dirty_bg: vec![0u64; nw],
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

    /// Composite only dirty `8×8` tiles across enabled layers into the retained
    /// composite surface. Returns in O(words) with zero pixel reads when idle.
    pub fn compose_dirty(&mut self) -> &PixelSurface {
        self.composite.damage.clear();
        let nw = self.dirty_fg.len();
        self.dirty_fg.fill(0);
        self.dirty_bg.fill(0);

        let mut any_fg = false;
        let mut any_bg = false;

        for layer in &mut self.layers {
            if layer.pending_toggled_off {
                layer.pending_toggled_off = false;
                layer.surface.clear_all();
                let fg_w = layer.surface.damage.fg_words();
                let bg_w = layer.surface.damage.bg_words();
                for i in 0..nw {
                    if fg_w[i] != 0 {
                        self.dirty_fg[i] |= fg_w[i];
                        any_fg = true;
                    }
                    if bg_w[i] != 0 {
                        self.dirty_bg[i] |= bg_w[i];
                        any_bg = true;
                    }
                }
                layer.surface.damage.clear();
                continue;
            }
            if layer.pending_toggled_on {
                layer.pending_toggled_on = false;
                mark_occupied_tiles(&layer.surface, &mut self.dirty_fg, &mut self.dirty_bg, &mut any_fg, &mut any_bg);
            }
            if !layer.enabled {
                if !layer.surface.damage.is_empty() {
                    layer.surface.damage.clear();
                }
                continue;
            }
            if layer.surface.damage.has_fg_damage() {
                for (i, &w) in layer.surface.damage.fg_words().iter().enumerate().take(nw) {
                    if w != 0 {
                        self.dirty_fg[i] |= w;
                        any_fg = true;
                    }
                }
            }
            if layer.surface.damage.has_bg_damage() {
                for (i, &w) in layer.surface.damage.bg_words().iter().enumerate().take(nw) {
                    if w != 0 {
                        self.dirty_bg[i] |= w;
                        any_bg = true;
                    }
                }
            }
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
        let enabled_idx: Vec<usize> = self
            .layers
            .iter()
            .enumerate()
            .filter_map(|(i, l)| l.enabled.then_some(i))
            .collect();
        let single = (enabled_idx.len() == 1).then(|| enabled_idx[0]);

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
                let x0 = (tidx % tx_count) * TILE_SIZE;
                let y0 = (tidx / tx_count) * TILE_SIZE;
                let x1 = (x0 + TILE_SIZE).min(w);
                let y1 = (y0 + TILE_SIZE).min(h);
                if let Some(li) = single {
                    for y in y0..y1 {
                        let row = self.layers[li].surface.fg_row(y);
                        for (x, &(c, a)) in row.iter().enumerate().take(x1).skip(x0) {
                            self.composite.set(x, y, c, a);
                        }
                    }
                } else {
                    for y in y0..y1 {
                        for x in x0..x1 {
                            let (c, a) = blend_fg_at(&self.layers, &enabled_idx, x, y);
                            self.composite.set(x, y, c, a);
                        }
                    }
                }
            }

            while bg_bits != 0 {
                let tidx = base + bg_bits.trailing_zeros() as usize;
                bg_bits &= bg_bits - 1;
                if tidx >= total_tiles {
                    break;
                }
                let x0 = (tidx % tx_count) * TILE_SIZE;
                let y0 = (tidx / tx_count) * TILE_SIZE;
                let x1 = (x0 + TILE_SIZE).min(w);
                let y1 = (y0 + TILE_SIZE).min(h);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let (c, a) = blend_bg_at(&self.layers, &enabled_idx, x, y);
                        self.composite.set_bg(x, y, c, a);
                    }
                }
            }
        }

        &self.composite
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

fn mark_occupied_tiles(
    surf: &PixelSurface,
    dirty_fg: &mut [u64],
    dirty_bg: &mut [u64],
    any_fg: &mut bool,
    any_bg: &mut bool,
) {
    let w = surf.width();
    let h = surf.height();
    let tx_count = surf.damage.tiles_x();
    for y in 0..h {
        let ty = y / TILE_SIZE;
        for x in 0..w {
            let tx = x / TILE_SIZE;
            let tidx = ty * tx_count + tx;
            if surf.get(x, y).1 != 0 {
                dirty_fg[tidx / 64] |= 1u64 << (tidx % 64);
                *any_fg = true;
            }
            if surf.get_bg(x, y).1 != 0 {
                dirty_bg[tidx / 64] |= 1u64 << (tidx % 64);
                *any_bg = true;
            }
        }
    }
}
