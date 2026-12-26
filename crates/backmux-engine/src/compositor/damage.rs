//! Shared compositor overlay, O(1) overlay scratch index, capability flags,
//! and sub-tile-to-cell damage helpers.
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

/// Per-compositor scratch structure turning `VisualOverlay` lookups into O(1)
/// array and bitset checks without altering the public `VisualOverlay` API.
pub(crate) struct OverlayScratch {
    row_shifts: Vec<i32>,
    hidden_bits: CellBitset,
    sub_bits: CellBitset,
    has_shifts: bool,
    has_hidden: bool,
    has_sub: bool,
}

impl OverlayScratch {
    pub(crate) fn new(rows: usize, cols: usize) -> Self {
        Self {
            row_shifts: vec![0; rows],
            hidden_bits: CellBitset::new(rows * cols),
            sub_bits: CellBitset::new(rows * cols),
            has_shifts: false,
            has_hidden: false,
            has_sub: false,
        }
    }

    pub(crate) fn prepare(&mut self, ov: Option<&VisualOverlay>, rows: usize, cols: usize) {
        if self.has_shifts {
            self.row_shifts.fill(0);
            self.has_shifts = false;
        }
        if self.has_hidden {
            self.hidden_bits.clear();
            self.has_hidden = false;
        }
        if self.has_sub {
            self.sub_bits.clear();
            self.has_sub = false;
        }
        let Some(o) = ov else { return; };
        if !o.row_shift.is_empty() {
            for &(r, s) in &o.row_shift {
                if r < rows && s != 0 && self.row_shifts[r] == 0 {
                    self.row_shifts[r] = s;
                    self.has_shifts = true;
                }
            }
        }
        if !o.hidden_cells.is_empty() {
            for &(r, c) in &o.hidden_cells {
                if r < rows && c < cols {
                    self.hidden_bits.mark(r * cols + c);
                    self.has_hidden = true;
                }
            }
        }
        if !o.substituted_glyphs.is_empty() {
            for &(r, c, _) in &o.substituted_glyphs {
                if r < rows && c < cols {
                    self.sub_bits.mark(r * cols + c);
                    self.has_sub = true;
                }
            }
        }
    }

    #[inline]
    pub(crate) fn row_shift(&self, allow_disp: bool, r: usize) -> i32 {
        if allow_disp && self.has_shifts {
            self.row_shifts[r]
        } else {
            0
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub(crate) fn effective_char(
        &self,
        vt: &dyn TerminalSource,
        cols: usize,
        r: usize,
        c: usize,
        shift_x: i32,
        allow_sub: bool,
        allow_disint: bool,
        overlay: Option<&VisualOverlay>,
    ) -> (usize, char) {
        let src_c = (c as i64 - i64::from(shift_x)) as usize;
        if src_c >= cols {
            return (cols, ' ');
        }
        let cell = vt.cell(r, src_c).unwrap_or_default();
        if (cell.width == 2 && c + 1 == cols) || (cell.width == 0 && c == 0) {
            return (cols, ' ');
        }
        let mut ch = cell.ch;
        if allow_sub && self.has_sub && self.sub_bits.is_set(r * cols + c) {
            if let Some((_, _, g)) = overlay
                .and_then(|o| o.substituted_glyphs.iter().find(|&&(rr, cc, _)| rr == r && cc == c))
            {
                ch = *g;
            }
        }
        if allow_disint && self.has_hidden && self.hidden_bits.is_set(r * cols + src_c) {
            ch = ' ';
        }
        (src_c, ch)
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
pub(crate) fn sample_cell_eff_bg(
    vt: &dyn TerminalSource,
    fx_surface: &PixelSurface,
    adapter: &dyn OutputAdapter,
    rows: usize,
    cols: usize,
    r: usize,
    c: usize,
) -> Option<Rgb> {
    adapter.sample_explicit_bg_for_grid(fx_surface, rows, cols, r, c, vt.default_bg())
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn pixel_rect_to_cells(
    px0: usize,
    py0: usize,
    px1: usize,
    py1: usize,
    surf_w: usize,
    surf_h: usize,
    rows: usize,
    cols: usize,
    direct_braille_2x4: bool,
) -> (usize, usize, usize, usize) {
    if direct_braille_2x4 {
        let r0 = (py0 / 4).min(rows - 1);
        let r1 = (py1 / 4).min(rows - 1);
        let c0 = (px0 / 2).min(cols - 1);
        let c1 = (px1 / 2).min(cols - 1);
        return (r0, r1, c0, c1);
    }
    let sw = surf_w.max(1);
    let sh = surf_h.max(1);
    let c0 = (px0 * cols / sw).min(cols - 1);
    let c1 = (((px1 + 1) * cols).saturating_sub(1) / sw).min(cols - 1);
    let r0 = (py0 * rows / sh).min(rows - 1);
    let r1 = (((py1 + 1) * rows).saturating_sub(1) / sh).min(rows - 1);
    (r0, r1, c0, c1)
}

#[inline]
pub(crate) fn for_each_dirty_subblock(
    words: &[u64],
    sub_masks: &[u8],
    tx_count: usize,
    ty_count: usize,
    surf_w: usize,
    surf_h: usize,
    mut f: impl FnMut(usize, usize, usize, usize),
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
            let tx0 = (tidx % tx_count) * TILE_SIZE;
            let ty0 = (tidx / tx_count) * TILE_SIZE;
            let mut sub = sub_masks[tidx];
            while sub != 0 {
                let sb = sub.trailing_zeros() as usize;
                sub &= sub - 1;
                let px0 = tx0 + (sb & 3) * 2;
                let py0 = ty0 + (sb >> 2) * 4;
                if px0 >= surf_w || py0 >= surf_h {
                    continue;
                }
                let px1 = (px0 + 1).min(surf_w - 1);
                let py1 = (py0 + 3).min(surf_h - 1);
                f(px0, py0, px1, py1);
            }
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
