//! Layer 3 compositor: combines immutable `VtGrid` ground truth, dual-plane
//! `PixelSurface` effects, signed OKLab contrast mitigation, 2D smooth text-region
//! background suppression, and visual-only overlays.
//!
//! Mandatory background-plane rule: foreground sub-pixels (`surf.get`) never
//! alter cell backgrounds behind occupied glyphs or create halo boxes over a
//! background wave. Only explicit background pixels (`surf.get_bg`) alter `bg`.
use super::color::{
    apply_contrast_mitigation, oklch_to_rgb, rgb_to_oklab, suppress_bg_lightness, SHADE_DELTA_L,
};
use super::permissions::{
    Capability, CapabilityReport, EffectConfig, EffectDeclaration, UserRestrictions,
};
use super::telemetry::EffectTelemetry;
use crate::adapter::OutputAdapter;
use crate::pixel_art::PixelSurface;
use crate::vt::{CellAttrs, CellBgState, Rgb, VtGrid};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompositedCell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
    pub attrs: CellAttrs,
    pub effect_visible: bool,
}

/// Optional compositor-only visual overlay that never mutates `VtGrid`.
#[derive(Clone, Debug, Default)]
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
}

pub struct Compositor {
    rows: usize,
    cols: usize,
    pub last_report: Option<CapabilityReport>,
    pub telemetry: EffectTelemetry,
    composed: Vec<CompositedCell>,
    cell_eff_bg: Vec<Option<Rgb>>,
    raw_supp: Vec<f32>,
    horiz_supp: Vec<f32>,
    smooth_supp: Vec<f32>,
}

