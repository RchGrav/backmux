//! Exercise the authored animal in a liquid layer filled by real rain.
//! The same material snapshot starts each deep-water scenario.
use backmux_weather::{package, EffectControls, EnvironmentReport};
use fluitty_core::{AgentState, EngineWorld, SourceGlyphSeed};
use fluitty_scene_api::{
    matter::{Action, MatterScene},
    package::ControlValue,
};
use std::{f32::consts::TAU, sync::OnceLock};

const DT: u64 = 16_000_000;
const DOLPHIN: usize = 1;

fn swimmer(w: &EngineWorld) -> &AgentState {
    &w.agent_states(DOLPHIN).unwrap()[0]
}

fn dots(w: &EngineWorld) -> (f32, f32) {
    let [x, y, z] = swimmer(w).pos;
    let (cols, rows) = w.viewport();
    (
        f32::from(cols) + x * 60. / z,
        f32::from(rows) * 2. - y * 60. / z,
    )
}

fn fill(depth: u32) -> String {
    let mut w = EngineWorld::new(Default::default());
    w.sync_source_glyphs(120, 40, &[]);
    let mut r = EnvironmentReport {
        rain_flux: 1.,
        precip_rate_scale: 5.,
        humidity: 1.,
        ambient_c: 5.,
        drainage: 2,
        ..Default::default()
    };
    w.apply_environment_report(&r);
    // Each rain particle contributes three liquid dots to the 240-dot basin.
    let goal = f64::from(depth) * 240. / 3.;
    for _ in 0..6000 {
        w.step_ns(DT);
        let stock = w.stock();
        if stock.volume + stock.liquid_count as f64 >= goal {
            break;
        }
    }
    r.rain_flux = 0.;
    r.precip_rate_scale = 0.;
    w.apply_environment_report(&r);
    for _ in 0..300 {
        w.step_ns(DT);
    }
    assert_eq!(w.stock().liquid_count, 0);
    assert!((w.stock().volume - goal).abs() < 16.);
    w.snapshot().unwrap()
}

fn pool(depth: u32, start: Option<[f32; 3]>) -> EngineWorld {
    basin(depth, start, 1)
}

fn basin(depth: u32, start: Option<[f32; 3]>, count: u32) -> EngineWorld {
    static MEDIUM: OnceLock<String> = OnceLock::new();
    static DEEP: OnceLock<String> = OnceLock::new();
    let raw = match depth {
        104 => DEEP.get_or_init(|| fill(104)).clone(),
        56 => MEDIUM.get_or_init(|| fill(56)).clone(),
        _ => fill(depth),
    };
    let mut w = EngineWorld::new(Default::default());
    w.sync_source_glyphs(120, 40, &[]);
    assert_eq!(w.execute(Action::Restore(raw)), 1);
    let mut b = package(&w.environment_report());
    for p in &mut b.populations {
        if p.name != "dolphin" {
            p.count = 0;
        }
    }
    assert_eq!(b.populations[DOLPHIN].name, "dolphin");
    b.populations[DOLPHIN].count = count;
    if let Some(start) = start {
        b.populations[DOLPHIN].position = start;
        b.populations[DOLPHIN].jitter = [0.; 3];
    }
    w.install_package(&b).unwrap();
    w.step_ns(DT);
    assert_eq!(swimmer(&w).live, depth >= 30);
    w
}

#[test]
fn it_leaps_by_its_own_speed_and_the_pool_keeps_every_drop() {
    let mut w = pool(104, None);
    let volume = w.stock().volume;
    let surface = 160. - (volume * 3. / 240.) as f32;
    let mut peak = 0.0_f32;
    let mut leaps = 0;
    let mut flying = false;
    let mut dived = false;
    let mut rushed = false;
    for _ in 0..6000 {
        w.step_ns(DT);
        assert!((w.stock().volume - volume).abs() < 0.01);
        let d = swimmer(&w);
        assert!(d.live);
        let (x, y) = dots(&w);
        assert!((-30. ..270.).contains(&x) && y <= 156.);
        let height = surface - y;
        peak = peak.max(height);
        dived |= d.mode == 1 && d.vel[1] < 0.;
        rushed |= dived && d.mode == 2 && d.vel[1] > 1.;
        let air = height > 8.;
        if !flying && air {
            assert!(rushed && d.vel[1] > 0.);
        }
        if flying && !air {
            assert!(d.vel[1] < 0.);
            leaps += 1;
            dived = false;
            rushed = false;
        }
        flying = air;
    }
    assert!(
        leaps >= 2 && peak > 12. && peak < 60.,
        "{leaps} leaps, {peak} dots"
    );
    assert!(w.ledger().verify_closure());
    eprintln!(
        "6000 steps, {leaps} leaps, peak {peak:.2} dots, Δvolume={:.6}",
        w.stock().volume - volume
    );
}

#[test]
fn a_resize_keeps_it_and_a_shallow_pool_never_calls_one() {
    let mut w = pool(104, None);
    let depth = 160. - dots(&w).1;
    let traits = swimmer(&w).traits;
    w.set_viewport(100, 36);
    w.step_ns(DT);
    assert!(swimmer(&w).live);
    assert_eq!(swimmer(&w).traits, traits);
    let (x, y) = dots(&w);
    assert!((144. - y - depth).abs() < 3. && (0. ..200.).contains(&x));
    let mut shallow = pool(24, None);
    for _ in 0..4000 {
        shallow.step_ns(DT);
        assert!(!swimmer(&shallow).live);
    }
}

