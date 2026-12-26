//! Shared compositor overlay, capability flags, and tile-to-cell damage helpers.
use super::permissions::{Capability, CapabilityReport};
use crate::adapter::OutputAdapter;
use crate::pixel_art::{PixelSurface, TILE_SIZE};
use crate::vt::{CellBitset, Rgb, TerminalSource};

/// Optional compositor-only visual overlay that never mutates ground truth.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VisualOverlay {
    pub row_shift: Vec<(usize, i32)>,
    pub hidden_cells: Vec<(usize, usize)>,
    pub substituted_glyphs: Vec<(usize, usize, char)>,
}

impl VisualOverlay {
    pub fn clear(&mut self) {
        self.row_shift.clear();
        self.hidden_cells.clear();
        self.substituted_glyphs.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.row_shift.is_empty()
            && self.hidden_cells.is_empty()
            && self.substituted_glyphs.is_empty()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ComposeFlags {
    pub(crate) allow_bg: bool,
    pub(crate) allow_fg_adj: bool,
    pub(crate) allow_sub: bool,
    pub(crate) allow_disp: bool,
    pub(crate) allow_disint: bool,
    pub(crate) allow_contrast: bool,
    pub(crate) allow_offset: bool,
    pub(crate) allow_pass: bool,
}

impl ComposeFlags {
    pub(crate) fn from_report(r: &CapabilityReport) -> Self {
        Self {
            allow_bg: r.is_allowed(Capability::BackgroundAnimation),
            allow_fg_adj: r.is_allowed(Capability::ForegroundAdjustment),
            allow_sub: r.is_allowed(Capability::VisualGlyphSubstitution),
            allow_disp: r.is_allowed(Capability::VisualTextDisplacement),
            allow_disint: r.is_allowed(Capability::VisualTextDisintegration),
            allow_contrast: r.is_allowed(Capability::ContrastMitigation),
            allow_offset: r.is_allowed(Capability::HighlightOffset),
            allow_pass: r.is_allowed(Capability::PassthroughTransparency),
        }
    }
}

#[inline]
pub(crate) fn row_shift(allow_disp: bool, overlay: Option<&VisualOverlay>, r: usize) -> i32 {
    if allow_disp {
        overlay
            .and_then(|o| o.row_shift.iter().find(|&&(rr, _)| rr == r).map(|&(_, s)| s))
            .unwrap_or(0)
    } else {
        0
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn effective_char(
    vt: &dyn TerminalSource,
    cols: usize,
    r: usize,
    c: usize,
    shift_x: i32,
    allow_sub: bool,
    allow_disint: bool,
    overlay: Option<&VisualOverlay>,
) -> (usize, char) {
    let src_c = (c as i32 - shift_x).clamp(0, cols as i32 - 1) as usize;
    let mut ch = vt.cell(r, src_c).map_or(' ', |cell| cell.ch);
    if allow_sub {
        if let Some((_, _, g)) = overlay
            .and_then(|o| o.substituted_glyphs.iter().find(|&&(rr, cc, _)| rr == r && cc == c))
        {
            ch = *g;
        }
    }
    if allow_disint
        && overlay.is_some_and(|o| o.hidden_cells.iter().any(|&(rr, cc)| rr == r && cc == src_c))
    {
        ch = ' ';
    }
    (src_c, ch)
}

pub(crate) fn sample_cell_eff_bg(
    vt: &dyn TerminalSource,
    fx_surface: &PixelSurface,
    adapter: &dyn OutputAdapter,
    rows: usize,
    cols: usize,
    r: usize,
    c: usize,
) -> Option<Rgb> {
    let (x0, y0, x1, y1) = adapter.cell_pixel_rect(fx_surface.width(), fx_surface.height(), rows, cols, r, c);
    let mut any = false;
    'outer: for py in y0..y1 {
        for px in x0..x1 {
            if fx_surface.get_bg(px, py).1 > 0 {
                any = true;
                break 'outer;
            }
        }
    }
    if !any {
        return None;
    }
    let default_bg = vt.default_bg();
    let base_bg = vt
        .cell(r, c)
        .and_then(|cell| cell.bg.resolved_rgb(default_bg))
        .unwrap_or(default_bg);
    adapter
        .encode_cell_for_grid(fx_surface, rows, cols, r, c, base_bg)
        .explicit_bg
}

#[inline]
pub(crate) fn has_any_fg_in_cell(
    surf: &PixelSurface,
    adapter: &dyn OutputAdapter,
    rows: usize,
    cols: usize,
    r: usize,
    c: usize,
) -> bool {
    let (x0, y0, x1, y1) = adapter.cell_pixel_rect(surf.width(), surf.height(), rows, cols, r, c);
    for py in y0..y1 {
        for px in x0..x1 {
            if surf.get(px, py).1 > 0 {
                return true;
            }
        }
    }
    false
}

#[inline]
pub(crate) fn tile_to_cells(
    tx: usize,
    ty: usize,
    surf_w: usize,
    surf_h: usize,
    rows: usize,
    cols: usize,
) -> (usize, usize, usize, usize) {
    let px0 = tx * TILE_SIZE;
    let py0 = ty * TILE_SIZE;
    let px1 = (px0 + TILE_SIZE).min(surf_w).saturating_sub(1);
    let py1 = (py0 + TILE_SIZE).min(surf_h).saturating_sub(1);
    let c0 = (px0 * cols / surf_w.max(1)).min(cols - 1);
    let c1 = (px1 * cols / surf_w.max(1)).min(cols - 1);
    let r0 = (py0 * rows / surf_h.max(1)).min(rows - 1);
    let r1 = (py1 * rows / surf_h.max(1)).min(rows - 1);
    (r0, r1, c0, c1)
}

#[inline]
pub(crate) fn for_each_dirty_tile(
    words: &[u64],
    tx_count: usize,
    ty_count: usize,
    mut f: impl FnMut(usize, usize),
) {
    let total = tx_count * ty_count;
    for (wi, &word) in words.iter().enumerate() {
        let mut bits = word;
        let base = wi * 64;
        while bits != 0 {
            let tidx = base + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if tidx >= total {
                return;
            }
            f(tidx % tx_count, tidx / tx_count);
        }
    }
}

pub(crate) fn mark_word_rows(dw: &[u64], cols: usize, rows: usize, r0: &mut usize, r1: &mut usize) {
    let total = rows * cols;
    for (wi, &word) in dw.iter().enumerate() {
        let mut bits = word;
        let base = wi * 64;
        while bits != 0 {
            let idx = base + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if idx >= total {
                return;
            }
            let r = idx / cols;
            *r0 = (*r0).min(r);
            *r1 = (*r1).max(r);
        }
    }
}

pub(crate) fn mark_overlay_dirty(
    ov: &VisualOverlay,
    rows: usize,
    cols: usize,
    dirty: &mut CellBitset,
    supp_r0: &mut usize,
    supp_r1: &mut usize,
) {
    for &(r, _) in &ov.row_shift {
        if r < rows {
            dirty.mark_range(r * cols, (r + 1) * cols);
            *supp_r0 = (*supp_r0).min(r);
            *supp_r1 = (*supp_r1).max(r);
        }
    }
    for &(r, c) in &ov.hidden_cells {
        if r < rows && c < cols {
            dirty.mark(r * cols + c);
            *supp_r0 = (*supp_r0).min(r);
            *supp_r1 = (*supp_r1).max(r);
        }
    }
    for &(r, c, _) in &ov.substituted_glyphs {
        if r < rows && c < cols {
            dirty.mark(r * cols + c);
            *supp_r0 = (*supp_r0).min(r);
            *supp_r1 = (*supp_r1).max(r);
        }
    }
}

pub(crate) fn overlay_eq(prev: &VisualOverlay, cur: Option<&VisualOverlay>) -> bool {
    match cur {
        None => prev.is_empty(),
        Some(o) => prev == o,
    }
}

pub(crate) fn copy_overlay(dst: &mut VisualOverlay, src: Option<&VisualOverlay>) {
    match src {
        None => dst.clear(),
        Some(o) if dst != o => {
            dst.row_shift.clone_from(&o.row_shift);
            dst.hidden_cells.clone_from(&o.hidden_cells);
            dst.substituted_glyphs.clone_from(&o.substituted_glyphs);
        }
        Some(_) => {}
    }
}