impl Compositor {
    pub fn new(rows: usize, cols: usize) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let total = rows * cols;
        Self {
            rows,
            cols,
            last_report: None,
            telemetry: EffectTelemetry::default(),
            composed: Vec::with_capacity(total),
            cell_eff_bg: vec![None; total],
            raw_supp: vec![0.0; total],
            horiz_supp: vec![0.0; total],
            smooth_supp: vec![0.0; total],
        }
    }

    pub fn composed(&self) -> &[CompositedCell] {
        &self.composed
    }

    #[allow(clippy::too_many_arguments)]
    fn effective_char(
        &self,
        vt: &VtGrid,
        r: usize,
        c: usize,
        shift_x: i32,
        allow_sub: bool,
        allow_disint: bool,
        overlay: Option<&VisualOverlay>,
    ) -> (usize, char) {
        let src_c = (c as i32 - shift_x).clamp(0, self.cols as i32 - 1) as usize;
        let mut ch = vt.get(r, src_c).map_or(' ', |cell| cell.ch);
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

    #[allow(clippy::too_many_arguments)]
    fn build_suppression_field(
        &mut self,
        vt: &VtGrid,
        allow_disp: bool,
        allow_sub: bool,
        allow_disint: bool,
        overlay: Option<&VisualOverlay>,
    ) {
        let rows = self.rows;
        let cols = self.cols;
        self.raw_supp.fill(0.0);

        // Pass 1: raw ceiling deficit for each occupied glyph on a non-explicit background.
        for r in 0..rows {
            let shift_x = row_shift(allow_disp, overlay, r);
            for c in 0..cols {
                let idx = r * cols + c;
                let Some(eff_bg) = self.cell_eff_bg[idx] else {
                    continue;
                };
                let (src_c, ch) =
                    self.effective_char(vt, r, c, shift_x, allow_sub, allow_disint, overlay);
                if ch == ' ' {
                    continue;
                }
                let gt = vt.get(r, src_c).copied().unwrap_or_default();
                if matches!(gt.bg, CellBgState::ExplicitRgb(_) | CellBgState::ExplicitBlack) {
                    continue;
                }
                let fg_l = rgb_to_oklab(gt.fg).l;
                let bg_l = rgb_to_oklab(eff_bg).l;
                let lifted_fg_l = fg_l.max((bg_l + SHADE_DELTA_L).min(1.0));
                let deficit = (SHADE_DELTA_L - (lifted_fg_l - bg_l)).max(0.0);
                self.raw_supp[idx] = deficit;
            }
        }

        // Pass 2: bridge short internal word spaces (1..=3 cols) so phrases form one pillow.
        for r in 0..rows {
            let base = r * cols;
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
                            if self.cell_eff_bg[base + gc].is_some() {
                                self.raw_supp[base + gc] = bridge;
                            }
                        }
                    }
                }
            }
        }

        // Pass 3a: separable horizontal halo preserving core plateaus.
        for r in 0..rows {
            let base = r * cols;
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

        // Pass 3b: separable vertical halo feathering r±1..2 smoothly back to full effect.
        for r in 0..rows {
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
                let idx = r * cols + c;
                self.smooth_supp[idx] = blended.max(self.raw_supp[idx]);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compose(
        &mut self,
        vt: &VtGrid,
        fx_surface: &PixelSurface,
        adapter: &dyn OutputAdapter,
        decl: EffectDeclaration,
        cfg: EffectConfig,
        restrictions: UserRestrictions,
        overlay: Option<&VisualOverlay>,
        force_full: bool,
    ) -> &[CompositedCell] {
        let report = CapabilityReport::evaluate(decl, cfg, restrictions);
        let allow_bg = report.is_allowed(Capability::BackgroundAnimation);
        let allow_sub = report.is_allowed(Capability::VisualGlyphSubstitution);
        let allow_disp = report.is_allowed(Capability::VisualTextDisplacement);
        let allow_disint = report.is_allowed(Capability::VisualTextDisintegration);
        let allow_contrast = report.is_allowed(Capability::ContrastMitigation);
        let allow_offset = report.is_allowed(Capability::HighlightOffset);
        let allow_pass = report.is_allowed(Capability::PassthroughTransparency);

        self.composed.clear();
        self.telemetry.cells_evaluated = 0;

        let sub_w = adapter.subpixel_cols().max(1);
        let sub_h = adapter.subpixel_rows().max(1);
        let _ = force_full;

        // Pre-sample explicit background plane; skip 2D suppression when no bg pixels exist.
        let mut any_bg = false;
        self.cell_eff_bg.fill(None);
        if allow_bg {
            for r in 0..self.rows {
                for c in 0..self.cols {
                    if has_any_bg_pixel(fx_surface, c * sub_w, r * sub_h, sub_w, sub_h) {
                        let base_bg = vt
                            .get(r, c)
                            .and_then(|cell| cell.bg.resolved_rgb(vt.default_bg))
                            .unwrap_or(vt.default_bg);
                        self.cell_eff_bg[r * self.cols + c] =
                            adapter.encode_cell(fx_surface, r, c, base_bg).explicit_bg;
                        any_bg = true;
                    }
                }
            }
        }
        if any_bg && allow_contrast {
            self.build_suppression_field(vt, allow_disp, allow_sub, allow_disint, overlay);
        } else {
            self.smooth_supp.fill(0.0);
        }

        for r in 0..self.rows {
            let shift_x = row_shift(allow_disp, overlay, r);
            for c in 0..self.cols {
                self.telemetry.cells_evaluated += 1;
                let idx = r * self.cols + c;
                let (src_c, ch) =
                    self.effective_char(vt, r, c, shift_x, allow_sub, allow_disint, overlay);
                let gt = vt.get(r, src_c).copied().unwrap_or_default();
                let base_bg = gt.bg.resolved_rgb(vt.default_bg).unwrap_or(vt.default_bg);
                let has_fg_fx = allow_bg && has_any_fg_pixel(fx_surface, c * sub_w, r * sub_h, sub_w, sub_h);
                let raw_eff_bg = self.cell_eff_bg[idx];
                let supp_eff_bg = raw_eff_bg.map(|eb| {
                    if allow_contrast && self.smooth_supp[idx] > 0.0 {
                        suppress_bg_lightness(eb, self.smooth_supp[idx])
                    } else {
                        eb
                    }
                });

                if ch == ' ' || (gt.bg == CellBgState::Transparent && allow_pass) {
                    if !has_fg_fx && supp_eff_bg.is_none() {
                        self.composed.push(CompositedCell {
                            ch: ' ',
                            fg: gt.fg,
                            bg: base_bg,
                            attrs: gt.attrs,
                            effect_visible: false,
                        });
                    } else {
                        let encoded = adapter.encode_cell(fx_surface, r, c, base_bg);
                        let out_bg = if let Some(eff_bg) = supp_eff_bg {
                            if matches!(gt.bg, CellBgState::ExplicitRgb(_) | CellBgState::ExplicitBlack) {
                                if allow_contrast {
                                    apply_contrast_mitigation(gt.fg, gt.bg, eff_bg, vt.default_bg, allow_offset).1
                                } else {
                                    base_bg
                                }
                            } else {
                                eff_bg
                            }
                        } else if encoded.ch != ' ' {
                            encoded.bg
                        } else {
                            base_bg
                        };

                        let mut out_fg = if encoded.ch == ' ' { out_bg } else { encoded.fg };
                        if allow_contrast && encoded.ch != ' ' && supp_eff_bg.is_some() {
                            let mut df = rgb_to_oklab(out_fg);
                            let db = rgb_to_oklab(out_bg);
                            if (df.l - db.l).abs() < 0.22 {
                                df.l = (db.l + 0.28).min(1.0);
                                out_fg = oklch_to_rgb(df);
                            }
                        }
                        self.composed.push(CompositedCell {
                            ch: encoded.ch,
                            fg: out_fg,
                            bg: out_bg,
                            attrs: gt.attrs,
                            effect_visible: true,
                        });
                    }
                } else {
                    // Occupied glyph cell: foreground-only sub-pixels are occluded and never
                    // bleed into the cell's background. Only explicit bg_pixels alter bg.
                    let mut fg = gt.fg;
                    let mut bg = base_bg;
                    let mut fx_vis = false;
                    if let Some(eff_bg) = supp_eff_bg {
                        if allow_contrast {
                            let (m_fg, m_bg, _) = apply_contrast_mitigation(
                                fg,
                                gt.bg,
                                eff_bg,
                                vt.default_bg,
                                allow_offset,
                            );
                            fg = m_fg;
                            bg = m_bg;
                        } else if gt.bg == CellBgState::TerminalDefault {
                            bg = eff_bg;
                        }
                        fx_vis = true;
                    }
                    self.composed.push(CompositedCell {
                        ch,
                        fg,
                        bg,
                        attrs: gt.attrs,
                        effect_visible: fx_vis,
                    });
                }
            }
        }
        self.telemetry.memory_bytes = fx_surface.memory_bytes()
            + self.composed.capacity() * std::mem::size_of::<CompositedCell>();
        self.last_report = Some(report);
        &self.composed
    }
}

#[inline]
fn row_shift(allow_disp: bool, overlay: Option<&VisualOverlay>, r: usize) -> i32 {
    if allow_disp {
        overlay
            .and_then(|o| o.row_shift.iter().find(|&&(rr, _)| rr == r).map(|&(_, s)| s))
            .unwrap_or(0)
    } else {
        0
    }
}

#[inline]
fn has_any_fg_pixel(surf: &PixelSurface, x0: usize, y0: usize, w: usize, h: usize) -> bool {
    for dy in 0..h {
        for dx in 0..w {
            if surf.get(x0 + dx, y0 + dy).1 > 0 {
                return true;
            }
        }
    }
    false
}

#[inline]
fn has_any_bg_pixel(surf: &PixelSurface, x0: usize, y0: usize, w: usize, h: usize) -> bool {
    for dy in 0..h {
        for dx in 0..w {
            if surf.get_bg(x0 + dx, y0 + dy).1 > 0 {
                return true;
            }
        }
    }
    false
}
