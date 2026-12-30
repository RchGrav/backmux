//! Only the initial school position changes between the two hunts.
#[path = "support/motion.rs"]
mod motion;
use backmux_weather::{package, EffectControls, EnvironmentReport};
use fluitty_core::{AgentState, EngineWorld, SubpixelSample};
use fluitty_scene_api::matter::{Action, MatterScene};
use fluitty_scene_api::BoundaryCutPhase;
use std::sync::OnceLock;

const STEP: u64 = 16_000_000;
const FISH: usize = 0;
const DUCK: usize = 4;
const OCTOPUS: usize = 5;
const WIDTH: u16 = 80;
const HEIGHT: u16 = 30;

fn animal(w: &EngineWorld, index: usize) -> &AgentState {
    &w.agent_states(index).unwrap()[0]
}

fn fill() -> String {
    let mut w = EngineWorld::new(Default::default());
    w.sync_source_glyphs(WIDTH, HEIGHT, &[]);
    let mut r = EnvironmentReport {
        rain_flux: 1.,
        precip_rate_scale: 5.,
        humidity: 1.,
        ambient_c: 9.,
        drainage: 2,
        ..Default::default()
    };
    w.apply_environment_report(&r);
    for _ in 0..2400 {
        w.step_ns(STEP);
        if w.stock().volume + w.stock().liquid_count as f64 >= 2500. {
            break;
        }
    }
    r.rain_flux = 0.;
    r.precip_rate_scale = 0.;
    w.apply_environment_report(&r);
    for _ in 0..240 {
        w.step_ns(STEP);
    }
    assert_eq!(w.stock().liquid_count, 0);
    assert!((w.stock().volume - 2500.).abs() < 15.);
    w.snapshot().unwrap()
}

fn basin(fish_x: Option<f32>, wakes: bool) -> EngineWorld {
    static WATER: OnceLock<String> = OnceLock::new();
    let mut w = EngineWorld::new(Default::default());
    w.sync_source_glyphs(WIDTH, HEIGHT, &[]);
    assert_eq!(
        w.execute(Action::Restore(WATER.get_or_init(fill).clone())),
        1
    );
    let mut b = package(&w.environment_report());
    for (i, p) in b.populations.iter_mut().enumerate() {
        p.count = u32::from(if fish_x.is_none() {
            i == DUCK
        } else {
            i == FISH || i == OCTOPUS
        });
    }
    if let Some(x) = fish_x {
        b.populations[FISH].position = [x, -0.42, 1.16];
    }
    b.populations[FISH].jitter = [0.; 3];
    if !wakes {
        let p = &mut b.populations[DUCK];
        p.contact_impulse = 0.;
        p.rules
            .retain(|r| !matches!(r.output, fluitty_scene_api::rig::Output::Impulse));
    }
    w.install_package(&b).unwrap();
    w
}

fn distance(w: &EngineWorld) -> f32 {
    animal(w, OCTOPUS)
        .pos
        .iter()
        .zip(animal(w, FISH).pos)
        .map(|(a, b)| (a - b).powi(2))
        .sum::<f32>()
        .sqrt()
}

fn lateral(a: &AgentState) -> f32 {
    a.pos[0] * 60. / a.pos[2]
}

// Fork the strike mid-turn. Only this branch sees the flash.
fn interrupt_grip(w: &EngineWorld, step: u64) {
    let cp = w.capture_checkpoint(step, BoundaryCutPhase::PostBoundaryInput, vec![]);
    let mut fork = EngineWorld::new(Default::default());
    fork.sync_source_glyphs(WIDTH, HEIGHT, &[]);
    fork.restore_checkpoint(&cp).unwrap();
    assert_eq!(w.simulation_digest(), fork.simulation_digest());
    let before = animal(&fork, OCTOPUS);
    assert_eq!(before.captured, Some((FISH, 0)));
    assert!((3.5..4.7).contains(&before.spin_angle));
    fork.trigger_control("lightning").unwrap();
    fork.step_ns(STEP);
    assert_eq!(animal(&fork, OCTOPUS).mode, 9);
    for _ in 0..32 {
        fork.step_ns(STEP);
        assert!(animal(&fork, OCTOPUS).captured.is_none());
    }
    let after = animal(&fork, OCTOPUS);
    assert!(after.live && after.mode == 10 && distance(&fork) > 0.2);
    assert!((after.spin_angle - std::f32::consts::TAU).abs() < 0.42);
}

