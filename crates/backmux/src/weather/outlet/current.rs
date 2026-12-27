//! Flow outside the visible throat. The outlet moves water from the
//! connected floor basin and swimmers sample its local circulation.
use super::{DrainSite, Pool, FULL};

#[derive(Default, Clone, Copy)]
pub(in crate::weather) struct Current {
    pub(in crate::weather) vx: f32,
    pub(in crate::weather) vy: f32,
    pub(in crate::weather) grip: f32,
}

impl Pool {
    pub(in crate::weather) fn current(&self, x: f32, y: f32) -> Current {
        let v = self.vortex;
        if !self.draining || v.axis == 0 || v.head < 8. || v.circulation < 0.05 {
            return Current::default();
        }
        let radius = 12. + v.reach as f32;
        let dx = (x - v.axis as f32) / radius;
        let depth = self.h as f32 * FULL - y;
        if dx.abs() > 2. || depth > v.head + 4. {
            return Current::default();
        }
        let dy = (0.52 * v.head - depth) / (0.48 * v.head).clamp(6., radius);
        let r2 = dx * dx + dy * dy;
        let spin = (v.circulation / 2.8).min(1.) * ((v.head - 8.) / 20.).clamp(0., 1.);
        let grip = spin * (1. - 0.25 * r2).max(0.).powi(2);
        Current {
            vx: (-2.4 * dx - 2.9 * dy) * grip,
            vy: (2.9 * dx - 1.6 * dy + 0.42) * grip,
            grip,
        }
    }

    // The seven-cell throat cannot scale with terminal width. Account
    // for its lateral inflow by lowering the connected free surface,
    // stopping at solid floor boundaries and leaving perched pools alone.
    pub(super) fn lateral_discharge(&mut self, solid: &[u8], site: DrainSite, opening: f32) -> f32 {
        let floor = site.floor_y * self.w;
        let left = site.left_col * 2;
        let right = left + site.width_cols * 2;
        let mut total = 0_f64;
        let scale = (self.w as f32 / 380.).min(1.5) * opening;
        for side in [false, true] {
            let length = if side { self.w - right } else { left };
            for distance in 0..length {
                let x = if side {
                    right + distance
                } else {
                    left - 1 - distance
                };
                if solid[(floor + x) / 2] != 0
                    || (site.floor_y + 1 < self.h && solid[(floor + self.w + x) / 2] != 2)
                {
                    break;
                }
                let (head, top) = self.column_at(solid, site.floor_y, x);
                if head <= 0. {
                    continue;
                }
                let rate = (0.022 + 0.009 * head.sqrt()) * scale;
                total -= f64::from(self.apply_column_delta(solid, x, top, -rate.min(head)));
            }
        }
        total as f32
    }
}
