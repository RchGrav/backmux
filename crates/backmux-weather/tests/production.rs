use backmux_weather::{builtin_plan_by_name, preset, stone_stack, EffectControls};
use fluitty_core::{EngineWorld, SourceGlyphSeed};
use fluitty_scene_api::{matter::MatterScene, OpKind, Scene, SceneScope};
#[test]
fn graph_packages_roundtrip_and_work_without_named_dispatch() {
    for name in [
        "ripple",
        "storm",
        "breeze",
        "destructible-sand",
        "tidal-foundry",
    ] {
        let p = builtin_plan_by_name(name).unwrap();
        let mut p = backmux_weather::load_external_plan_json(&p.to_json_pretty().unwrap()).unwrap();
        p.name = "custom".into();
        for n in &mut p.nodes {
            n.label = format!("user-{}", n.id.0);
        }
        let mut world = EngineWorld::new(Default::default());
        let instance = world.install(p, SceneScope::TerminalSurface(1)).unwrap();
        world.sync_source_glyphs(
            32,
            16,
            &[SourceGlyphSeed::from_char(1, 1, 2, 4, 'A', [255; 3], true)],
        );
        world.step_ns(16_000_000);
        let lookup = |w: &EngineWorld, op| {
            w.instances()[&instance]
                .compiled
                .nodes
                .values()
                .find(|n| n.op == op)
                .unwrap()
                .id
        };
        match name {
            "tidal-foundry" => {
                for _ in 0..150 {
                    world.step_ns(16_000_000);
                }
                let id = lookup(&world, OpKind::FluidAdvect);
                let layer = world.instances()[&instance].basin(id).unwrap();
                assert!(layer.wet().count() > 1);
                assert_eq!(
                    layer.total(),
                    world.ledger().loose * fluitty_core::hydro::UNIT
                );
                let id = lookup(&world, OpKind::ParticlesToDensity);
                assert!(!world.instances()[&instance]
                    .density(id)
                    .unwrap()
                    .contour(0.1)
                    .is_empty());
            }
            "destructible-sand" => {
                let id = lookup(&world, OpKind::FractureTemplate);
                assert!(world.instances()[&instance]
                    .fracture(id)
                    .unwrap()
                    .fractured());
                assert_eq!(world.meshes().len(), 1);
            }
            _ => {
                let mut colors = vec![];
                world.collect_cell_bg_tints(&mut colors);
                assert!(!colors.is_empty());
                assert!(world.active_auto_leases().is_empty());
                for _ in 0..70 {
                    world.step_ns(16_000_000);
                }
                world.collect_cell_bg_tints(&mut colors);
                assert!(colors.is_empty());
                assert!(world.next_deadline_ns().is_none());
            }
        }
    }
}
#[test]
fn stack_and_controls_use_core_clock() {
    let mut w = EngineWorld::new(Default::default());
    w.execute(stone_stack(100.));
    assert_eq!(w.stock().stacks, 1);
    w.spawn_snowman(0.7);
    assert_eq!(w.sim_time_ns(), 0);
    assert_eq!(w.stock().stacks, 2);
    for name in [
        "flurries",
        "snow",
        "heavy-snow",
        "blizzard",
        "rain",
        "thunderstorm",
        "thaw",
    ] {
        w.apply_environment_report(&preset(name).unwrap());
        w.step_ns(16_000_000);
        assert!(w.ledger().verify_closure());
    }
}

#[test]
fn cold_live_source_releases_once_and_replays_through_landing() {
    use backmux_weather::EnvironmentReport;
    let mut w = EngineWorld::new(Default::default());
    let support = SourceGlyphSeed::from_char(1, 1, 3, 1, 'x', [0; 3], true);
    w.sync_source_glyphs(4, 10, &[support]);
    w.apply_environment_report(&EnvironmentReport {
        ambient_c: -4.,
        rain_flux: 1.,
        precip_rate_scale: 5.,
        ..Default::default()
    });
    for _ in 0..240 {
        w.step_ns(16_000_000);
    }
    assert!(w.environment_stock().glaze_ice_mass > 0.);
    w.sync_source_glyphs(4, 10, &[support]);
    assert!(w.material_state().phase.falling.is_empty());
    w.sync_source_glyphs(4, 10, &[]);
    w.sync_source_glyphs(4, 10, &[]);
    assert_eq!(w.material_state().phase.falling.len(), 1);
    let cp = w.checkpoint_environment();
    let mut other = EngineWorld::new(Default::default());
    other.sync_source_glyphs(4, 10, &[]);
    other.restore_environment(&cp);
    assert_eq!(other.sim_time_ns(), w.sim_time_ns());
    for _ in 0..90 {
        w.step_ns(16_000_000);
        other.step_ns(16_000_000);
        assert_eq!(w.environment_stock(), other.environment_stock());
    }
    assert!(other.material_state().phase.falling.is_empty());
}

#[test]
fn mixed_front_sleeps_and_support_removal_wakes_without_a_tick() {
    use backmux_weather::{EnvironmentReport, SnowSeverity};
    let mut w = EngineWorld::new(Default::default());
    let glyphs: Vec<_> = (0..39)
        .map(|x| SourceGlyphSeed::from_char(1, 1, 6, x, 'A', [255; 3], true))
        .collect();
    w.sync_source_glyphs(40, 12, &glyphs);
    let mut r = EnvironmentReport {
        ambient_c: -1.5,
        snow_severity: SnowSeverity::Blizzard,
        precip_rate_scale: 1.,
        ..Default::default()
    };
    for tick in 0..=401 {
        let t = match tick {
            141..=191 => (tick - 141) as f32 / 100.,
            192..=291 => 0.5 * (1. - (tick - 192) as f32 / 100.),
            _ => 0.,
        };
        r.mixed_rain_snow = t;
        r.rain_flux = 0.55 * t;
        if tick > 301 {
            r.precip_rate_scale = (401 - tick) as f32 / 100.;
        }
        if tick == 401 {
            r.snow_severity = SnowSeverity::Off;
        }
        w.apply_environment_report(&r);
        w.step_ns(16_000_000);
    }
    for _ in 0..800 {
        if w.next_deadline_ns().is_none() {
            break;
        }
        w.step_ns(16_000_000);
    }
    let s = w.environment_stock();
    assert_eq!(w.next_deadline_ns(), None, "{s:?}");
    assert!(s.drift_mass > 40. && s.ledge_cap_mass > 0., "{s:?}");
    w.sync_source_glyphs(40, 12, &glyphs);
    assert_eq!(w.next_deadline_ns(), None);
    w.sync_source_glyphs(40, 12, &[]);
    assert!(w.next_deadline_ns().is_some());
    assert_eq!(w.environment_stock().ledge_cap_mass, 0.);
    w.spawn_snowman(0.7);
    r.ambient_c = 10.;
    w.apply_environment_report(&r);
    for _ in 0..9000 {
        if w.next_deadline_ns().is_none() {
            break;
        }
        w.step_ns(16_000_000);
    }
    assert_eq!(w.next_deadline_ns(), None, "{:?}", w.environment_stock());
    assert_eq!(w.snowball_count(), 0);
    assert_eq!(w.environment_stock().surface_water_volume, 0.);
    r.thunder_intensity = 1.;
    w.apply_environment_report(&r);
    assert!(w.environment_stock().active_lightning_segments > 0);
    for _ in 0..120 {
        w.step_ns(16_000_000);
    }
    assert_eq!(w.environment_stock().active_lightning_segments, 0);
    for _ in 0..10 {
        w.step_ns(16_000_000);
    }
    assert!(w.environment_stock().active_lightning_segments > 0);
}