#[test]
fn mantle_first_jet_coast_brake_strike_and_exit() {
    let mut w = basin(Some(-0.3), true);
    let mut strip = motion::Strip::new("octopus-stalk");
    let volume = w.stock().volume;
    let mut last_x = 0.0_f32;
    let mut last_bank = 0.;
    let mut modes = Vec::new();
    let mut held = 0;
    let mut freed = false;
    let mut last_roll = 0.;
    let mut pulse = 0.;
    let mut coast = 0.;
    let mut closest = f32::MAX;
    let mut folded = Vec::new();
    let mut closed = false;
    let mut departing = false;
    let mut retired = false;
    for step in 1..=1000 {
        w.step_ns(STEP);
        let a = animal(&w, OCTOPUS);
        if !a.live {
            assert!(last_x.abs() > f32::from(WIDTH) + 20.);
            retired = true;
            break;
        }
        let x = lateral(a);
        assert!(modes.is_empty() || (last_x - x).abs() < 2.);
        assert!((a.bank - last_bank).abs() < 0.24);
        last_bank = a.bank;
        last_x = x;
        let mode = a.mode;
        assert!((a.spin_angle - last_roll).abs() < 0.24);
        last_roll = a.spin_angle;
        let mut caption = None;
        if let Some(pair) = a.captured {
            assert_eq!(pair, (FISH, 0));
            let fish = animal(&w, FISH);
            assert_eq!(fish.pos, a.pos);
            assert_eq!(fish.vel, a.vel);
            held += 1;
            if held == 17 {
                interrupt_grip(&w, step);
            }
        } else if held > 0 {
            assert_eq!(mode, 10);
            if !freed && distance(&w) > 0.25 {
                freed = true;
                caption = Some("Release");
            }
        }
        if mode == 7 {
            assert!(a.captured.is_some());
            closest = closest.min(distance(&w));
            if closest < 0.1 && a.mode_time > 0.14 && !closed {
                // All eight tips swing independently of the lowered mantle.
                let swung = a
                    .angles
                    .iter()
                    .zip(&folded)
                    .filter(|(new, old)| new != old)
                    .count();
                assert_eq!(swung, 16, "two hinges per arm, body and eyes fixed");
                closed = true;
                caption = Some("Close the arms");
            }
        }
        if mode == 10 && x.abs() > f32::from(WIDTH) - 8. && !departing {
            caption = Some("Leave the pool");
            departing = true;
        }
        if modes.last() != Some(&mode) {
            modes.push(mode);
            let speed = a.vel[0].hypot(a.vel[1]).hypot(a.vel[2]);
            caption = Some(match mode {
                0 => {
                    assert!(a.pos[2] > 12.);
                    "From depth"
                }
                1 => {
                    assert!(a.pos[2] < 1.9);
                    "Watch"
                }
                2 => {
                    assert_eq!(a.target, Some((FISH, 0)));
                    "Stalk"
                }
                3 => {
                    pulse = speed;
                    continue;
                }
                4 => {
                    assert!(speed > pulse && speed > 1.);
                    coast = speed;
                    "Coast"
                }
                5 => {
                    assert!(speed < coast && a.bank < -1.);
                    folded.clone_from(&a.angles);
                    "Brake"
                }
                6 => {
                    assert!(speed < 0.21);
                    "Turn"
                }
                7 => {
                    assert!(distance(&w) < 0.20 && a.bank + a.spin_angle > 0.85);
                    assert!((a.spin_angle - std::f32::consts::PI).abs() < 0.16);
                    "Arm strike"
                }
                10 => {
                    assert!(held >= 30 && a.captured.is_none());
                    assert!((a.spin_angle - std::f32::consts::TAU).abs() < 0.25);
                    continue;
                }
                _ => panic!("unexpected mode {mode} after {modes:?}"),
            });
        }
        if let Some(label) = caption {
            strip.frame(&mut w, label);
        }
    }
    assert_eq!(modes, [0, 1, 2, 3, 4, 5, 6, 7, 10]);
    assert!(closed && departing && retired && freed);
    eprintln!("grip {held} ticks");
    assert!((w.stock().volume - volume).abs() < 0.01);
    eprintln!("closest {closest:.3} exit x={last_x:.1}");
    strip.finish();
}

