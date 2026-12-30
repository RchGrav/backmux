//! Standalone and console entry points share one package and one set of units.
use crate::{art, forcing, shore, sky, swimmers, EnvironmentReport, SnowSeverity};
use fluitty_scene_api::{matter::Action, package::*, rig::AgentPopulation};

pub fn preset(name: &str) -> Option<EnvironmentReport> {
    let mut r = EnvironmentReport {
        ambient_c: -2.,
        ..Default::default()
    };
    match name {
        "clear" => r.precip_rate_scale = 0.,
        "flurries" => r.snow_severity = SnowSeverity::Light,
        "snow" => r.snow_severity = SnowSeverity::Ordinary,
        "heavy-snow" => r.snow_severity = SnowSeverity::Heavy,
        "blizzard" => {
            r.snow_severity = SnowSeverity::Blizzard;
            r.wind_x = 0.85;
            r.gustiness = 1.;
        }
        "rain" => {
            r.rain_flux = 0.8;
            r.ambient_c = 5.;
            r.cloud_cover = 0.7;
        }
        "thaw" => r.ambient_c = 8.,
        "thunderstorm" => {
            r.rain_flux = 1.;
            r.thunder_intensity = 1.;
            r.cloud_cover = 1.;
            r.gustiness = 1.4;
            r.ambient_c = 14.;
        }
        _ => return None,
    }
    Some(r)
}

/// Keep the population order stable. Target indices are package-relative.
fn wildlife(out: &mut EffectPackage) {
    let mut add = |name: &str, count, width, configure: fn(&mut AgentPopulation)| {
        let mut p = AgentPopulation {
            name: name.to_owned(),
            seed: 0xbac0_2026 + out.populations.len() as u64,
            count,
            neighbors: 3,
            parts: art::rig(name, width, &mut out.assets),
            ..Default::default()
        };
        configure(&mut p);
        out.populations.push(p);
    };
    add("fish", 7, 0.19, swimmers::fish);
    add("dolphin", 1, 0.49, swimmers::dolphin);
    add("gull", 2, 0.44, sky::gull);
    add("swallow", 3, 0.36, sky::swallow);
    add("mallard", 2, 0.41, shore::mallard);
    add("octopus", 1, 0.51, shore::octopus);
    add("aircraft", 1, 0.64, sky::aircraft);
}

pub fn package(r: &EnvironmentReport) -> EffectPackage {
    use ControlValue::{Bool, Int, Scalar, Trigger};
    use DriveField::*;
    let mut out = EffectPackage::default();
    wildlife(&mut out);
    let Action::Drive(d) = forcing(r) else {
        unreachable!()
    };
    for (name, field, value) in [
        ("rate", Rate, Scalar(d.rate.into())),
        ("density", Population, Scalar(d.population.into())),
        ("fall_speed", Velocity, Scalar(d.velocity.into())),
        ("growth", Growth, Scalar(d.growth.into())),
        ("rain", Liquid, Scalar(d.liquid.into())),
        ("celsius", Temperature, Scalar(d.temperature.into())),
        ("wind", Wind, Scalar(d.wind.into())),
        ("light", Light, Scalar(d.light.into())),
        ("evaporation", Evaporation, Scalar(d.evaporation)),
        ("water_flow", Flow, Int(d.water_flow.into())),
        ("drainage", Drainage, Int(d.drainage.into())),
        ("drain_open", Outlet, Bool(d.outlet)),
        ("gustiness", Turbulence, Scalar(d.forcing.turbulence.into())),
        ("cloud_cover", Occlusion, Scalar(d.forcing.canopy.into())),
        (
            "irradiance",
            Irradiance,
            Scalar(d.forcing.insolation.into()),
        ),
        ("flash_hz", FlashHz, Scalar(d.flash_hz.into())),
    ] {
        out.controls.insert(
            name.into(),
            ControlSpec {
                initial: value,
                bindings: vec![Binding::Drive(field)],
            },
        );
    }
    out.controls.insert(
        "inhabitants".into(),
        ControlSpec {
            initial: Bool(r.inhabitants),
            bindings: (0..out.populations.len()).map(Binding::Enabled).collect(),
        },
    );
    out.controls.insert(
        "lightning".into(),
        ControlSpec {
            initial: Trigger,
            bindings: vec![Binding::Fire(Box::new(PackageAction::Matter(
                Action::Flash,
            )))],
        },
    );
    out.startup.push(PackageAction::Matter(Action::Drive(d)));
    out
}
