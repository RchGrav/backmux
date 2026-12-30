//! Exercise the authored animal in a liquid layer filled by real rain.
//! The same material snapshot starts each deep-water scenario.
#[path = "support/motion.rs"]
mod motion;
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

// No rain enters this basin. Track the two genuine driven particles as
// they leave the surface, cross above the waterline and settle back.
fn spray(w: &mut EngineWorld, strip: &mut motion::Strip, stage: &mut usize, surface: f32) {
    let drops = &w.material_state().tracers;
    let Some(drop) = drops.last() else {
        assert_eq!(*stage, 8);
        strip.frame(w, "Both drops returned");
        *stage += 1;
        return;
    };
    assert!(drop.liquid);
    let loc = w.pool().locate(drop.handle).unwrap();
    let p = w.pool().page(loc.page).unwrap();
    let (x, y) = (2. * p.x[loc.lane], 160. - 4. * p.y[loc.lane]);
    let vy = p.vy[loc.lane];
    let caption = match (*stage, drops.len()) {
        (0, 1) if vy > 0. && swimmer(w).vel[1] > 0. => "Launch spray",
        (1, 1) if surface - y >= 3. && vy > 0. => "Drop rising",
        (2, 1) if vy < 0. => "First crest",
        (3, 2) if vy > 0. && swimmer(w).vel[1] < 0. => "Reentry spray",
        (4, 2) if surface - y >= 3. => "Two airborne drops",
        (5, 2) if vy < 0. => "Second crest",
        (6, 1) if vy < 0. => "First drop returned",
        (7, 1) if surface - y < 3. && vy < 0. => "Second drop falling",
        _ => return,
    };
    if matches!(*stage, 2 | 5) {
        assert!(surface - y > 6., "spray height {}", surface - y);
        let mut samples = Vec::new();
        let end = w.collect_active_projected(None, &mut samples, |_, _| (0, 0));
        let tint = w.drive().unwrap().liquid_tint;
        eprintln!(
            "{caption} at ({x:.2}, {y:.2}), {:.2} dots high",
            surface - y
        );
        assert!(samples[..end].iter().any(|s| {
            s.alpha == 255
                && s.rgb == tint
                && s.x_px.abs_diff(x as u32) <= 1
                && s.y_px.abs_diff(y as u32) <= 1
        }));
    }
    strip.frame(w, caption);
    *stage += 1;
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
    let mut strip = motion::Strip::new("dolphin-breach");
    strip.frame(&mut w, "Cruising");
    let mut stage = 0;
    let mut samples = Vec::new();
    let mut splash = motion::Strip::new("dolphin-splash");
    let mut drop_stage = 0;
    for _ in 0..6000 {
        w.step_ns(DT);
        let stock = w.stock();
        // Each ballistic droplet borrows one quantum from the liquid layer.
        assert!((stock.volume + stock.liquid_count as f64 - volume).abs() < 0.01);
        assert_eq!(w.ledger().airborne, stock.liquid_count as u64);
        assert!(w.ledger().verify_closure());
        if drop_stage < 9 && (stock.liquid_count > 0 || drop_stage == 8) {
            spray(&mut w, &mut splash, &mut drop_stage, surface);
        }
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
        let caption = match stage {
            0 if d.mode == 1 && d.breath > 3. => "Dive",
            1 if d.mode == 2 && d.vel[1] < 0. => "Turning at depth",
            2 if d.mode == 2 && d.vel[1] > 1.4 => "Accelerating",
            3 if d.mode == 3 && d.breath == 0. => "Breathing",
            4 if air && d.vel[1] < 0. => "Arc",
            5 if height < 12. => "Falling",
            6 if d.mode == 0 && d.vel[1] < 0. => "Splash",
            7 if height < -14. => "Underwater",
            8 if d.vel[1] > 0.1 => "Recovery",
            _ => continue,
        };
        if matches!(stage, 3 | 6) {
            let end = w.collect_active_projected(None, &mut samples, |_, _| (0, 0));
            let foam = samples[..end].iter().any(|p| {
                p.alpha == 215 && p.rgb == [0xba, 0xf2, 0xff] && p.x_px.abs_diff(x as u32) < 6
            });
            assert!(foam, "no breaking wave at {caption} near ({x}, {y})");
        }
        strip.frame(&mut w, caption);
        stage += 1;
    }
    // The last simulated tick may fall in mid-flight.
    let mut settle = 0;
    while w.ledger().airborne > 0 && settle < 150 {
        w.step_ns(DT);
        settle += 1;
        let stock = w.stock();
        assert!((stock.volume + stock.liquid_count as f64 - volume).abs() < 0.01);
        assert!(w.ledger().verify_closure());
    }
    assert_eq!(w.stock().liquid_count, 0);
    assert!((w.stock().volume - volume).abs() < 0.01);
    assert_eq!(drop_stage, 9);
    splash.finish();
    assert_eq!(stage, 9);
    strip.finish();
    assert!(
        leaps >= 2 && peak > 12. && peak < 60.,
        "{leaps} leaps, {peak} dots"
    );
    assert!(w.ledger().verify_closure());
    eprintln!(
        "6000 steps + {settle} settling steps, {leaps} leaps, peak {peak:.2} dots, Δvolume={:.6}",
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
    let mut strip = motion::Strip::new("dolphin-stranded");
    strip.frame(&mut w, "Before evaporation");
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
            strip.frame(&mut w, "Clear of the screen");
            strip.finish();
            eprintln!("dry exit after {i} steps at x={last:.2} with {hops} hops");
            return;
        }
        last = dots(&w).0;
        let vy = a.vel[1];
        if w.stock().volume == 0. {
            if !stranded {
                strip.frame(&mut w, "Water gone");
            }
            stranded = true;
            if !rising && vy > 0.1 {
                hops += 1;
                rising = true;
                if matches!(hops, 1 | 3 | 5) {
                    strip.frame(&mut w, "Tail kick");
                }
            }
            if rising && vy < -0.1 {
                if matches!(hops, 1 | 3 | 5) {
                    strip.frame(&mut w, "Flop");
                }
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
    let mut strip = motion::Strip::new("dolphin-vortex");
    strip.frame(&mut w, "Swimming toward the outlet");
    let mut rotation = 0.;
    let mut struggle = false;
    let mut max_bank = 0.0f32;
    for tick in 0..85 {
        if tick == 44 {
            // Cover one end of the seven-cell opening. An existing funnel
            // must move one cell left, carrying the same swimmer with it.
            let stop = SourceGlyphSeed::from_char(1, 1, 39, 119, '#', [255; 3], true);
            strip.glyphs(std::slice::from_ref(&stop));
            w.sync_source_glyphs(120, 40, &[stop]);
        }
        w.step_ns(DT);
        assert!(swimmer(&w).live);
        rotation += swimmer(&w).spin * 0.016;
        let angle = swimmer(&w).spin_angle;
        assert!((angle - rotation).abs() < 0.0001);
        max_bank = max_bank.max(swimmer(&w).bank.abs());
        struggle |= swimmer(&w).mode == 6 && swimmer(&w).vel[0] < 0.;
        match tick {
            15 => strip.frame(&mut w, "Caught by the current"),
            26 => strip.frame(&mut w, "Fighting the pull"),
            34 => strip.frame(&mut w, "Turning"),
            40 => strip.frame(&mut w, "Rolling"),
            45 => strip.frame(&mut w, "Outlet moves left"),
            57 => strip.frame(&mut w, "Tumbling"),
            84 => strip.frame(&mut w, "Dazed"),
            _ => {}
        }
    }
    let spun = swimmer(&w).spin;
    let x = dots(&w).0;
    let dizzy = swimmer(&w).dizziness;
    eprintln!("vortex x={start}->{x}, rotation={rotation} rad, spin={spun}, dizziness={dizzy}, bank={max_bank}");
    let captured = swimmer(&w).spin_angle;
    assert!(captured > 2. * TAU);
    assert!(x < start && rotation > TAU && dizzy > 0.7);
    assert!(struggle && rotation > 2. * TAU && max_bank > 1.);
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
    assert!(d.spin_angle > captured + 0.5 && d.spin_angle < captured + 12. * 0.016 * spun);
    assert!(d.live && d.spin > 0. && d.spin < spun && d.dizziness > 0.4);
    strip.frame(&mut w, "Still turning after release");
    for _ in 0..260 {
        w.step_ns(DT);
    }
    let d = swimmer(&w);
    eprintln!("recovered: spin={}, dizziness={}", d.spin, d.dizziness);
    eprintln!(
        "final angle {}, mode={} vel={:?}",
        d.spin_angle, d.mode, d.vel
    );
    assert!(d.live && d.spin.abs() < 0.01 && d.dizziness < 0.05);
    let roll_error = d.spin_angle - (d.spin_angle / TAU).round() * TAU;
    assert!(roll_error.abs() < 0.05, "righting error {roll_error} rad");
    assert!(d.mode == 0 && d.vel[0] < -0.1, "swim away from the outlet");
    strip.frame(&mut w, "Steering restored");
    strip.finish();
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
        let mut strip = motion::Strip::new(if should_breach {
            "dolphin-thin-ice"
        } else {
            "dolphin-thick-ice"
        });
        strip.frame(&mut w, "Frozen surface");
        let mut bounced = false;
        let mut approached = false;
        let mut sought_opening = false;
        for frame in 0..110 {
            w.step_ns(5 * DT);
            let d = swimmer(&w);
            assert!(d.live);
            approached |= d.mode == 8 && d.vel[1] > 0.2;
            bounced |= approached && d.mode == 9 && d.vel[1] < -0.13;
            sought_opening |= bounced && d.mode == 10 && d.vel[0].abs() > 0.1;
            dived |= d.vel[1] < -0.08;
            peak = peak.max(56. - dots(&w).1);
            let caption = match (should_breach, frame) {
                (true, 48) => "Dive",
                (true, 55) => "Tail thrust",
                (true, 59) => "Rising",
                (true, 61) => "Fracture",
                (true, 64) => "Above the ice",
                (true, 68) => "Reentry",
                (true, 72) => "Two openings",
                (false, 35) => "Approach",
                (false, 39) => "Nosing upward",
                (false, 42) => "Contact",
                (false, 43) => "Rebound",
                (false, 46) => "Diving away",
                (false, 49) => "Beneath the lid",
                (false, 61) => "Seeking open water",
                _ => continue,
            };
            strip.frame(&mut w, caption);
        }
        let after = ice(&w);
        eprintln!("ice {cold}°C, {before} -> {after} dots, peak {peak:.2}");
        assert_eq!(peak > 8., should_breach);
        assert_eq!(before > after, should_breach);
        assert_eq!(sought_opening, !should_breach);
        strip.finish();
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