#[test]
fn a_fish_running_out_of_reach_causes_a_miss_and_recovery() {
    let mut w = basin(Some(-0.95), true);
    let mut strip = motion::Strip::new("octopus-miss");
    let mut last = 0;
    let mut missed = false;
    let mut seen = Vec::new();
    for _ in 0..1000 {
        w.step_ns(STEP);
        let a = animal(&w, OCTOPUS);
        assert!(a.live && a.captured.is_none());
        if last == a.mode {
            continue;
        }
        last = a.mode;
        let label = match last {
            1 if missed => {
                assert!(distance(&w) > 1.1);
                assert!((a.spin_angle - std::f32::consts::TAU).abs() < 0.25);
                "Regroup"
            }
            2 if missed => {
                assert_eq!(a.target, Some((FISH, 0)));
                "Approach again"
            }
            3 if !seen.contains(&3) => "Jet",
            4 if !seen.contains(&4) => "Coast",
            5 => "Brake",
            6 => "Reach",
            8 => {
                assert!(distance(&w) > 0.45 && a.vel[0] > 0.4);
                missed = true;
                "Miss"
            }
            7 => panic!("fish caught instead of escaping"),
            _ => continue,
        };
        seen.push(last);
        strip.frame(&mut w, label);
        if missed && last == 2 {
            break;
        }
    }
    assert_eq!(seen, [3, 4, 5, 6, 8, 1, 2]);
    strip.finish();
}

// Only look at the liquid samples. The moving bird itself must not pass
// for a wake. Compare with the same seeded swimmer without any impulses.
fn foam(w: &EngineWorld, x: f32, dots: &mut Vec<SubpixelSample>) -> usize {
    dots.clear();
    let end = w.collect_active_projected(None, dots, |_, _| (0, 0));
    dots[..end]
        .iter()
        .filter(|p| p.alpha == 215 && (p.x_px as f32 - x).abs() < 6.)
        .count()
}