#[test]
fn it_swims_or_hops_out_of_a_drained_pool_and_never_vanishes() {
    let mut w = pool(56, None);
    w.set_control("drain_open", ControlValue::Bool(true))
        .unwrap();
    let mut last = dots(&w).0;
    for i in 0..30_000 {
        w.step_ns(DT);
        if !swimmer(&w).live {
            assert!(!(-10. ..=250.).contains(&last), "gone at {last}");
            eprintln!("drain exit after {i} steps at x={last:.2}");
            return;
        }
        last = dots(&w).0;
    }
    panic!("still here at {last}");
}

#[test]
fn removing_the_last_water_leaves_a_stranded_hopping_animal() {
    let mut w = pool(56, None);
    // Accelerate evaporation to expose the zero-volume transition before
    // the swimmer has time to swim off screen.
    w.set_control("evaporation", ControlValue::Scalar(1e5))
        .unwrap();
    let mut last = dots(&w).0;
    let mut rising = false;
    let mut hops = 0;
    let mut stranded = false;
    for i in 0..500 {
        w.step_ns(DT);
        let a = swimmer(&w);
        if !a.live {
            assert!(
                last < -10. && stranded && hops >= 2,
                "gone at {last} after {hops} hops"
            );
            eprintln!("dry exit after {i} steps at x={last:.2} with {hops} hops");
            return;
        }
        last = dots(&w).0;
        if w.stock().volume == 0. {
            stranded = true;
            if !rising && a.vel[1] > 0.1 {
                hops += 1;
                rising = true;
            }
            if a.vel[1] < -0.1 {
                rising = false;
            }
        }
    }
    panic!("still here at {last}");
}

#[test]
fn moving_drain_captures_spins_and_releases_a_swimmer() {
    // The seven-column floor outlet lies at the right edge of this view.
    let mut w = pool(104, Some([2.034, -0.62, 1.08]));
    let start = dots(&w).0;
    assert!(swimmer(&w).vel[0] > 0.);
    w.set_control("drain_open", ControlValue::Bool(true))
        .unwrap();
    let mut rotation = 0.;
    for tick in 0..85 {
        if tick == 44 {
            // Cover one end of the seven-cell opening. An existing funnel
            // must move one cell left, carrying the same swimmer with it.
            let stop = SourceGlyphSeed::from_char(1, 1, 39, 119, '#', [255; 3], true);
            w.sync_source_glyphs(120, 40, &[stop]);
        }
        w.step_ns(DT);
        assert!(swimmer(&w).live);
        rotation += swimmer(&w).spin * 0.016;
    }
    let spun = swimmer(&w).spin;
    let x = dots(&w).0;
    let dizzy = swimmer(&w).dizziness;
    eprintln!("vortex x={start}->{x}, rotation={rotation} rad, spin={spun}, dizziness={dizzy}");
    assert!(x < start && rotation > TAU && dizzy > 0.7);
    w.set_control("drain_open", ControlValue::Bool(false))
        .unwrap();
    for _ in 0..12 {
        w.step_ns(DT);
    }
    let d = swimmer(&w);
    eprintln!(
        "12 steps after release: spin={}, dizziness={}",
        d.spin, d.dizziness
    );
    assert!(d.live && d.spin > 0. && d.spin < spun && d.dizziness > 0.4);
    for _ in 0..260 {
        w.step_ns(DT);
    }
    let d = swimmer(&w);
    eprintln!("recovered: spin={}, dizziness={}", d.spin, d.dizziness);
    assert!(d.live && d.spin.abs() < 0.01 && d.dizziness < 0.05);
}

#[test]
fn thin_ice_breaks_at_the_breach_but_a_thick_lid_turns_the_swimmer_down() {
    fn ice(w: &EngineWorld) -> usize {
        let mut samples = Vec::new();
        let end = w.collect_active_projected(None, &mut samples, |_, _| (0, 0));
        samples[..end]
            .iter()
            .filter(|s| s.rgb == [0x9a, 0xd8, 0xf7] && s.alpha == 240)
            .count()
    }
    for (cold, should_breach) in [(-1.5, true), (-4., false)] {
        let mut w = pool(104, None);
        let volume = w.stock().volume;
        w.set_control("celsius", ControlValue::Scalar(cold))
            .unwrap();
        for _ in 0..40 {
            w.step_ns(5 * DT);
        }
        w.set_control("celsius", ControlValue::Scalar(0.)).unwrap();
        let before = ice(&w);
        assert_eq!(before, 240);
        let mut peak = 0.0_f32;
        let mut dived = false;
        for _ in 0..110 {
            w.step_ns(5 * DT);
            let d = swimmer(&w);
            assert!(d.live);
            dived |= d.vel[1] < -0.08;
            peak = peak.max(56. - dots(&w).1);
        }
        let after = ice(&w);
        eprintln!("ice {cold}°C, {before} -> {after} dots, peak {peak:.2}");
        assert_eq!(peak > 8., should_breach);
        assert_eq!(before > after, should_breach);
        assert!(dived && (w.stock().volume - volume).abs() < 0.01);
        assert!(w.ledger().verify_closure());
    }
}

#[test]
fn more_curious_swimmers_dive_sooner_in_the_same_water() {
    let mut w = basin(104, None, 2);
    let mut dives = [None; 2];
    for _ in 0..150 {
        w.step_ns(5 * DT);
        for (d, first) in w.agent_states(DOLPHIN).unwrap().iter().zip(&mut dives) {
            if d.mode == 1 && first.is_none() {
                *first = Some((d.traits[0], d.breath));
            }
        }
        if dives.iter().all(Option::is_some) {
            break;
        }
    }
    let [(a, t), (b, u)] = dives.map(|v| v.expect("observed voluntary dive"));
    assert!(
        (a - b) * (t - u) < 0.,
        "curiosity and dive time: {a} at {t}, {b} at {u}"
    );
}
