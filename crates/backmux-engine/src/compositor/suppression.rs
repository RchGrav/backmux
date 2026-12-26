//! Separable 2D text-region background suppression field.
//!
//! Keeps text at least one OKLab shade brighter than explicit background effects
//! without darkening text or carving hard per-letter boxes. Supports row-bounded
//! `recompute_rows` so localized background updates never scan the full grid.
use super::color::{rgb_to_oklab, SHADE_DELTA_L};
use super::damage::{effective_char, row_shift, VisualOverlay};
use crate::vt::{CellBgState, Rgb, TerminalSource};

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
    }

    pub(crate) fn clear_rows(&mut self, r0: usize, r1_incl: usize) {
        let r1 = r1_incl.min(self.rows.saturating_sub(1));
        if r0 > r1 {
            return;
        }
        let lo = r0 * self.cols;
        let hi = (r1 + 1) * self.cols;
        self.raw_supp[lo..hi].fill(0.0);
        self.horiz_supp[lo..hi].fill(0.0);
        self.smooth_supp[lo..hi].fill(0.0);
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
    ) {
        if self.rows == 0 || self.cols == 0 || r0 > r1_incl {
            return;
        }
        let rows = self.rows;
        let cols = self.cols;
        let r1 = r1_incl.min(rows - 1);
        let pad_r0 = r0.saturating_sub(2);
        let pad_r1 = (r1 + 2).min(rows - 1);

        // Pass 1 & Pass 2 & Pass 3a on padded row range so vertical kernel reads valid neighbors.
        for r in pad_r0..=pad_r1 {
            let base = r * cols;
            self.raw_supp[base..base + cols].fill(0.0);
            let shift_x = row_shift(allow_disp, overlay, r);

            for c in 0..cols {
                let idx = base + c;
                let Some(eff_bg) = cell_eff_bg[idx] else {
                    continue;
                };
                let (src_c, ch) =
                    effective_char(vt, cols, r, c, shift_x, allow_sub, allow_disint, overlay);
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
                self.raw_supp[idx] = deficit;
            }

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
            for c in 0..cols {
                let mut env_max = 0.0f32;
                let mut conv = 0.0f32;
                let mut wsum = 0.0f32;
                for &(dr, w) in &KW_Y {
                    let nr = r as isize + dr;
                    if nr >= 0 && nr < rows as isize {
                        let v = self.horiz_supp[nr as usize * cols + c];
                        env_max = env_max.max(v * w);
                        conv += v * w;
                        wsum += w;
                    }
                }
                let norm = if wsum > 0.0 { conv / wsum } else { 0.0 };
                let blended = 0.78 * env_max + 0.22 * norm;
                let idx = base + c;
                self.smooth_supp[idx] = blended.max(self.raw_supp[idx]);
            }
        }
    }
}
