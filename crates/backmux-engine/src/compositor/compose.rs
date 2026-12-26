//! Layer 3 compositor: combines immutable `TerminalSource` ground truth,
//! dual-plane `PixelSurface` effects, signed OKLab contrast mitigation, 2D smooth
//! text-region suppression, and visual-only overlays with end-to-end `2×4`
//! sub-tile-to-cell damage propagation (`0` cells evaluated when idle).
use super::color::{
    apply_contrast_mitigation_policy, oklch_to_rgb, rgb_to_oklab, suppress_bg_lightness,
};
use super::damage::{
    copy_overlay, for_each_dirty_subblock, mark_overlay_dirty, mark_word_rows, overlay_eq,
    pixel_rect_to_cells, sample_cell_eff_bg, ComposeFlags, OverlayScratch,
};
pub use super::damage::VisualOverlay;
use super::permissions::{CapabilityReport, EffectConfig, EffectDeclaration, UserRestrictions};
use super::suppression::SuppressionField;
use super::telemetry::EffectTelemetry;
use crate::adapter::OutputAdapter;
use crate::pixel_art::PixelSurface;
use crate::vt::{CellAttrs, CellBitset, CellBgState, Rgb, TerminalSource, VtGrid};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompositedCell {
    pub ch: char,
    pub combining: Option<std::sync::Arc<str>>,
    pub fg: Rgb,
    pub bg: Rgb,
    pub attrs: CellAttrs,
    pub width: u8,
    pub effect_visible: bool,
}

type ComposeParams = (
    EffectDeclaration,
    EffectConfig,
    UserRestrictions,
    &'static str,
    usize,
    usize,
);

