//! Representation-independent output adapters: `2×4` Braille (`U+2800..U+28FF`)
//! and `1×2` half-block (`▀`), proving Layer 1 never depends on Braille.
//!
//! Foreground sub-pixels (`surf.get`) and explicit background canvas pixels
//! (`surf.get_bg`) remain strictly separated via `OutputCell::explicit_bg`.
//! Both adapters support proportional `encode_cell_for_grid` mapping so switching
//! between Braille and half-block over the same surface never crops the scene.
use crate::pixel_art::PixelSurface;
use crate::vt::Rgb;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputCell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
    /// Present only when the effect explicitly painted `bg_pixels` in this cell.
    pub explicit_bg: Option<Rgb>,
}

pub trait OutputAdapter {
    fn name(&self) -> &'static str;
    fn subpixel_cols(&self) -> usize;
    fn subpixel_rows(&self) -> usize;

    fn encode_cell(&self, surf: &PixelSurface, cell_row: usize, cell_col: usize, bg: Rgb) -> OutputCell;

    fn cell_pixel_rect(
        &self,
        surf_w: usize,
        surf_h: usize,
        grid_rows: usize,
        grid_cols: usize,
        cell_row: usize,
        cell_col: usize,
    ) -> (usize, usize, usize, usize) {
        let rows = grid_rows.max(1);
        let cols = grid_cols.max(1);
        let x0 = cell_col * surf_w / cols;
        let x1 = ((cell_col + 1) * surf_w / cols).max(x0 + 1).min(surf_w);
        let y0 = cell_row * surf_h / rows;
        let y1 = ((cell_row + 1) * surf_h / rows).max(y0 + 1).min(surf_h);
        (x0, y0, x1, y1)
    }

    fn encode_cell_for_grid(
        &self,
        surf: &PixelSurface,
        _grid_rows: usize,
        _grid_cols: usize,
        cell_row: usize,
        cell_col: usize,
        bg: Rgb,
    ) -> OutputCell {
        self.encode_cell(surf, cell_row, cell_col, bg)
    }

    fn sample_explicit_bg_for_grid(
        &self,
        surf: &PixelSurface,
        grid_rows: usize,
        grid_cols: usize,
        cell_row: usize,
        cell_col: usize,
        default_bg: Rgb,
    ) -> Option<Rgb> {
        if !surf.has_any_bg() {
            return None;
        }
        self.encode_cell_for_grid(surf, grid_rows, grid_cols, cell_row, cell_col, default_bg)
            .explicit_bg
    }
}

/// Standard `2×4` Braille output adapter (`U+2800 + mask`).
pub struct BrailleAdapter;

const BRAILLE_BITS: [[u8; 2]; 4] = [
    [0x01, 0x08],
    [0x02, 0x10],
    [0x04, 0x20],
    [0x40, 0x80],
];

impl OutputAdapter for BrailleAdapter {
    fn name(&self) -> &'static str { "braille-2x4" }
    fn subpixel_cols(&self) -> usize { 2 }
    fn subpixel_rows(&self) -> usize { 4 }

    fn cell_pixel_rect(
        &self,
        surf_w: usize,
        surf_h: usize,
        grid_rows: usize,
        grid_cols: usize,
        cell_row: usize,
        cell_col: usize,
    ) -> (usize, usize, usize, usize) {
        if surf_w <= grid_cols.saturating_mul(2) && surf_h <= grid_rows.saturating_mul(4) {
            let x0 = (cell_col * 2).min(surf_w);
            let y0 = (cell_row * 4).min(surf_h);
            return (x0, y0, (x0 + 2).min(surf_w), (y0 + 4).min(surf_h));
        }
        let rows = grid_rows.max(1);
        let cols = grid_cols.max(1);
        let x0 = cell_col * surf_w / cols;
        let x1 = ((cell_col + 1) * surf_w / cols).max(x0 + 1).min(surf_w);
        let y0 = cell_row * surf_h / rows;
        let y1 = ((cell_row + 1) * surf_h / rows).max(y0 + 1).min(surf_h);
        (x0, y0, x1, y1)
    }

    fn encode_cell(&self, surf: &PixelSurface, cell_row: usize, cell_col: usize, bg: Rgb) -> OutputCell {
        let x0 = cell_col * 2;
        let y0 = cell_row * 4;
        let sw = surf.width();
        let sh = surf.height();
        let check_bg = surf.has_any_bg();
        let mut mask = 0u8;
        let (mut sr, mut sg, mut sb, mut n) = (0u32, 0u32, 0u32, 0u32);
        let (mut br, mut bg_sum, mut bb, mut nb) = (0u32, 0u32, 0u32, 0u32);
        for (dy, row_bits) in BRAILLE_BITS.iter().enumerate() {
            let py = y0 + dy;
            if py >= sh {
                break;
            }
            let row = surf.fg_row(py);
            for (dx, &bit) in row_bits.iter().enumerate() {
                let px = x0 + dx;
                if px < sw {
                    let (c, a) = row[px];
                    if a > 0 {
                        mask |= bit;
                        sr += c.r as u32;
                        sg += c.g as u32;
                        sb += c.b as u32;
                        n += 1;
                    }
                    if check_bg {
                        let (bc, ba) = surf.get_bg(px, py);
                        if ba > 0 {
                            br += bc.r as u32;
                            bg_sum += bc.g as u32;
                            bb += bc.b as u32;
                            nb += 1;
                        }
                    }
                }
            }
        }
        finish_braille(mask, sr, sg, sb, n, br, bg_sum, bb, nb, bg)
    }

