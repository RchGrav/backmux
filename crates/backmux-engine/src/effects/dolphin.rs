//! Swimming pixel-art dolphin driven by `ArticulatedMesh` spine-wave deformation.
use super::Effect;
use crate::compositor::{EffectDeclaration, VisualOverlay};
use crate::pixel_art::{add_blank_margin, ArticulatedMesh, PixelSurface};
use crate::sim::EffectAuthoringContext;
use crate::vt::{Rgb, VtGrid};

pub struct DolphinEffect {
    sprite: PixelSurface,
    mesh: ArticulatedMesh,
    x: f32,
    y: f32,
    speed_x: f32,
    world_w: f32,
    prev_rect: Option<(usize, usize, usize, usize)>,
}

impl DolphinEffect {
    pub fn new(width_px: usize, height_px: usize) -> Self {
        let base = build_dolphin_sprite();
        let sprite = add_blank_margin(&base);
        Self {
            sprite,
            mesh: ArticulatedMesh::new(2.2, 1.35),
            x: width_px as f32 * 0.15,
            y: height_px as f32 * 0.34,
            speed_x: 16.0,
            world_w: width_px.max(1) as f32,
            prev_rect: None,
        }
    }

    pub fn position(&self) -> (f32, f32) {
        (self.x, self.y)
    }
}

fn build_dolphin_sprite() -> PixelSurface {
    const ART: &[&str] = &[
        "          ..        ",
        "         .###.      ",
        "   ...  .#####.     ",
        "  .####.########.   ",
        " .################. ",
        "###.##############.#",
        " ##.######..######  ",
        "     .####..##.     ",
        "       .##          ",
    ];
    let h = ART.len();
    let w = ART[0].len();
    let mut s = PixelSurface::new(w, h);
    for (y, row) in ART.iter().enumerate() {
        for (x, ch) in row.bytes().enumerate() {
            match ch {
                b'#' => {
                    let c = if y <= 3 {
                        Rgb::new(112, 188, 240)
                    } else {
                        Rgb::new(186, 224, 248)
                    };
                    s.set(x, y, c, 255);
                }
                b'.' => s.set(x, y, Rgb::new(72, 134, 198), 255),
                _ => {}
            }
        }
    }
    s
}

impl Effect for DolphinEffect {
    fn name(&self) -> &'static str { "dolphin" }

    fn declaration(&self) -> EffectDeclaration {
        EffectDeclaration::background_only()
    }

    fn tick(&mut self, ctx: &mut EffectAuthoringContext<'_>) -> bool {
        if ctx.dt_s <= 0.0 {
            return false;
        }
        let dt = ctx.dt_s.min(0.25);
        self.world_w = ctx.world.width_px;
        self.x += self.speed_x * dt;
        if self.x > self.world_w + 4.0 {
            self.x = -(self.sprite.width() as f32);
        }
        self.mesh.phase_rad = (self.mesh.phase_rad + dt * 5.2).rem_euclid(std::f32::consts::TAU);
        self.mesh.spine_tilt = (self.mesh.phase_rad * 0.5).sin() * 1.4;
        true
    }

    fn rasterize(&mut self, surface: &mut PixelSurface, _overlay: &mut VisualOverlay, _vt: &VtGrid) {
        if let Some((x0, y0, w, h)) = self.prev_rect.take() {
            for y in y0..(y0 + h).min(surface.height()) {
                for x in x0..(x0 + w).min(surface.width()) {
                    surface.set(x, y, Rgb::BLACK, 0);
                }
            }
        }
        self.mesh.rasterize(surface, &self.sprite, self.x, self.y);
        let pad = (self.mesh.amplitude_px.abs() + self.mesh.spine_tilt.abs()).ceil() as isize + 2;
        let rx0 = (self.x.floor() as isize).max(0) as usize;
        let ry0 = (self.y.floor() as isize - pad).max(0) as usize;
        let rw = self.sprite.width() + 2;
        let rh = self.sprite.height() + (pad * 2) as usize;
        self.prev_rect = Some((rx0, ry0, rw, rh));
    }

    fn active_objects(&self) -> usize { 1 }
    fn dormant_objects(&self) -> usize { 0 }
}
