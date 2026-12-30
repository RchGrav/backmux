use backmux_weather::{EffectControls, EnvironmentReport, SnowSeverity};
use fluitty_core::{EngineWorld, SourceGlyphSeed};
use fluitty_scene_api::BoundaryCutPhase;
#[test]
fn runoff_reaches_surface_and_resumes_through_drain() {
    use fluitty_scene_api::matter::MatterScene;
    let mut w = EngineWorld::new(Default::default());
    let glyphs: Vec<_> = (2..38)
        .map(|x| SourceGlyphSeed::from_char(1, 1, 5, x, 'A', [255; 3], true))
        .collect();
    w.sync_source_glyphs(40, 16, &glyphs);
    let mut r = EnvironmentReport {
        ambient_c: -1.5,
        snow_severity: SnowSeverity::Blizzard,
        precip_rate_scale: 2.,
        inhabitants: false,
        drainage: 2,
        humidity: 1.,
        cloud_cover: 0.,
        gustiness: 0.,
        ..Default::default()
    };
    w.apply_environment_report(&r);
    for _ in 0..400 {
        w.step_ns(16_000_000);
    }
    r.precip_rate_scale = 0.;
    w.apply_environment_report(&r);
    for _ in 0..1400 {
        w.step_ns(16_000_000);
    }
    println!(
        "cold caps={} falling={} airborne={}",
        w.material_state().caps.len(),
        w.material_state().phase.falling.len(),
        w.pool().total_particles()
    );
    assert_eq!(w.material_state().caps.len(), 36);
    assert_eq!(w.pool().total_particles(), 0);
    r.ambient_c = 10.;
    w.apply_environment_report(&r);
    for _ in 0..800 {
        w.step_ns(16_000_000);
    }
    let m = w.material_state();
    let f = m.film.as_ref().unwrap();
    let volume: f64 = f.wet().map(|i| f.depth(i)).sum();
    let mut tints = vec![];
    w.collect_cell_bg_tints(&mut tints);

    assert!(m.caps.is_empty() && m.phase.falling.is_empty());
    assert_eq!(volume, 0.);
    // Meltwater has left the thin film and entered the pooled layer.
    let pool = w.stock().volume;
    assert!(pool > 0.);
    assert!(tints.iter().any(|t| t.row >= 12 && t.rgb[2] > t.rgb[0]));
    assert!(w.ledger().verify_closure());
    let cp = w.capture_checkpoint(2600, BoundaryCutPhase::PostBoundaryInput, vec![]);
    let mut restored = EngineWorld::new(Default::default());
    restored.sync_source_glyphs(40, 16, &glyphs);
    restored.restore_checkpoint(&cp).unwrap();
    assert_eq!(w.simulation_digest(), restored.simulation_digest());
    w.trigger_drain();
    restored.trigger_drain();
    for _ in 0..600 {
        w.step_ns(16_000_000);
        restored.step_ns(16_000_000);
    }
    assert_eq!(w.simulation_digest(), restored.simulation_digest());
    assert!(w.ledger().verify_closure());
    let remaining = w.stock().volume;
    eprintln!("36 thawed caps, pool {pool} -> {remaining} after drain");
    assert!(remaining < pool);
    let mut after = vec![];
    w.collect_cell_bg_tints(&mut after);
    assert!(
        after.len() < tints.len(),
        "{} -> {}",
        tints.len(),
        after.len()
    );
}

#[test]
fn disconnected_material_graph_suppresses_output_without_removing_stock() {
    use fluitty_scene_api::matter::{Action, MatterScene};
    let mut w = EngineWorld::new(Default::default());
    w.set_viewport(40, 16);
    let r = EnvironmentReport {
        ambient_c: 10.,
        rain_flux: 1.,
        humidity: 1.,
        drainage: 2,
        precip_rate_scale: 2.,
        ..Default::default()
    };
    w.apply_environment_report(&r);
    for _ in 0..500 {
        w.step_ns(16_000_000);
    }
    let mut tints = vec![];
    let mut dots = vec![];
    w.collect_cell_bg_tints(&mut tints);
    w.collect_active_samples(None, &mut dots);
    assert!(!dots.is_empty() && !tints.is_empty());
    let stock = w.stock();
    let mut d = w.drive().unwrap().clone();
    d.forcing.render_plan.as_mut().unwrap().bindings.clear();
    w.execute(Action::Drive(d));
    w.collect_cell_bg_tints(&mut tints);
    w.collect_active_samples(None, &mut dots);
    assert!(tints.is_empty() && dots.is_empty());
    assert_eq!(w.stock().volume, stock.volume);
    assert_eq!(w.stock().liquid_count, stock.liquid_count);
    w.apply_environment_report(&r);
    w.collect_cell_bg_tints(&mut tints);
    assert!(!tints.is_empty());
    assert!(w.ledger().verify_closure());
}

// The migration oracle checks exact palette values on the original
// trajectory fixture. Production uses articulated populations, verified
// separately by distances.rs and flight.rs.
#[cfg(feature = "lab-fixtures")]
#[path = "support/legacy_paths.rs"]
mod legacy_paths;

#[cfg(feature = "lab-fixtures")]
#[test]
fn depth_resolves_lights_and_toggle_retires_paths_without_drying_the_basin() {
    use fluitty_scene_api::matter::MatterScene;
    let mut w = EngineWorld::new(Default::default());
    w.set_viewport(56, 19);
    let mut r = EnvironmentReport {
        ambient_c: 10.,
        rain_flux: 1.,
        humidity: 1.,
        drainage: 2,
        precip_rate_scale: 2.,
        inhabitants: true,
        ..Default::default()
    };
    use fluitty_scene_api::{matter::Action, ParamValue};
    let Action::Drive(mut drive) = backmux_weather::forcing(&r) else {
        unreachable!()
    };
    let sprites = drive
        .forcing
        .render_plan
        .as_mut()
        .unwrap()
        .nodes
        .iter_mut()
        .find(|n| n.label == "sprites")
        .unwrap();
    sprites.params.insert(
        "paths".into(),
        ParamValue::Text(serde_json::to_string(&legacy_paths::tracks()).unwrap()),
    );
    w.execute(Action::Drive(drive));
    let mut dots = vec![];
    let lights = [[255, 54, 44], [60, 255, 112]];
    for _ in 0..250 {
        w.step_ns(16_000_000);
    }
    w.collect_active_samples(None, &mut dots);
    assert!(!dots.iter().any(|p| lights.contains(&p.rgb)));
    let mut saw_underwater = false;
    for i in 250..1344 {
        w.step_ns(16_000_000);
        if i % 20 == 0 {
            w.collect_active_samples(None, &mut dots);
            saw_underwater |= dots.iter().any(|p| {
                [
                    [255, 167, 52],
                    [109, 246, 187],
                    [255, 112, 95],
                    [204, 135, 255],
                ]
                .contains(&p.rgb)
            });
        }
    }
    assert!(saw_underwater);
    w.collect_active_samples(None, &mut dots);
    for rgb in lights {
        assert!(dots.iter().any(|p| p.rgb == rgb));
    }
    let before = w.stock().volume;
    assert!(before > 0.);
    r.inhabitants = false;
    w.apply_environment_report(&r);
    w.collect_active_samples(None, &mut dots);
    assert!(!dots.iter().any(|p| lights.contains(&p.rgb)));
    assert_eq!(w.stock().volume, before);
}
