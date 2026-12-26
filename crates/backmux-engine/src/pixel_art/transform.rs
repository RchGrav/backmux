//! Inverse-mapped hole-free rotation, blank-margin framing for color art,
//! and procedural rotating snowball rasterizer.
use super::surface::PixelSurface;
use crate::vt::Rgb;

/// Surround a colored pixel sprite with a 1-pixel transparent blank margin
/// so adjacent terminal cell color boundaries remain crisp and legible.
pub fn add_blank_margin(src: &PixelSurface) -> PixelSurface {
    let mut dst = PixelSurface::new(src.width() + 2, src.height() + 2);
    for y in 0..src.height() {
        for x in 0..src.width() {
            let (c, a) = src.get(x, y);
            if a > 0 {
                dst.set(x + 1, y + 1, c, a);
            }
        }
    }
    dst
}

/// Blit `src` rotated by `angle_rad` around its center onto `dst` centered at
/// `(cx, cy)` using inverse pixel mapping so solid sprites never show holes.
pub fn blit_inverse_rotated(
    dst: &mut PixelSurface,
    src: &PixelSurface,
    cx: f32,
    cy: f32,
    angle_rad: f32,
    scale: f32,
) {
    let s = scale.max(0.05);
    let sw = src.width() as f32;
    let sh = src.height() as f32;
    let half_diag = ((sw * sw + sh * sh).sqrt() * 0.5 * s).ceil() as isize + 1;
    let (sin_a, cos_a) = angle_rad.sin_cos();
    let inv_s = 1.0 / s;

    let x0 = (cx.floor() as isize - half_diag).max(0);
    let y0 = (cy.floor() as isize - half_diag).max(0);
    let x1 = (cx.ceil() as isize + half_diag).min(dst.width() as isize - 1);
    let y1 = (cy.ceil() as isize + half_diag).min(dst.height() as isize - 1);

    for dy in y0..=y1 {
        for dx in x0..=x1 {
            let rx = (dx as f32 + 0.5 - cx) * inv_s;
            let ry = (dy as f32 + 0.5 - cy) * inv_s;
            let sx = cos_a * rx + sin_a * ry + sw * 0.5;
            let sy = -sin_a * rx + cos_a * ry + sh * 0.5;
            if sx >= 0.0 && sy >= 0.0 && sx < sw && sy < sh {
                let (c, a) = src.get(sx as usize, sy as usize);
                if a > 0 {
                    dst.set(dx as usize, dy as usize, c, a);
                }
            }
        }
    }
}

/// Procedural rotating snowball: circle rasterized directly with a rotating
/// surface seam and simple Lambertian shading (zero sprite-rotation RAM).
pub fn render_procedural_snowball(
    dst: &mut PixelSurface,
    cx: f32,
    cy: f32,
    radius: f32,
    angle_rad: f32,
) {
    let r = radius.max(1.0);
    let r2 = r * r;
    let (sa, ca) = angle_rad.sin_cos();
    let x0 = (cx - r - 1.0).floor().max(0.0) as usize;
    let y0 = (cy - r - 1.0).floor().max(0.0) as usize;
    let x1 = (cx + r + 1.0).ceil().min(dst.width() as f32 - 1.0) as usize;
    let y1 = (cy + r + 1.0).ceil().min(dst.height() as f32 - 1.0) as usize;

    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let d2 = dx * dx + dy * dy;
            if d2 > r2 {
                continue;
            }
            let nz = (1.0 - d2 / r2).max(0.0).sqrt();
            let nx = dx / r;
            let ny = dy / r;
            // Rotating stripe/dimple pattern in snowball local coordinates.
            let lx = ca * nx + sa * nz;
            let band = ((lx * 4.5).sin() * 0.5 + 0.5) * 0.25;
            let shade = (0.45 + 0.55 * (nx * -0.4 + ny * -0.5 + nz * 0.76).max(0.0) - band)
                .clamp(0.25, 1.0);
            let b = (242.0 * shade) as u8;
            let g = (234.0 * shade) as u8;
            let rr = (218.0 * shade) as u8;
            dst.set(x, y, Rgb::new(rr, g, b), 255);
        }
    }
}
