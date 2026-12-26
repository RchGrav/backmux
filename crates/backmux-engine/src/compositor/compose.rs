//! Layer 3 compositor: combines immutable `VtGrid` ground truth, dual-plane
//! `PixelSurface` effects, OKLab contrast mitigation, and visual-only overlays.
//!
//! Mandatory background-plane rule: foreground sub-pixels (`surf.get`) never
//! alter cell backgrounds behind occupied glyphs or create halo boxes over a
//! background wave. Only explicit background pixels (`surf.get_bg`) alter `bg`.
use super::color::{apply_contrast_mitigation, oklch_to_rgb, rgb_to_oklab};
use super::permissions::{Capability, CapabilityReport, EffectConfig, EffectDeclaration, UserRestrictions};
use super::telemetry::EffectTelemetry;
use crate::adapter::OutputAdapter;
use crate::pixel_art::PixelSurface;
use crate::vt::{CellAttrs, CellBgState, Rgb, VtGrid};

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
}

impl Compositor {
    pub fn new(rows: usize, cols: usize) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        Self {
            rows,
            cols,
            last_report: None,
            telemetry: EffectTelemetry::default(),
            composed: Vec::with_capacity(rows * cols),
        }
    }

    pub fn composed(&self) -> &[CompositedCell] {
        &self.composed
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

        for r in 0..self.rows {
            let shift_x = if allow_disp {
                overlay
                    .and_then(|o| o.row_shift.iter().find(|&&(rr, _)| rr == r).map(|&(_, s)| s))
                    .unwrap_or(0)
            } else {
                0
            };
            for c in 0..self.cols {
                self.telemetry.cells_evaluated += 1;
                let src_c = (c as i32 - shift_x).clamp(0, self.cols as i32 - 1) as usize;
                let gt = vt.get(r, src_c).copied().unwrap_or_default();

                let mut ch = gt.ch;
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

                let base_bg = gt.bg.resolved_rgb(vt.default_bg).unwrap_or(vt.default_bg);
                let has_fg_fx = allow_bg && has_any_fg_pixel(fx_surface, c * sub_w, r * sub_h, sub_w, sub_h);
                let has_bg_fx = allow_bg && has_any_bg_pixel(fx_surface, c * sub_w, r * sub_h, sub_w, sub_h);

                if ch == ' ' || (gt.bg == CellBgState::Transparent && allow_pass) {
                    if !has_fg_fx && !has_bg_fx {
                        self.composed.push(CompositedCell {
                            ch: ' ',
                            fg: gt.fg,
                            bg: base_bg,
                            attrs: gt.attrs,
                            effect_visible: false,
                        });
                    } else {
                        let encoded = adapter.encode_cell(fx_surface, r, c, base_bg);
                        let out_bg = if let Some(eff_bg) = encoded.explicit_bg {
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
                            // Preserve HalfBlock 2-row packing in empty cells when no explicit bg exists;
                            // for BrailleAdapter `encoded.bg` is already `base_bg`.
                            encoded.bg
                        } else {
                            base_bg
                        };

                        let mut out_fg = if encoded.ch == ' ' { out_bg } else { encoded.fg };
                        if allow_contrast && encoded.ch != ' ' && encoded.explicit_bg.is_some() {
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
                    if has_bg_fx {
                        let encoded = adapter.encode_cell(fx_surface, r, c, base_bg);
                        if let Some(eff_bg) = encoded.explicit_bg {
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
