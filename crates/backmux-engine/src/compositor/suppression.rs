//! Separable 2D text-region background suppression field.
//!
//! Keeps text at least one OKLab shade brighter than explicit background effects
//! without darkening text or carving hard per-letter boxes. Tracks `row_has_raw`
//! so rows with no contrast deficit skip bridging/convolution, and marks only
//! cells whose `smooth_supp` value actually changed.
use super::color::{rgb_to_oklab, SHADE_DELTA_L};
use super::damage::{OverlayScratch, VisualOverlay};
use crate::vt::{CellBgState, CellBitset, Rgb, TerminalSource};

const KW_X: [(isize, f32); 9] = [
    (-4, 0.04),
    (-3, 0.14),
    (-2, 0.34),
    (-1, 0.66),
    (0, 1.00),
    (1, 0.66),
    (2, 0.34),
    (3, 0.14),
    (4, 0.04),
];
const KW_Y: [(isize, f32); 5] = [(-2, 0.10), (-1, 0.42), (0, 1.00), (1, 0.42), (2, 0.10)];
const MAX_BRIDGED_SPACE: usize = 5;

pub(crate) struct SuppressionField {
    rows: usize,
    cols: usize,
    raw_supp: Vec<f32>,
    horiz_supp: Vec<f32>,
    smooth_supp: Vec<f32>,
    row_has_raw: Vec<bool>,
}

impl SuppressionField {
    pub(crate) fn new(rows: usize, cols: usize) -> Self {
        let total = rows * cols;
        Self {
            rows,
            cols,
            raw_supp: vec![0.0; total],
            horiz_supp: vec![0.0; total],
            smooth_supp: vec![0.0; total],
            row_has_raw: vec![false; rows],
        }
    }

    #[inline]
    pub(crate) fn get(&self, idx: usize) -> f32 {
        self.smooth_supp[idx]
    }

    pub(crate) fn clear_all(&mut self) {
        self.raw_supp.fill(0.0);
        self.horiz_supp.fill(0.0);
        self.smooth_supp.fill(0.0);
        self.row_has_raw.fill(false);
    }

