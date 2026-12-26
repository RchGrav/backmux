//! Shared `VtGrid`-sampling sub-cell Braille particle helpers for visual
//! text effects (Disintegrate & Reform, Gravity Collapse, Galaxy Vortex).
//!
//! Never mutates the canonical `VtGrid`: effects hide occupied cells solely
//! through `VisualOverlay::hidden_cells` while their sampled pixel shards travel.
use crate::compositor::VisualOverlay;
use crate::pixel_art::PixelSurface;
use crate::vt::{Rgb, VtGrid};

#[derive(Clone, Copy, Debug)]
pub struct GlyphParticle {
    pub x: f32,
    pub y: f32,
    pub home_x: f32,
    pub home_y: f32,
    pub vx: f32,
    pub vy: f32,
    pub row: usize,
    pub col: usize,
    pub orig_color: Rgb,
    pub cur_color: Rgb,
    pub phase: f32,
    pub active: bool,
}

/// Crisp deterministic `2×4` sub-cell stroke mask for any character so letters
/// shatter into recognizable pixel fragments rather than uniform squares.
pub fn char_sub_mask(ch: char) -> u8 {
    match ch {
        ' ' | '\0' => 0,
        '_' | '.' | ',' => 0b1100_0000,
        '-' | '─' | '═' => 0b0000_1100,
        '|' | '│' | '║' | 'l' | 'I' | 'i' => 0b0101_0101,
        '!' => 0b0100_0101,
        '/' => 0b0101_1010,
        '\\' => 0b1010_0101,
        'T' | '▀' => 0b0101_0011,
        '▄' => 0b1111_0000,
        '█' => 0b1111_1111,
        'H' | 'A' | 'M' | 'N' | 'W' | 'X' => 0b1111_1111,
        'O' | '0' | 'Q' | 'D' | 'U' => 0b1111_1011,
        'E' | 'F' | 'L' | 'C' => 0b1101_0111,
        _ => {
            let b = (ch as u32).wrapping_mul(2_654_435_761);
            let m = ((b >> 24) as u8) | 0b0101_0010;
            if m == 0 { 0b0110_0110 } else { m }
        }
    }
}

/// Sample occupied non-space cells from `vt` rows `row_start..row_end` into
/// sub-cell particles anchored at their exact `(home_x, home_y)` pixel coords.
pub fn sample_vt_cells(
    vt: &VtGrid,
    row_start: usize,
    row_end: usize,
    max_particles: usize,
) -> (Vec<GlyphParticle>, Vec<(usize, usize)>) {
    let mut out = Vec::new();
    let mut cells = Vec::new();
    let r_end = row_end.min(vt.rows());
    let cols = vt.cols();
    for r in row_start..r_end {
        for c in 0..cols {
            let Some(cell) = vt.get(r, c) else { continue };
            if cell.ch == ' ' || cell.ch == '\0' {
                continue;
            }
            let mask = char_sub_mask(cell.ch);
            if mask == 0 {
                continue;
            }
            cells.push((r, c));
            let base_x = (c * 2) as f32;
            let base_y = (r * 4) as f32;
            let mut added = false;
            for sy in 0..4usize {
                for sx in 0..2usize {
                    let bit = sy * 2 + sx;
                    if (mask & (1 << bit)) != 0 && out.len() < max_particles {
                        out.push(GlyphParticle {
                            x: base_x + sx as f32,
                            y: base_y + sy as f32,
                            home_x: base_x + sx as f32,
                            home_y: base_y + sy as f32,
                            vx: 0.0,
                            vy: 0.0,
                            row: r,
                            col: c,
                            orig_color: cell.fg,
                            cur_color: cell.fg,
                            phase: ((r * 31 + c * 17 + bit * 7) % 100) as f32 * 0.0628,
                            active: false,
                        });
                        added = true;
                    }
                }
            }
            if !added && out.len() < max_particles {
                out.push(GlyphParticle {
                    x: base_x,
                    y: base_y + 1.0,
                    home_x: base_x,
                    home_y: base_y + 1.0,
                    vx: 0.0,
                    vy: 0.0,
                    row: r,
                    col: c,
                    orig_color: cell.fg,
                    cur_color: cell.fg,
                    phase: 0.0,
                    active: false,
                });
            }
        }
    }
    (out, cells)
}

/// Clear previous frame pixels, plot current particles, and hide displaced cells.
pub fn rasterize_particles(
    particles: &[GlyphParticle],
    prev_px: &mut Vec<(usize, usize)>,
    surface: &mut PixelSurface,
    overlay: &mut VisualOverlay,
    hide_all: bool,
) {
    for (px, py) in prev_px.drain(..) {
        surface.set(px, py, Rgb::BLACK, 0);
    }
    let max_x = surface.width().saturating_sub(1) as isize;
    let max_y = surface.height().saturating_sub(1) as isize;
    let mut last_hidden = (usize::MAX, usize::MAX);
    for p in particles {
        if !p.active && !hide_all {
            continue;
        }
        let px = (p.x.round() as isize).clamp(0, max_x) as usize;
        let py = (p.y.round() as isize).clamp(0, max_y) as usize;
        surface.set(px, py, p.cur_color, 255);
        prev_px.push((px, py));
        let dist2 = (p.x - p.home_x).powi(2) + (p.y - p.home_y).powi(2);
        if (hide_all || dist2 > 0.25) && (p.row, p.col) != last_hidden {
            overlay.hidden_cells.push((p.row, p.col));
            last_hidden = (p.row, p.col);
        }
    }
}

#[inline]
pub fn lerp_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let ch = |u: u8, v: u8| -> u8 { (u as f32 + (v as f32 - u as f32) * t).round().clamp(0.0, 255.0) as u8 };
    Rgb::new(ch(a.r, b.r), ch(a.g, b.g), ch(a.b, b.b))
}