pub struct Compositor {
    rows: usize,
    cols: usize,
    pub last_report: Option<CapabilityReport>,
    pub telemetry: EffectTelemetry,
    composed: Vec<CompositedCell>,
    dirty_cells: CellBitset,
    cell_eff_bg: Vec<Option<Rgb>>,
    active_bg_cells: usize,
    suppression: SuppressionField,
    ov_scratch: OverlayScratch,
    last_vt_state: Option<(u64, u64)>,
    last_surf_state: Option<(u64, u64)>,
    last_params: Option<ComposeParams>,
    prev_overlay: VisualOverlay,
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
            dirty_cells: CellBitset::new(total),
            cell_eff_bg: vec![None; total],
            active_bg_cells: 0,
            suppression: SuppressionField::new(rows, cols),
            ov_scratch: OverlayScratch::new(rows, cols),
            last_vt_state: None,
            last_surf_state: None,
            last_params: None,
            prev_overlay: VisualOverlay::default(),
        }
    }

    pub fn composed(&self) -> &[CompositedCell] { &self.composed }
    pub fn dirty_cells(&self) -> &CellBitset { &self.dirty_cells }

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
        self.compose_source(vt, fx_surface, adapter, decl, cfg, restrictions, overlay, force_full)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compose_source(
        &mut self,
        vt: &dyn TerminalSource,
        fx_surface: &PixelSurface,
        adapter: &dyn OutputAdapter,
        decl: EffectDeclaration,
        cfg: EffectConfig,
        restrictions: UserRestrictions,
        overlay: Option<&VisualOverlay>,
        force_full: bool,
    ) -> &[CompositedCell] {
        let report = CapabilityReport::evaluate(decl, cfg, restrictions);
        let flags = ComposeFlags::from_report(&report);
        let total = self.rows * self.cols;
        let cur_params: ComposeParams = (
            decl,
            cfg,
            restrictions,
            adapter.name(),
            fx_surface.width(),
            fx_surface.height(),
        );

        let need_full = force_full
            || self.composed.len() != total
            || self.last_params != Some(cur_params)
            || self.last_vt_state.map(|(id, _)| id) != Some(vt.source_id())
            || self.last_surf_state.map(|(id, _)| id) != Some(fx_surface.id());

        let vt_key = (vt.source_id(), vt.generation());
        let surf_key = (fx_surface.id(), fx_surface.generation());

        if !need_full {
            let vt_changed = self.last_vt_state != Some(vt_key);
            let surf_changed =
                self.last_surf_state != Some(surf_key) && !fx_surface.damage.is_empty();
            let ov_changed = !overlay_eq(&self.prev_overlay, overlay);

            if !vt_changed && !surf_changed && !ov_changed {
                self.dirty_cells.clear();
                self.telemetry.cells_evaluated = 0;
                self.last_report = Some(report);
                return &self.composed;
            }

            if self.try_compose_incremental(
                vt,
                fx_surface,
                adapter,
                flags,
                overlay,
                vt_changed,
                surf_changed,
                ov_changed,
            ) {
                self.finish_state(fx_surface, vt_key, surf_key, cur_params, overlay, report);
                return &self.composed;
            }
        }

        self.compose_full(vt, fx_surface, adapter, flags, overlay);
        self.finish_state(fx_surface, vt_key, surf_key, cur_params, overlay, report);
        &self.composed
    }

    fn finish_state(
        &mut self,
        fx_surface: &PixelSurface,
        vt_key: (u64, u64),
        surf_key: (u64, u64),
        cur_params: ComposeParams,
        overlay: Option<&VisualOverlay>,
        report: CapabilityReport,
    ) {
        self.last_vt_state = Some(vt_key);
        self.last_surf_state = Some(surf_key);
        self.last_params = Some(cur_params);
        copy_overlay(&mut self.prev_overlay, overlay);
        self.telemetry.memory_bytes = fx_surface.memory_bytes()
            + self.composed.capacity() * std::mem::size_of::<CompositedCell>();
        self.last_report = Some(report);
    }

    fn compose_full(
        &mut self,
        vt: &dyn TerminalSource,
        fx_surface: &PixelSurface,
        adapter: &dyn OutputAdapter,
        flags: ComposeFlags,
        overlay: Option<&VisualOverlay>,
    ) {
        let rows = self.rows;
        let cols = self.cols;
        let total = rows * cols;
        self.ov_scratch.prepare(overlay, rows, cols);
        self.composed.resize(
            total,
            CompositedCell {
                combining: None,
                ch: ' ',
                fg: vt.default_fg(),
                bg: vt.default_bg(),
                attrs: CellAttrs(0),
                width: 1,
                effect_visible: false,
            },
        );
        self.dirty_cells.fill_all();
        self.telemetry.cells_evaluated = 0;

        self.cell_eff_bg.fill(None);
        self.active_bg_cells = 0;
        if flags.allow_bg && fx_surface.has_any_bg() {
            for r in 0..rows {
                for c in 0..cols {
                    let eff = sample_cell_eff_bg(vt, fx_surface, adapter, rows, cols, r, c);
                    if eff.is_some() {
                        self.active_bg_cells += 1;
                    }
                    self.cell_eff_bg[r * cols + c] = eff;
                }
            }
        }
        if self.active_bg_cells > 0 && flags.allow_contrast {
            self.suppression.recompute_rows(
                vt, &self.cell_eff_bg, 0, rows - 1,
                flags.allow_fg_adj, flags.allow_disp, flags.allow_sub, flags.allow_disint,
                overlay, &self.ov_scratch, None,
            );
        } else {
            self.suppression.clear_all();
        }

        for r in 0..rows {
            for c in 0..cols {
                let idx = r * cols + c;
                self.composed[idx] =
                    self.compose_cell(vt, fx_surface, adapter, flags, overlay, r, c);
                self.telemetry.cells_evaluated += 1;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn try_compose_incremental(
        &mut self,
        vt: &dyn TerminalSource,
        fx_surface: &PixelSurface,
        adapter: &dyn OutputAdapter,
        flags: ComposeFlags,
        overlay: Option<&VisualOverlay>,
        vt_changed: bool,
        surf_changed: bool,
        ov_changed: bool,
    ) -> bool {
        let rows = self.rows;
        let cols = self.cols;
        self.ov_scratch.prepare(overlay, rows, cols);
        self.dirty_cells.clear();
        let mut supp_r0 = usize::MAX;
        let mut supp_r1 = 0usize;

        if vt_changed {
            let Some(dw) = vt.dirty_words() else { return false; };
            self.dirty_cells.or_words(dw);
            if let Some(ov) = overlay.filter(|_| flags.allow_disp) {
                for &(r, shift) in &ov.row_shift {
                    if r < rows && shift != 0 {
                        self.dirty_cells.mark_range(r * cols, (r + 1) * cols);
                    }
                }
            }
            if self.active_bg_cells > 0 && flags.allow_contrast {
                mark_word_rows(dw, cols, rows, &mut supp_r0, &mut supp_r1);
            }
        }

        if ov_changed {
            mark_overlay_dirty(
                &self.prev_overlay, rows, cols, &mut self.dirty_cells, &mut supp_r0, &mut supp_r1,
            );
            if let Some(ov) = overlay {
                mark_overlay_dirty(ov, rows, cols, &mut self.dirty_cells, &mut supp_r0, &mut supp_r1);
            }
        }

        if surf_changed {
            let tx_count = fx_surface.damage.tiles_x();
            let ty_count = fx_surface.damage.tiles_y();
            let sw = fx_surface.width();
            let sh = fx_surface.height();
            let direct_braille_2x4 = adapter.subpixel_cols() == 2
                && adapter.subpixel_rows() == 4
                && sw <= cols.saturating_mul(2)
                && sh <= rows.saturating_mul(4);

            if fx_surface.damage.has_fg_damage() {
                for_each_dirty_subblock(
                    fx_surface.damage.fg_words(),
                    fx_surface.damage.fg_sub_masks(),
                    tx_count,
                    ty_count,
                    sw,
                    sh,
                    |px0, py0, px1, py1| {
                        let (r0, r1, c0, c1) = pixel_rect_to_cells(
                            px0, py0, px1, py1, sw, sh, rows, cols, direct_braille_2x4,
                        );
                        for r in r0..=r1 {
                            self.dirty_cells.mark_range(r * cols + c0, r * cols + c1 + 1);
                        }
                    },
                );
            }

            if fx_surface.damage.has_bg_damage() && flags.allow_bg {
                for_each_dirty_subblock(
                    fx_surface.damage.bg_words(),
                    fx_surface.damage.bg_sub_masks(),
                    tx_count,
                    ty_count,
                    sw,
                    sh,
                    |px0, py0, px1, py1| {
                        let (r0, r1, c0, c1) = pixel_rect_to_cells(
                            px0, py0, px1, py1, sw, sh, rows, cols, direct_braille_2x4,
                        );
                        for r in r0..=r1 {
                            let mut row_changed = false;
                            for c in c0..=c1 {
                                let idx = r * cols + c;
                                let prev = self.cell_eff_bg[idx];
                                let next =
                                    sample_cell_eff_bg(vt, fx_surface, adapter, rows, cols, r, c);
                                if prev != next {
                                    if prev.is_some() && next.is_none() {
                                        self.active_bg_cells = self.active_bg_cells.saturating_sub(1);
                                    } else if prev.is_none() && next.is_some() {
                                        self.active_bg_cells += 1;
                                    }
                                    self.cell_eff_bg[idx] = next;
                                    self.dirty_cells.mark(idx);
                                    row_changed = true;
                                }
                            }
                            if row_changed {
                                supp_r0 = supp_r0.min(r);
                                supp_r1 = supp_r1.max(r);
                            }
                        }
                    },
                );
            }
        }

        if supp_r0 <= supp_r1 {
            let hr0 = supp_r0.saturating_sub(2);
            let hr1 = (supp_r1 + 2).min(rows - 1);
            if self.active_bg_cells > 0 && flags.allow_contrast {
                self.suppression.recompute_rows(
                    vt, &self.cell_eff_bg, hr0, hr1,
                    flags.allow_fg_adj, flags.allow_disp, flags.allow_sub, flags.allow_disint,
                    overlay, &self.ov_scratch, Some(&mut self.dirty_cells),
                );
            } else {
                self.suppression.clear_rows(hr0, hr1, Some(&mut self.dirty_cells));
            }
        }

        let mut evaluated = 0usize;
        for (wi, &word) in self.dirty_cells.words().iter().enumerate() {
            let mut w = word;
            let base = wi * 64;
            while w != 0 {
                let idx = base + w.trailing_zeros() as usize;
                w &= w - 1;
                if idx >= rows * cols {
                    break;
                }
                let r = idx / cols;
                let c = idx % cols;
                self.composed[idx] =
                    self.compose_cell(vt, fx_surface, adapter, flags, overlay, r, c);
                evaluated += 1;
            }
        }
        self.telemetry.cells_evaluated = evaluated;
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn compose_cell(
        &self,
        vt: &dyn TerminalSource,
        fx_surface: &PixelSurface,
        adapter: &dyn OutputAdapter,
        flags: ComposeFlags,
        overlay: Option<&VisualOverlay>,
        r: usize,
        c: usize,
    ) -> CompositedCell {
        let idx = r * self.cols + c;
        let shift_x = self.ov_scratch.row_shift(flags.allow_disp, r);
        let (src_c, ch) = self.ov_scratch.effective_char(
            vt, self.cols, r, c, shift_x, flags.allow_sub, flags.allow_disint, overlay,
        );
        let gt = (src_c < self.cols).then(|| vt.cell(r, src_c)).flatten().unwrap_or_default();
        let default_bg = vt.default_bg();
        let base_bg = gt.bg.resolved_rgb(default_bg).unwrap_or(default_bg);
        let is_transparent = gt.bg == CellBgState::Transparent;
        let allow_effect_here = !is_transparent || flags.allow_pass;

        let raw_eff_bg = if allow_effect_here { self.cell_eff_bg[idx] } else { None };
        let supp_eff_bg = raw_eff_bg.map(|eb| {
            let s = self.suppression.get(idx);
            if flags.allow_contrast && s > 0.0 {
                suppress_bg_lightness(eb, s)
            } else {
                eb
            }
        });

        if ch == ' ' {
            if gt.width == 0 || !allow_effect_here {
                return CompositedCell {
                    combining: None,
                    ch: ' ', fg: gt.fg, bg: base_bg, attrs: gt.attrs, width: gt.width, effect_visible: false,
                };
            }
            if !flags.allow_bg && supp_eff_bg.is_none() {
                return CompositedCell {
                    combining: None,
                    ch: ' ', fg: gt.fg, bg: base_bg, attrs: gt.attrs, width: gt.width, effect_visible: false,
                };
            }
            let encoded = adapter.encode_cell_for_grid(fx_surface, self.rows, self.cols, r, c, base_bg);
            if encoded.ch == ' ' && supp_eff_bg.is_none() {
                return CompositedCell {
                    combining: None,
                    ch: ' ', fg: gt.fg, bg: base_bg, attrs: gt.attrs, width: gt.width, effect_visible: false,
                };
            }
            let out_bg = if let Some(eff_bg) = supp_eff_bg {
                if matches!(gt.bg, CellBgState::ExplicitRgb(_) | CellBgState::ExplicitBlack) {
                    if flags.allow_contrast {
                        apply_contrast_mitigation_policy(
                            gt.fg, gt.bg, eff_bg, default_bg, flags.allow_offset, flags.allow_fg_adj,
                        ).1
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
            if flags.allow_contrast && flags.allow_fg_adj && encoded.ch != ' ' && supp_eff_bg.is_some() {
                let mut df = rgb_to_oklab(out_fg);
                let db = rgb_to_oklab(out_bg);
                if (df.l - db.l).abs() < 0.22 {
                    df.l = (db.l + 0.28).min(1.0);
                    out_fg = oklch_to_rgb(df);
                }
            }
            return CompositedCell {
                combining: None,
                ch: encoded.ch, fg: out_fg, bg: out_bg, attrs: gt.attrs, width: 1, effect_visible: true,
            };
        }

        let mut fg = gt.fg;
        let mut bg = base_bg;
        let mut fx_vis = false;
        if let Some(eff_bg) = supp_eff_bg {
            if flags.allow_contrast {
                let (m_fg, m_bg, _) = apply_contrast_mitigation_policy(
                    fg, gt.bg, eff_bg, default_bg, flags.allow_offset, flags.allow_fg_adj,
                );
                fg = if flags.allow_fg_adj { m_fg } else { gt.fg };
                bg = m_bg;
            } else if matches!(
                gt.bg,
                CellBgState::TerminalDefault | CellBgState::Transparent | CellBgState::Unknown
            ) {
                bg = eff_bg;
            }
            fx_vis = true;
        }
        let combining = if ch == gt.ch { vt.combining(r, src_c) } else { None };
        CompositedCell { ch, combining, fg, bg, attrs: gt.attrs, width: gt.width, effect_visible: fx_vis }
    }
}
