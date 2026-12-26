//! Articulated 2D spine-wave mesh deformation for flexible sprites (e.g. swimming dolphin).
use super::surface::PixelSurface;

/// Deforms a sprite vertically along its normalized horizontal axis using a
/// smooth spine wave + optional tilt, suitable for swimming/waving animations.
#[derive(Clone, Debug)]
pub struct ArticulatedMesh {
    pub amplitude_px: f32,
    pub wavelength: f32,
    pub phase_rad: f32,
    pub spine_tilt: f32,
}

impl ArticulatedMesh {
    pub fn new(amplitude_px: f32, wavelength: f32) -> Self {
        Self {
            amplitude_px,
            wavelength: wavelength.max(0.2),
            phase_rad: 0.0,
            spine_tilt: 0.0,
        }
    }

    pub fn offset_y_at(&self, u: f32) -> f32 {
        // Stronger undulation toward tail (u -> 0.0), steadier near nose (u -> 1.0).
        let tail_weight = 1.0 - 0.55 * u.clamp(0.0, 1.0);
        let wave = (u * self.wavelength * std::f32::consts::TAU + self.phase_rad).sin();
        wave * self.amplitude_px * tail_weight + (u - 0.5) * self.spine_tilt
    }

    pub fn rasterize(&self, dst: &mut PixelSurface, sprite: &PixelSurface, origin_x: f32, origin_y: f32) {
        let sw = sprite.width().max(1);
        let sh = sprite.height().max(1);
        let pad_y = (self.amplitude_px.abs() + self.spine_tilt.abs()).ceil() as isize + 1;
        let x0 = origin_x.floor() as isize;
        let y0 = origin_y.floor() as isize - pad_y;
        let x1 = x0 + sw as isize - 1;
        let y1 = origin_y.floor() as isize + sh as isize + pad_y;

        for dy in y0.max(0)..=y1.min(dst.height() as isize - 1) {
            for dx in x0.max(0)..=x1.min(dst.width() as isize - 1) {
                let sx = (dx - x0) as usize;
                let u = sx as f32 / (sw.max(2) - 1) as f32;
                let shift = self.offset_y_at(u);
                let sy = (dy as f32 - origin_y) - shift;
                if sy >= 0.0 && sy < sh as f32 {
                    let (c, a) = sprite.get(sx, sy as usize);
                    if a > 0 {
                        dst.set(dx as usize, dy as usize, c, a);
                    }
                }
            }
        }
    }
}
