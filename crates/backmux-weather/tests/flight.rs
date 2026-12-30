use backmux_weather::{package, EffectControls, EnvironmentReport};
use fluitty_core::EngineWorld;
use fluitty_scene_api::matter::{Action, MatterScene};
const TICK: u64 = 16_000_000;

#[test]
fn gull_misses_fish_in_updraft_recovers_and_returns() {
    let mut world = EngineWorld::new(Default::default());
    world.sync_source_glyphs(80, 30, &[]);
    let mut r = EnvironmentReport {
        rain_flux: 1.,
        precip_rate_scale: 5.,
        humidity: 1.,
        ambient_c: 8.,
        drainage: 2,
        ..Default::default()
    };
    world.apply_environment_report(&r);
    for _ in 0..1500 {
        world.step_ns(TICK);
        if world.stock().volume + world.stock().liquid_count as f64 >= 1650. {
            break;
        }
    }
    r.rain_flux = 0.;
    r.precip_rate_scale = 0.;
    world.apply_environment_report(&r);
    for _ in 0..200 {
        world.step_ns(TICK);
    }
    let mut scene = package(&r);
    for p in &mut scene.populations {
        p.count = u32::from(matches!(p.name.as_str(), "fish" | "gull"));
        p.jitter = [0.; 3];
    }
    scene.populations[0].position = [0.1, -0.75, 1.16];
    scene.populations[2].position = [-0.35, 0.4, 1.3];
    world.install_package(&scene).unwrap();
    let mut modes = Vec::new();
    let mut missed = false;
    let mut spinning = false;
    for i in 0..1200 {
        world.step_ns(TICK);
        let a = &world.agent_states(2).unwrap()[0];
        let fish = &world.agent_states(0).unwrap()[0];
        if modes.last() != Some(&a.mode) {
            eprintln!(
                "{i} {:?} {:?} mode={} spin={} prey {:?} {}",
                a.pos, a.vel, a.mode, a.spin, fish.pos, fish.live
            );
            modes.push(a.mode);
        }
        spinning |= a.mode == 5 && a.spin.abs() > 0.01;
        if spinning && a.mode == 2 {
            break;
        }
        if !missed && a.mode == 2 && a.vel[1] < -0.38 {
            assert_eq!(a.target, Some((0, 0)));
            assert!(a.pos[1] > fish.pos[1] + 0.1);
            world.execute(Action::Updraft(0, 80, 8));
            missed = true;
        }
    }
    assert!(missed && spinning);
    assert!(modes.windows(3).any(|w| w == [2, 5, 1]), "{modes:?}");
    assert_eq!(modes.last(), Some(&2));
}

#[test]
fn exported_scene_toggles_visible_inhabitants_without_removing_the_water() {
    use fluitty_scene_api::package::{ControlValue, EffectPackage};
    let r = EnvironmentReport {
        rain_flux: 1.,
        ambient_c: 10.,
        humidity: 1.,
        drainage: 2,
        precip_rate_scale: 2.,
        ..Default::default()
    };
    let wire = serde_json::to_vec(&package(&r)).unwrap();
    let data: EffectPackage = serde_json::from_slice(&wire).unwrap();
    let mut w = EngineWorld::new(Default::default());
    w.sync_source_glyphs(80, 30, &[]);
    w.install_package(&data).unwrap();
    for _ in 0..600 {
        w.step_ns(TICK);
        if w.agent_states(0).unwrap().iter().any(|fish| fish.live) {
            break;
        }
    }
    assert!(w.agent_states(0).unwrap().iter().any(|fish| fish.live));
    let volume = w.stock().volume;
    assert!(volume > 0.);
    let pixels = |w: &EngineWorld| {
        let mut samples = Vec::new();
        let start = w.collect_active_projected(None, &mut samples, |x, y| {
            ((x * 8.) as u32, (y * 16.) as u32)
        });
        samples.split_off(start)
    };
    let before = pixels(&w);
    assert!(!before.is_empty());
    w.set_control("inhabitants", ControlValue::Bool(false))
        .unwrap();
    assert!(pixels(&w).is_empty());
    assert_eq!(w.stock().volume, volume);
    w.set_control("inhabitants", ControlValue::Bool(true))
        .unwrap();
    assert_eq!(pixels(&w), before);
    w.trigger_control("lightning").unwrap();
    assert!(w.environment_stock().active_lightning_segments > 0);
}

#[test]
fn a_gull_folds_both_wings_on_text_and_launches_when_the_line_disappears() {
    use fluitty_core::SourceGlyphSeed;
    let mut world = EngineWorld::new(Default::default());
    let line: Vec<_> = (34..46)
        .map(|x| SourceGlyphSeed::from_char(1, 1, 12, x, '=', [255; 3], true))
        .collect();
    world.sync_source_glyphs(80, 30, &line);
    let mut scene = package(&EnvironmentReport::default());
    for p in &mut scene.populations {
        p.count = u32::from(p.name == "gull");
    }
    let gull = &mut scene.populations[2];
    gull.position = [0., 0.23, 1.];
    gull.velocity = [0.01, -0.06, 0.];
    gull.jitter = [0.; 3];
    let part = |name: &str| {
        scene.populations[2]
            .parts
            .iter()
            .position(|p| p.name == name)
            .unwrap()
    };
    world.install_package(&scene).unwrap();
    for _ in 0..32 {
        world.step_ns(TICK);
    }
    let a = &world.agent_states(2).unwrap()[0];
    assert_eq!(a.mode, 3);
    for (name, angle) in [
        ("near-wing", 0.41),
        ("near-wrist", -0.32),
        ("far-wing", 2.12),
        ("far-wrist", 0.44),
    ] {
        assert_eq!(a.angles[part(name)], angle);
        assert_eq!(a.rates[part(name)], 0.);
    }
    let height = a.pos[1];
    world.sync_source_glyphs(80, 30, &[]);
    for _ in 0..15 {
        world.step_ns(TICK);
    }
    let a = &world.agent_states(2).unwrap()[0];
    assert_eq!(a.mode, 1);
    assert!(a.pos[1] > height && a.vel[1] > 0.);
    assert_ne!(a.rates[part("near-wrist")], 0.);
}
