#[path = "support/motion.rs"]
mod motion;

use backmux_weather::{package, EffectControls, EnvironmentReport};
use fluitty_core::EngineWorld;
use fluitty_scene_api::matter::{Action, MatterScene};
const TICK: u64 = 16_000_000;

fn hunt() -> EngineWorld {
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
    world
}

#[test]
fn gull_misses_fish_in_updraft_recovers_and_returns() {
    let mut world = hunt();
    let mut strip = motion::Strip::new("gull-updraft");
    let mut stage = 0;
    let mut peak = 0_f32;
    let mut integrated = 0_f32;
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
        // The renderer composes steering bank with the integrated spin.
        let roll = a.bank + a.spin_angle;
        peak = peak.max(roll);
        integrated = integrated.max(a.spin_angle);
        let event = match stage {
            0 if a.mode == 0 => Some("glide"),
            1 if a.mode == 2 && a.vel[1] < -0.38 => Some("fish dive"),
            2 if a.mode == 5 && a.spin > 5. => Some("caught"),
            3 if roll > 1.4 => Some("tumble"),
            4 if roll > 2.3 && a.spin_angle > 2. => Some("inverted"),
            5 if roll < 1.7 && a.spin < 3. => Some("righting"),
            6 if a.mode == 1 => Some("recover"),
            7 if a.mode == 2 && a.dizziness < 0.06 => Some("retry"),
            _ => None,
        };
        if spinning && a.mode == 2 {
            assert!(a.spin.abs() < 0.1 && a.bank.abs() < 0.8);
            assert!(a.spin_angle.abs() < 0.32, "residual roll {}", a.spin_angle);
            assert_eq!(a.target, Some((0, 0)));
        }
        if !missed && a.mode == 2 && a.vel[1] < -0.38 {
            assert_eq!(a.target, Some((0, 0)));
            assert!(a.pos[1] > fish.pos[1] + 0.1);
            world.execute(Action::Updraft(0, 80, 8));
            missed = true;
        }
        if let Some(label) = event {
            strip.frame(&mut world, label);
            stage += 1;
            if stage == 8 {
                break;
            }
        }
    }
    eprintln!("peak roll {peak}, accumulated spin {integrated}");
    assert!(peak > 2.8 && integrated > 2.3);
    assert_eq!(stage, 8, "peak roll {peak}, modes {modes:?}");
    strip.finish();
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
    let mut strip = motion::Strip::new("gull-ledge");
    strip.glyphs(&line);
    strip.frame(&mut world, "approach");
    let mut landed = false;
    for _ in 0..32 {
        world.step_ns(TICK);
        if !landed && world.agent_states(2).unwrap()[0].mode == 3 {
            landed = true;
            strip.frame(&mut world, "contact");
        }
    }
    assert!(landed);
    strip.frame(&mut world, "fold");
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
    strip.glyphs(&[]);
    let mut powered = false;
    for _ in 0..15 {
        world.step_ns(TICK);
        if !powered && world.agent_states(2).unwrap()[0].rates[part("near-wing")].abs() > 0.1 {
            powered = true;
            strip.frame(&mut world, "spread");
        }
    }
    assert!(powered);
    let a = &world.agent_states(2).unwrap()[0];
    assert_eq!(a.mode, 1);
    assert!(a.pos[1] > height && a.vel[1] > 0.);
    assert_ne!(a.rates[part("near-wrist")], 0.);
    strip.frame(&mut world, "lift");
    for _ in 0..128 {
        world.step_ns(TICK);
        if world.agent_states(2).unwrap()[0].mode == 0 {
            strip.frame(&mut world, "glide");
            strip.finish();
            return;
        }
    }
    panic!("gull failed to regain altitude");
}

// Read the material checkpoint only at the two event boundaries. The stock
// counters expose mass, but the impact foam is local to the surface solver.
fn crest(w: &EngineWorld) -> f64 {
    let state = serde_json::to_value(w.material_state()).unwrap();
    state["layer"]["pool"]["foam_energy"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .fold(0., f64::max)
}

#[test]
fn a_missed_strike_raises_a_crest_and_the_fish_escapes() {
    let mut w = hunt();
    let start = w.stock().volume;
    let mut strip = motion::Strip::new("gull-dive");
    let mut stage = 0;
    let mut entry = 0.;
    let mut sprays = 0;
    let mut airborne = None;
    assert_eq!(w.stock().liquid_count, 0);
    for _ in 0..450 {
        w.step_ns(TICK);
        let gull = &w.agent_states(2).unwrap()[0];
        let fish = &w.agent_states(0).unwrap()[0];
        assert!(gull.live && fish.live);
        // No emitter is running. Follow each ejected unit through its
        // entire arc and verify the pool gets that exact unit back.
        let stock = w.stock();
        assert!((stock.volume + stock.liquid_count as f64 - start).abs() < 0.01);
        assert_eq!(stock.liquid_count as u64, w.ledger().airborne);
        assert!(w.ledger().verify_closure());
        let mut apex = false;
        if let Some(t) = w.material_state().tracers.first() {
            assert!(t.liquid && stock.liquid_count == 1);
            let loc = w.pool().locate(t.handle).unwrap();
            let page = w.pool().page(loc.page).unwrap();
            let (y, vy) = (page.y[loc.lane], page.vy[loc.lane]);
            let (id, launch, falling) = airborne.get_or_insert_with(|| {
                assert!(vy > 0.);
                (t.handle, y, false)
            });
            assert_eq!(t.handle, *id);
            if !*falling && vy < 0. {
                let rise = y - *launch;
                eprintln!("gull spray {} rose {rise:.3} rows", sprays + 1);
                assert!(rise > 0.2);
                *falling = true;
                apex = true;
            }
        } else if let Some((_, _, falling)) = airborne.take() {
            assert!(falling);
            sprays += 1;
        }
        let label = match stage {
            0 if gull.mode == 0 => "approach",
            1 if gull.mode == 2 && gull.vel[1] < -0.7 => {
                assert_eq!(gull.target, Some((0, 0)));
                "pursuit"
            }
            2 if gull.mode == 2 && gull.pos[1] < -0.19 => {
                assert!(gull.vel[1] < -1. && gull.bank.abs() > 0.1);
                assert!(crest(&w) < 0.01);
                "stoop"
            }
            3 if gull.breath > 0. => {
                assert_eq!(gull.mode, 5);
                entry = gull.pos[0];
                assert!(entry > fish.pos[0] + 0.08, "the gull should overshoot");
                let foam = crest(&w);
                assert!(foam > 0.2, "no impact crest: {foam}");
                assert!(airborne.is_some() && sprays == 0);
                "splash"
            }
            4 if gull.breath > 0.15 && gull.vel[1] > 0. => "pull out",
            5 if apex && sprays == 0 => "spray",
            6 if gull.breath == 0. && gull.vel[1] > 0. => {
                assert!(airborne.is_some() && sprays == 1);
                "surface"
            }
            7 if gull.mode == 5 && gull.vel[0] < -0.2 => {
                assert!(gull.bank > 0.5 && fish.pos[0] > entry);
                "turn"
            }
            8 if apex && sprays == 1 => "backwash",
            9 if gull.mode == 1 && gull.pos[1] > 0. && sprays == 2 => "climb",
            _ => continue,
        };
        strip.frame(&mut w, label);
        stage += 1;
        if stage == 10 {
            break;
        }
    }
    assert_eq!(stage, 10);
    assert_eq!(sprays, 2);
    assert!((w.stock().volume - start).abs() < 0.01);
    assert!(w.ledger().verify_closure());
    strip.finish();
}