    fn encode_cell_for_grid(
        &self,
        surf: &PixelSurface,
        grid_rows: usize,
        grid_cols: usize,
        cell_row: usize,
        cell_col: usize,
        bg: Rgb,
    ) -> OutputCell {
        if surf.width() <= grid_cols.saturating_mul(2) && surf.height() <= grid_rows.saturating_mul(4) {
            return self.encode_cell(surf, cell_row, cell_col, bg);
        }
        let (x0, y0, x1, y1) = self.cell_pixel_rect(
            surf.width(),
            surf.height(),
            grid_rows,
            grid_cols,
            cell_row,
            cell_col,
        );
        let w = (x1 - x0).max(1);
        let h = (y1 - y0).max(1);
        let mut mask = 0u8;
        let (mut sr, mut sg, mut sb, mut n) = (0u32, 0u32, 0u32, 0u32);
        let (mut br, mut bg_sum, mut bb, mut nb) = (0u32, 0u32, 0u32, 0u32);
        for (dy, row_bits) in BRAILLE_BITS.iter().enumerate() {
            let py0 = y0 + dy * h / 4;
            let py1 = (y0 + (dy + 1) * h / 4).max(py0 + 1).min(y1);
            for (dx, &bit) in row_bits.iter().enumerate() {
                let px0 = x0 + dx * w / 2;
                let px1 = (x0 + (dx + 1) * w / 2).max(px0 + 1).min(x1);
                let mut hit = false;
                for py in py0..py1 {
                    for px in px0..px1 {
                        let (c, a) = surf.get(px, py);
                        if a > 0 {
                            hit = true;
                            sr += c.r as u32;
                            sg += c.g as u32;
                            sb += c.b as u32;
                            n += 1;
                        }
                        let (bc, ba) = surf.get_bg(px, py);
                        if ba > 0 {
                            br += bc.r as u32;
                            bg_sum += bc.g as u32;
                            bb += bc.b as u32;
                            nb += 1;
                        }
                    }
                }
                if hit {
                    mask |= bit;
                }
            }
        }
        finish_braille(mask, sr, sg, sb, n, br, bg_sum, bb, nb, bg)
    }

    fn sample_explicit_bg_for_grid(
        &self,
        surf: &PixelSurface,
        grid_rows: usize,
        grid_cols: usize,
        cell_row: usize,
        cell_col: usize,
        _default_bg: Rgb,
    ) -> Option<Rgb> {
        if !surf.has_any_bg() {
            return None;
        }
        let (x0, y0, x1, y1) = self.cell_pixel_rect(
            surf.width(),
            surf.height(),
            grid_rows,
            grid_cols,
            cell_row,
            cell_col,
        );
        sample_bg_rect(surf, x0, y0, x1, y1)
    }
}

