//! Package vocabulary and art are translated to public material operations.
use crate::{
    recipes::SNOW_V1, EnvImpulse, EnvironmentCheckpoint, EnvironmentReport,
    EnvironmentStockSnapshot,
};
use fluitty_scene_api::matter::{Action, Drive, MatterScene, Part};

use fluitty_scene_api::matter::Mark;
fn part(mass: f32, color: [u8; 3]) -> Part {
    Part {
        mass,
        color,
        art: vec![],
        radius: None,
    }
}
fn figure() -> Vec<Part> {
    let mut parts: Vec<_> = SNOW_V1
        .tier_mass
        .into_iter()
        .map(|m| part(m as f32, [244, 248, 255]))
        .collect();
    for sign in [-1, 1] {
        for x in 4..=13 {
            for y in 0..2 {
                parts[1].art.push(Mark {
                    dx: x * sign,
                    dy: -(x / 2) + y,
                    color: [188, 126, 62],
                    alpha: 255,
                });
            }
        }
        for y in [-2, -1] {
            parts[2].art.push(Mark {
                dx: sign,
                dy: y,
                color: [0; 3],
                alpha: 0,
            });
        }
    }
    for dx in -4..=4 {
        for dy in 4..=5 {
            parts[2].art.push(Mark {
                dx,
                dy,
                color: [238, 35, 31],
                alpha: 255,
            });
        }
    }
    for dx in 1..=4 {
        for dy in -1..=0 {
            parts[2].art.push(Mark {
                dx,
                dy,
                color: [255, 132, 36],
                alpha: 255,
            });
        }
    }
    parts
}
pub fn forcing(report: &EnvironmentReport) -> Action {
    let (a, v, s, g, b) = report.snow_severity.coeffs();
    let mix = report.mixed_rain_snow.clamp(0., 1.);
    let (density, growth) = if report.dusting {
        (0.25, 0.15)
    } else {
        (a as f32, g as f32)
    };
    let solid = if mix >= 0.99 { 0. } else { 1. - mix };
    Action::Drive(Drive {
        motion: Some(fluitty_scene_api::matter::Motion {
            descent: [15., 20.],
            liquid_speed: 260.,
            bias_gain: 30.,
            wind_gain: [0.6, 1.],
            gust_amplitude: 24. * report.wind_x * report.wind_x.abs(),
            gust_frequency: 1. / 2.3,
            sway_amplitude: [7., 12.],
            sway_frequency: [0.3, 0.28],
            response: [3.5, 2.5],
            distribution: 1.6,
            inlet_height: 10.,
            wrap_x: true,
        }),
        material: 1,
        rate: report.precip_rate_scale.clamp(0., 5.),
        population: density * solid,
        velocity: v as f32,
        size: s as f32,
        growth: growth * solid,
        bias: b as f32,
        wind: report.wind_x * report.wind_x.abs() * 62.,
        liquid: report.rain_flux.max(mix),
        temperature: report.ambient_c,
        light: report
            .sunlight_override
            .unwrap_or(
                report
                    .daylight
                    .max(0.13 * (std::f32::consts::PI * report.lunar_phase).sin().abs()),
            )
            .clamp(0., 1.),
        forcing: Box::new(fluitty_scene_api::matter::FieldSettings {
            render_plan: Some(Box::new(crate::material_view())),
            canopy: report
                .cloud_cover
                .max(report.thunder_intensity)
                .clamp(0., 1.),
            insolation: report.sunlight_override.unwrap_or(0.).clamp(0., 1.)
                * (1. - report.shaded_fraction.clamp(0., 1.)),
            turbulence: report.gustiness.clamp(0., 2.),
            aloft: report
                .upper_wind_x
                .unwrap_or(report.wind_x)
                .clamp(-1.5, 1.5)
                * 62.,
        }),
        water_flow: report.water_flow,
        drainage: report.drainage,
        flash: report.lightning_strike_seq,
        flash_hz: if report.lightning_strike_seq == 0 {
            report.thunder_intensity.clamp(0., 1.) * 0.5
        } else {
            0.
        },
        surface_flow: true,
        // Free surface loss in volume units per wet cell per second.
        evaporation: 0.15
            * (1. + f64::from(report.ambient_c.max(0.)))
            * f64::from((1. - report.humidity.clamp(0., 1.)) * 2.2 + report.wind_x.abs() * 0.2),
        condense: report.freezing_rain_mix > 0.,
        outlet: report.drain_open,
        area_per_sample: SNOW_V1.area_per_flake as f32,
        capacity: SNOW_V1.max_flakes,
        tint: [232, 242, 255],
        strata: Some(Box::new([
            [244, 249, 255],
            [194, 212, 234],
            [244, 248, 255],
            [210, 222, 238],
            [168, 184, 206],
        ])),
        liquid_tint: [92, 167, 254],
        flash_tint: [246, 248, 255],
        cap_limit: 5.,
        cap_step: 0.45,
        pass_fraction: 0.38,
        erosion_per_degree: 0.65,
        radiant_gain: 0.4,
        profile_depth: 38.,
        body_erosion: Some(2.6),
        pulse_duration: Some(0.85),
        stack_tiers: 3,
        source: serde_json::to_string(report).unwrap_or_default(),
    })
}
pub trait EffectControls: MatterScene {
    fn apply_environment_report(&mut self, r: &EnvironmentReport) {
        self.execute(forcing(r));
    }
    fn environment_report(&self) -> EnvironmentReport {
        self.drive()
            .and_then(|d| serde_json::from_str(&d.source).ok())
            .unwrap_or_default()
    }
    fn precip_rate_scale(&self) -> f32 {
        self.drive().map_or(1., |d| d.rate)
    }
    fn set_precip_rate_scale(&mut self, scale: f32) {
        let r = EnvironmentReport {
            precip_rate_scale: scale.clamp(0., 5.),
            ..self.environment_report()
        };
        self.apply_environment_report(&r);
    }
    fn trigger_drain(&mut self) {
        let mut r = self.environment_report();
        r.drain_open = true;
        self.apply_environment_report(&r);
    }
    fn spawn_snowman(&mut self, fraction: f32) -> u32 {
        self.execute(Action::Assemble {
            material: 1,
            at: [self.extent()[0] * fraction.clamp(0.05, 0.95), 0.],
            speed: [0.; 2],
            parts: figure(),
        }) as u32
    }
    fn throw_snowball(&mut self, col: f32, row: f32, vx: f32, vy: f32, mass: f32) -> u32 {
        self.execute(Action::Assemble {
            material: 1,
            at: [col * 8., self.extent()[1] - row * 16.],
            speed: [vx * 8., -vy * 16.],
            parts: vec![part(mass, [244, 248, 255])],
        }) as u32
    }
    fn snowball_count(&self) -> usize {
        self.stock_for_bodies(Some(1)).bodies
    }
    fn snowman_count(&self) -> usize {
        self.stock_for_bodies(Some(1)).stacks
    }
    fn environment_stock(&self) -> EnvironmentStockSnapshot {
        let s = self.stock_for_bodies(Some(1));
        EnvironmentStockSnapshot {
            airborne_flakes: s.count,
            airborne_raindrops: s.liquid_count,
            drift_mass: s.mass,
            ledge_cap_mass: s.caps,
            glaze_ice_mass: s.solid,
            surface_water_volume: s.volume,
            snowball_count: s.bodies,
            snowman_count: s.stacks,
            snowball_mass: s.body_mass,
            active_lightning_segments: s.flashes,
            cloud_to_cloud_sheet: s.lateral,
            wake_count: s.wakes,
            updraft_energy: s.flow,
            ..Default::default()
        }
    }
    fn checkpoint_environment(&self) -> EnvironmentCheckpoint {
        let s = self.stock_for_bodies(Some(1));
        EnvironmentCheckpoint {
            report: self.environment_report(),
            sim_time_s: s.time,
            snow_exposure_s: s.exposure,
            drift_fill: s.fill,
            water_total: s.volume,
            patch_ledger: self.environment_stock().patch_ledger,
            glaze_avg: 0.,
            local_stock: self.snapshot(),
        }
    }
    fn restore_environment(&mut self, cp: &EnvironmentCheckpoint) {
        if let Some(s) = &cp.local_stock {
            self.execute(Action::Restore(s.clone()));
        } else {
            self.apply_environment_report(&cp.report);
        }
    }
    fn apply_env_impulse(&mut self, impulse: EnvImpulse) {
        self.execute(match impulse {
            EnvImpulse::ScrollUpdraft {
                col_start,
                col_end,
                lines_up,
                ..
            } => Action::Updraft(col_start, col_end, lines_up),
            EnvImpulse::RadialAir {
                col, row, vx, vy, ..
            } => Action::Gust([col * 8., row * 16.], [vx, vy]),
            EnvImpulse::LightningStrike {
                sheet_cloud_to_cloud,
            } => {
                sheet_cloud_to_cloud.map_or(Action::Flash, |lateral| Action::Discharge { lateral })
            }
        });
    }
}
impl<T: MatterScene> EffectControls for T {}
