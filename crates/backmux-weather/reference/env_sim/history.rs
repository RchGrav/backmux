//! Local fluid, suspended ice and support history for same-geometry seeks.
use super::{AtmosphereState, EnvironmentSim, HydroStormState};
use crate::snow_ref::supports::LedgeCaps;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ice {
    pub x: usize,
    pub y: f32,
    pub vy: f32,
    pub mass: f32,
}

impl HydroStormState {
    pub(super) fn step_ice(&mut self, dt: f32, height: f32) {
        let width = self.glaze_ground.len();
        self.falling_ice.retain_mut(|ice| {
            ice.vy += 39.24 * dt;
            ice.y += ice.vy * dt;
            if ice.y < height {
                return true;
            }
            self.glaze_ground[ice.x.min(width - 1)] += ice.mass;
            false
        });
    }
}

impl EnvironmentSim {
    pub(super) fn release_ice(&mut self, mask: &[u8]) {
        let cols = usize::from(self.cols);
        if mask.len() != cols * usize::from(self.rows) {
            return;
        }
        for (x, ledges) in self.snow.ledges.cols.iter_mut().enumerate() {
            for l in ledges {
                let row = l.y_base / 4;
                let i = row * cols + x / 2;
                if mask.get(i).is_some_and(|&v| v != 0)
                    && mask.get(i.saturating_sub(cols)) == Some(&0)
                {
                    continue;
                }
                let mass = l.glaze + 0.5 * l.icicle;
                if mass > 0. {
                    self.hydro.falling_ice.push(Ice {
                        x,
                        y: l.y_base as f32,
                        vy: 0.,
                        mass,
                    });
                    l.glaze = 0.;
                    l.icicle = 0.;
                }
            }
        }
    }
    pub(super) fn encode_stock(&self) -> Option<String> {
        serde_json::to_string(&(
            1u8,
            self.cols,
            self.rows,
            self.bounds,
            &self.hydro,
            &self.snow.ledges,
            &self.last_occupancy,
            &self.atmos,
        ))
        .ok()
    }
    pub(super) fn restore_stock(&mut self, data: &str) -> bool {
        type Stock = (
            u8,
            u16,
            u16,
            fluitty_scene_api::PlayableBounds,
            HydroStormState,
            LedgeCaps,
            Vec<u8>,
            AtmosphereState,
        );
        let Ok((1, cols, rows, bounds, h, ledges, mask, atmos)) =
            serde_json::from_str::<Stock>(data)
        else {
            return false;
        };
        let width = usize::from(self.cols) * 2;
        if (cols, rows, bounds) != (self.cols, self.rows, self.bounds)
            || !h.layer.valid_for(width)
            || [
                &h.water_depth,
                &h.glaze_ground,
                &h.retained_beads,
                &h.damp_spots,
            ]
            .iter()
            .any(|v| v.len() != width || v.iter().any(|x| *x < 0.))
            || h.falling_ice
                .iter()
                .any(|ice| ice.x >= width || ice.mass <= 0.)
            || !(mask.is_empty() || mask.len() == usize::from(cols) * usize::from(rows))
            || !(ledges.cols.len() == width
                || (mask.is_empty() && ledges.cols.len() == width.max(8)))
            || ledges
                .cols
                .iter()
                .flatten()
                .any(|l| l.y_base >= usize::from(rows) * 4)
        {
            return false;
        }
        self.hydro = h;
        self.atmos = atmos;
        self.snow.ledges = ledges;
        self.last_occupancy = mask;
        self.snow
            .flow
            .sync_geometry(cols.into(), rows.into(), &self.last_occupancy);
        true
    }
}