    pub(crate) fn clear_rows(
        &mut self,
        r0: usize,
        r1_incl: usize,
        dirty_cells: Option<&mut CellBitset>,
    ) {
        let r1 = r1_incl.min(self.rows.saturating_sub(1));
        if r0 > r1 {
            return;
        }
        let lo = r0 * self.cols;
        let hi = (r1 + 1) * self.cols;
        self.raw_supp[lo..hi].fill(0.0);
        self.horiz_supp[lo..hi].fill(0.0);
        self.row_has_raw[r0..=r1].fill(false);
        if let Some(dirty) = dirty_cells {
            for (idx, val) in self.smooth_supp.iter_mut().enumerate().take(hi).skip(lo) {
                if *val != 0.0 {
                    *val = 0.0;
                    dirty.mark(idx);
                }
            }
        } else {
            self.smooth_supp[lo..hi].fill(0.0);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn recompute_rows(
        &mut self,
        vt: &dyn TerminalSource,
        cell_eff_bg: &[Option<Rgb>],
        r0: usize,
        r1_incl: usize,
        allow_fg_adj: bool,
        allow_disp: bool,
        allow_sub: bool,
        allow_disint: bool,
        overlay: Option<&VisualOverlay>,
        ov_scratch: &OverlayScratch,
        mut dirty_cells: Option<&mut CellBitset>,
    ) {
        if self.rows == 0 || self.cols == 0 || r0 > r1_incl {
            return;
        }
        let rows = self.rows;
        let cols = self.cols;
        let r1 = r1_incl.min(rows - 1);
        let pad_r0 = r0.saturating_sub(2);
        let pad_r1 = (r1 + 2).min(rows - 1);

        // Pass 1, Pass 2 & Pass 3a on padded row range so vertical kernel reads valid neighbors.
        for r in pad_r0..=pad_r1 {
            let base = r * cols;
            let shift_x = ov_scratch.row_shift(allow_disp, r);
            if self.row_has_raw[r] {
                self.raw_supp[base..base + cols].fill(0.0);
            }
            let mut has_raw = false;

            for c in 0..cols {
                let idx = base + c;
                let Some(eff_bg) = cell_eff_bg[idx] else {
                    continue;
                };
                let (src_c, ch) = ov_scratch.effective_char(
                    vt, cols, r, c, shift_x, allow_sub, allow_disint, overlay,
                );
                if ch == ' ' {
                    continue;
                }
                let gt = vt.cell(r, src_c).unwrap_or_default();
                if matches!(gt.bg, CellBgState::ExplicitRgb(_) | CellBgState::ExplicitBlack) {
                    continue;
                }
                let fg_l = rgb_to_oklab(gt.fg).l;
                let bg_l = rgb_to_oklab(eff_bg).l;
                let lifted_fg_l = if allow_fg_adj {
                    fg_l.max((bg_l + SHADE_DELTA_L).min(1.0))
                } else {
                    fg_l
                };
                let deficit = (SHADE_DELTA_L - (lifted_fg_l - bg_l)).max(0.0);
                if deficit > 0.0 {
                    self.raw_supp[idx] = deficit;
                    has_raw = true;
                }
            }

            if !has_raw {
                if self.row_has_raw[r] {
                    self.horiz_supp[base..base + cols].fill(0.0);
                }
                self.row_has_raw[r] = false;
                continue;
            }
            self.row_has_raw[r] = true;

            // Bridge short internal word spaces so phrases form one unified cushion.
            let mut c = 0;
            while c < cols {
                if self.raw_supp[base + c] > 0.0 {
                    c += 1;
                    continue;
                }
                let start = c;
                while c < cols && self.raw_supp[base + c] == 0.0 {
                    c += 1;
                }
                let end = c;
                let gap = end - start;
                if gap <= MAX_BRIDGED_SPACE && start > 0 && end < cols {
                    let left = self.raw_supp[base + start - 1];
                    let right = self.raw_supp[base + end];
                    if left > 0.0 && right > 0.0 {
                        let bridge = 0.5 * (left + right);
                        for gc in start..end {
                            if cell_eff_bg[base + gc].is_some() {
                                self.raw_supp[base + gc] = bridge;
                            }
                        }
                    }
                }
            }

            // Pass 3a: separable horizontal halo preserving core plateaus.
            for c in 0..cols {
                let mut env_max = 0.0f32;
                let mut conv = 0.0f32;
                let mut wsum = 0.0f32;
                for &(dc, w) in &KW_X {
                    let nc = c as isize + dc;
                    if nc >= 0 && nc < cols as isize {
                        let v = self.raw_supp[base + nc as usize];
                        env_max = env_max.max(v * w);
                        conv += v * w;
                        wsum += w;
                    }
                }
                let norm = if wsum > 0.0 { conv / wsum } else { 0.0 };
                let blended = 0.78 * env_max + 0.22 * norm;
                self.horiz_supp[base + c] = blended.max(self.raw_supp[base + c]);
            }
        }

        // Pass 3b: separable vertical halo over requested row range [r0..=r1].
        for r in r0..=r1 {
            let base = r * cols;
            let nr0 = r.saturating_sub(2);
            let nr1 = (r + 2).min(rows - 1);
            let any_raw = self.row_has_raw[nr0..=nr1].iter().any(|&b| b);
            if !any_raw {
                if let Some(dirty) = dirty_cells.as_deref_mut() {
                    for (idx, val) in self
                        .smooth_supp
                        .iter_mut()
                        .enumerate()
                        .take(base + cols)
                        .skip(base)
                    {
                        if *val != 0.0 {
                            *val = 0.0;
                            dirty.mark(idx);
                        }
                    }
                } else {
                    self.smooth_supp[base..base + cols].fill(0.0);
                }
                continue;
            }
            for c in 0..cols {
                let mut env_max = 0.0f32;
                let mut conv = 0.0f32;
                let mut wsum = 0.0f32;
                for &(dr, w) in &KW_Y {
                    let nr = r as isize + dr;
                    if nr >= 0 && nr < rows as isize {
                        let nr = nr as usize;
                        if !self.row_has_raw[nr] {
                            wsum += w;
                            continue;
                        }
                        let v = self.horiz_supp[nr * cols + c];
                        env_max = env_max.max(v * w);
                        conv += v * w;
                        wsum += w;
                    }
                }
                let norm = if wsum > 0.0 { conv / wsum } else { 0.0 };
                let blended = 0.78 * env_max + 0.22 * norm;
                let idx = base + c;
                let new_val = blended.max(self.raw_supp[idx]);
                if new_val.to_bits() != self.smooth_supp[idx].to_bits() {
                    self.smooth_supp[idx] = new_val;
                    if let Some(dirty) = dirty_cells.as_deref_mut() {
                        dirty.mark(idx);
                    }
                }
            }
        }
    }
}
