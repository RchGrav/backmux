//! Representation-independent output adapters: `2×4` Braille (`U+2800..U+28FF`)
//! and `1×2` half-block (`▀`), proving Layer 1 never depends on Braille.
use crate::pixel_art::PixelSurface;
use crate::vt::Rgb;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputCell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
}

pub trait OutputAdapter {
    fn name(&self) -> &'static str;
    fn subpixel_cols(&self) -> usize;
    fn subpixel_rows(&self) -> usize;
    fn encode_cell(&self, surf: &PixelSurface, cell_row: usize, cell_col: usize, bg: Rgb) -> OutputCell;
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

    fn encode_cell(&self, surf: &PixelSurface, cell_row: usize, cell_col: usize, bg: Rgb) -> OutputCell {
        let x0 = cell_col * 2;
        let y0 = cell_row * 4;
        let mut mask = 0u8;
        let (mut sr, mut sg, mut sb, mut n) = (0u32, 0u32, 0u32, 0u32);
        for (dy, row_bits) in BRAILLE_BITS.iter().enumerate() {
            for (dx, &bit) in row_bits.iter().enumerate() {
                let (c, a) = surf.get(x0 + dx, y0 + dy);
                if a > 0 {
                    mask |= bit;
                    sr += c.r as u32;
                    sg += c.g as u32;
                    sb += c.b as u32;
                    n += 1;
                }
            }
        }
        if n == 0 {
            return OutputCell { ch: ' ', fg: bg, bg };
        }
        let fg = Rgb::new((sr / n) as u8, (sg / n) as u8, (sb / n) as u8);
        OutputCell {
            ch: char::from_u32(0x2800 + u32::from(mask)).unwrap_or(' '),
            fg,
            bg,
        }
    }
}

/// `1×2` half-block adapter proving effects remain intact without Braille.
pub struct HalfBlockAdapter;

impl OutputAdapter for HalfBlockAdapter {
    fn name(&self) -> &'static str { "halfblock-1x2" }
    fn subpixel_cols(&self) -> usize { 1 }
    fn subpixel_rows(&self) -> usize { 2 }

    fn encode_cell(&self, surf: &PixelSurface, cell_row: usize, cell_col: usize, bg: Rgb) -> OutputCell {
        let (tc, ta) = surf.get(cell_col, cell_row * 2);
        let (bc, ba) = surf.get(cell_col, cell_row * 2 + 1);
        match (ta > 0, ba > 0) {
            (false, false) => OutputCell { ch: ' ', fg: bg, bg },
            (true, false) => OutputCell { ch: '▀', fg: tc, bg },
            (false, true) => OutputCell { ch: '▄', fg: bc, bg },
            (true, true) => OutputCell { ch: '▀', fg: tc, bg: bc },
        }
    }
}