#[test]
fn mallard_lands_kicks_up_a_wake_dabbles_then_flees_a_flash() {
    let mut w = basin(None, true);
    let mut quiet = basin(None, false);
    let mut strip = motion::Strip::new("mallard-wake");
    let mut last = 100;
    let mut last_x = 0.;
    let mut dots = Vec::new();
    let mut wake = false;
    let mut consecutive = 0;
    let mut wake_start = 0.;
    let mut dipping = false;
    let mut flew = false;
    let mut airborne = false;
    let mut retired = false;
    let mut fed = false;
    let mut wings = Vec::new();
    for _ in 0..700 {
        w.step_ns(STEP);
        if !wake {
            quiet.step_ns(STEP);
        }
        let a = animal(&w, DUCK);
        if !a.live {
            assert!(last_x > f32::from(WIDTH) + 22.);
            retired = true;
            break;
        }
        let x = lateral(a);
        last_x = x;
        let mut caption = None;
        if !wake && a.mode == 1 && a.vel[0] > 0.4 && a.breath == 0. {
            let column = x + f32::from(WIDTH);
            let bubbles = foam(&w, column, &mut dots);
            let control = foam(&quiet, column, &mut dots);
            if bubbles > control {
                if consecutive == 0 {
                    wake_start = column;
                }
                consecutive += 1;
            } else {
                consecutive = 0;
            }
            if consecutive >= 5 && column - wake_start > 1.4 {
                caption = Some("Wake");
                wake = true;
                eprintln!("wake on {consecutive} consecutive steps covering {:.2} surface dots, foam={bubbles}, control={control}",column-wake_start);
            }
        } else if !wake {
            consecutive = 0;
        }
        if a.mode == 2 && !dipping && a.breath > 0.2 {
            assert!(a.bank < -0.68);
            dipping = true;
            caption = Some("Dabble");
        }
        if a.mode == 4 && a.pos[1] > 0.3 && !airborne {
            assert!(a.vel[1] > 0.65 && a.vel[0] > 0.8);
            let moved = a.angles.iter().zip(&wings).filter(|(x, y)| x != y).count();
            assert!(moved >= 10);
            airborne = true;
            caption = Some("Climb");
        }
        if last != a.mode {
            last = a.mode;
            match a.mode {
                0 => caption = Some("Descent"),
                1 if !fed && !dipping => caption = Some("Touch down"),
                2 if !dipping => caption = Some("Tip forward"),
                3 if !fed => {
                    assert!(a.breath > 0.35);
                    caption = Some("Resurface");
                }
                1 if dipping && !fed => {
                    assert!(a.vel[1] > 0.4 && a.breath == 0.);
                    fed = true;
                    caption = Some("Bill shake");
                }
                4 => {
                    assert!(flew);
                    wings.clone_from(&a.angles);
                    caption = Some("Take off");
                }
                _ => {}
            }
        }
        if let Some(label) = caption {
            strip.frame(&mut w, label);
        }
        if fed && wake && !flew {
            w.trigger_control("lightning").unwrap();
            assert!(w.environment_stock().active_lightning_segments > 0);
            flew = true;
        }
    }
    assert!(wake && dipping && fed && flew && airborne && retired,"wake={wake} dipping={dipping} fed={fed} flash={flew} airborne={airborne} retired={retired}");
    assert!(w.ledger().verify_closure());
    strip.finish();
}

#[test]
fn retained_grip_and_release_match_cold_four_worker_replay() {
    let mut live = basin(Some(-0.3), true);
    live.set_worker_threads(1);
    for _ in 0..1000 {
        live.step_ns(STEP);
        if animal(&live, OCTOPUS).captured.is_some() {
            break;
        }
    }
    assert_eq!(animal(&live, OCTOPUS).captured, Some((FISH, 0)));
    let cp = live.capture_checkpoint(1, BoundaryCutPhase::PostBoundaryInput, vec![]);
    let mut replay = EngineWorld::new(Default::default());
    replay.sync_source_glyphs(WIDTH, HEIGHT, &[]);
    replay.restore_checkpoint(&cp).unwrap();
    replay.set_worker_threads(4);
    assert_eq!(live.scheduler().configured_workers(), 1);
    assert_eq!(replay.scheduler().configured_workers(), 4);

    let mut retained = motion::Lens::new(&live);
    retained.source(&[], 1);
    let mut previous = Vec::new();
    let mut changed = 0;
    for frame in 1..=14 {
        // Rebuild only the oracle. The first comparison covers the exact cut.
        let mut full = motion::Lens::new(&replay);
        full.source(&[], 1);
        let a = retained.commit(&mut live, frame);
        let b = full.commit(&mut replay, 1);
        assert_eq!(
            live.simulation_digest(),
            replay.simulation_digest(),
            "frame {frame}"
        );
        assert_eq!(a.len(), WIDTH as usize * HEIGHT as usize);
        assert_eq!(a.len(), b.len());
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            assert_eq!(x, y, "frame {frame}, cell {i}");
        }
        changed += usize::from(a != previous);
        previous = a.to_vec();
        live.step_ns(4 * STEP);
        replay.step_ns(4 * STEP);
    }
    assert!(changed > 8);
    assert!(animal(&live, OCTOPUS).captured.is_none());
    assert!(animal(&replay, OCTOPUS).captured.is_none());
}