#[inline]
fn sample_bg_rect(surf: &PixelSurface, x0: usize, y0: usize, x1: usize, y1: usize) -> Option<Rgb> {
    let (mut br, mut bg_sum, mut bb, mut nb) = (0u32, 0u32, 0u32, 0u32);
    for py in y0..y1 {
        let row = surf.bg_row(py);
        for &(bc, ba) in &row[x0..x1] {
            if ba > 0 {
                br += bc.r as u32;
                bg_sum += bc.g as u32;
                bb += bc.b as u32;
                nb += 1;
            }
        }
    }
    (nb > 0).then(|| Rgb::new((br / nb) as u8, (bg_sum / nb) as u8, (bb / nb) as u8))
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn finish_braille(
    mask: u8,
    sr: u32,
    sg: u32,
    sb: u32,
    n: u32,
    br: u32,
    bg_sum: u32,
    bb: u32,
    nb: u32,
    bg: Rgb,
) -> OutputCell {
    let explicit_bg =
        (nb > 0).then(|| Rgb::new((br / nb) as u8, (bg_sum / nb) as u8, (bb / nb) as u8));
    let cell_bg = explicit_bg.unwrap_or(bg);
    if n == 0 {
        return OutputCell { ch: ' ', fg: cell_bg, bg: cell_bg, explicit_bg };
    }
    let fg = Rgb::new((sr / n) as u8, (sg / n) as u8, (sb / n) as u8);
    OutputCell {
        ch: char::from_u32(0x2800 + u32::from(mask)).unwrap_or(' '),
        fg,
        bg: cell_bg,
        explicit_bg,
    }
}

/// `1×2` half-block adapter proving effects remain intact without Braille.
/// Maps proportionally across the entire surface so Braille-sized scenes are never cropped.
pub struct HalfBlockAdapter;

impl OutputAdapter for HalfBlockAdapter {
    fn name(&self) -> &'static str { "halfblock-1x2" }
    fn subpixel_cols(&self) -> usize { 1 }
    fn subpixel_rows(&self) -> usize { 2 }

    fn encode_cell(&self, surf: &PixelSurface, cell_row: usize, cell_col: usize, bg: Rgb) -> OutputCell {
        let (tc, ta) = surf.get(cell_col, cell_row * 2);
        let (bc, ba) = surf.get(cell_col, cell_row * 2 + 1);
        let (tbg, tbga) = surf.get_bg(cell_col, cell_row * 2);
        let (bbg, bbga) = surf.get_bg(cell_col, cell_row * 2 + 1);
        let explicit_bg = match (tbga > 0, bbga > 0) {
            (false, false) => None,
            (true, false) => Some(tbg),
            (false, true) => Some(bbg),
            (true, true) => Some(Rgb::new(
                ((tbg.r as u16 + bbg.r as u16) / 2) as u8,
                ((tbg.g as u16 + bbg.g as u16) / 2) as u8,
                ((tbg.b as u16 + bbg.b as u16) / 2) as u8,
            )),
        };
        let base_bg = explicit_bg.unwrap_or(bg);
        match (ta > 0, ba > 0) {
            (false, false) => OutputCell { ch: ' ', fg: base_bg, bg: base_bg, explicit_bg },
            (true, false) => OutputCell { ch: '▀', fg: tc, bg: base_bg, explicit_bg },
            (false, true) => OutputCell { ch: '▄', fg: bc, bg: base_bg, explicit_bg },
            (true, true) => OutputCell { ch: '▀', fg: tc, bg: bc, explicit_bg },
        }
    }

    fn encode_cell_for_grid(
        &self,
        surf: &PixelSurface,
        grid_rows: usize,
        grid_cols: usize,
        cell_row: usize,
        cell_col: usize,
        bg: Rgb,
    ) -> OutputCell {
        if surf.width() == grid_cols && surf.height() == grid_rows * 2 {
            return self.encode_cell(surf, cell_row, cell_col, bg);
        }
        let (x0, y0, x1, y1) = self.cell_pixel_rect(
            surf.width(),
            surf.height(),
            grid_rows,
            grid_cols,
            cell_row,
            cell_col,
        );
        let ymid = ((y0 + y1) / 2).max(y0 + 1).min(y1);
        let (mut tr, mut tg, mut tb, mut tn) = (0u32, 0u32, 0u32, 0u32);
        let (mut bfr, mut bfg, mut bfb, mut bn) = (0u32, 0u32, 0u32, 0u32);
        let (mut br, mut bg_sum, mut bb, mut nb) = (0u32, 0u32, 0u32, 0u32);

        for py in y0..y1 {
            for px in x0..x1 {
                let (c, a) = surf.get(px, py);
                if a > 0 {
                    if py < ymid {
                        tr += c.r as u32;
                        tg += c.g as u32;
                        tb += c.b as u32;
                        tn += 1;
                    } else {
                        bfr += c.r as u32;
                        bfg += c.g as u32;
                        bfb += c.b as u32;
                        bn += 1;
                    }
                }
                let (bc, ba) = surf.get_bg(px, py);
                if ba > 0 {
                    br += bc.r as u32;
                    bg_sum += bc.g as u32;
                    bb += bc.b as u32;
                    nb += 1;
                }
            }
        }
        let explicit_bg =
            (nb > 0).then(|| Rgb::new((br / nb) as u8, (bg_sum / nb) as u8, (bb / nb) as u8));
        let base_bg = explicit_bg.unwrap_or(bg);
        match (tn > 0, bn > 0) {
            (false, false) => OutputCell { ch: ' ', fg: base_bg, bg: base_bg, explicit_bg },
            (true, false) => OutputCell {
                ch: '▀',
                fg: Rgb::new((tr / tn) as u8, (tg / tn) as u8, (tb / tn) as u8),
                bg: base_bg,
                explicit_bg,
            },
            (false, true) => OutputCell {
                ch: '▄',
                fg: Rgb::new((bfr / bn) as u8, (bfg / bn) as u8, (bfb / bn) as u8),
                bg: base_bg,
                explicit_bg,
            },
            (true, true) => OutputCell {
                ch: '▀',
                fg: Rgb::new((tr / tn) as u8, (tg / tn) as u8, (tb / tn) as u8),
                bg: Rgb::new((bfr / bn) as u8, (bfg / bn) as u8, (bfb / bn) as u8),
                explicit_bg,
            },
        }
    }

    fn sample_explicit_bg_for_grid(
        &self,
        surf: &PixelSurface,
        grid_rows: usize,
        grid_cols: usize,
        cell_row: usize,
        cell_col: usize,
        _default_bg: Rgb,
    ) -> Option<Rgb> {
        if !surf.has_any_bg() {
            return None;
        }
        let (x0, y0, x1, y1) = self.cell_pixel_rect(
            surf.width(),
            surf.height(),
            grid_rows,
            grid_cols,
            cell_row,
            cell_col,
        );
        sample_bg_rect(surf, x0, y0, x1, y1)
    }
}
