//! RC2 Track 1 Acceptance Tests: `V09` (per-step rational clock catch-up `64 ms` vs `4 x 16 ms`
//! from tick `20`, fractional debt preservation, and monotonic sequenced pointer-sweep
//! integration across `30`, `250`, and `1,000 Hz`).
use crate::{
    EngineWorld, MaterialId, PointerSweepQueue, SequencedPointerSample, TimeDomain,
    MAX_PENDING_POINTER_SAMPLES,
};
use backmux_weather::{EnvironmentReport, SnowSeverity};
use fluitty_scene_api::{
    EffectPlan, OpKind, ParamValue, PlanBuilder, PointerPhase, Scene, SceneScope, SimTick,
    WorldConfig,
};

fn weather_graph() -> EffectPlan {
    let mut pb = PlanBuilder::new("weather-memory");
    let emit = pb.node("snow_emit", OpKind::EmitParticles);
    let step = pb.node("ballistic_step", OpKind::IntegrateBallistic);
    let deposit = pb.node("support_deposit", OpKind::MaterialDeposit);
    let thermal = pb.node("solar_thaw", OpKind::ThermalTransfer);
    let fluid = pb.node("meltwater_advect", OpKind::FluidAdvect);
    let density = pb.node("density_field", OpKind::ParticlesToDensity);
    let compose = pb.node("readability_compose", OpKind::BlendCompose);
    pb.param(emit, "rate_per_sec", ParamValue::Float(180.0))
        .param(thermal, "ambient_c", ParamValue::Float(-1.5))
        .connect(emit, step, "particles")
        .connect(step, deposit, "contacts")
        .connect(deposit, thermal, "pile")
        .connect(thermal, fluid, "melt")
        .connect(fluid, density, "water")
        .connect(density, compose, "layer")
        .connect_lagged(compose, thermal, "prev_coverage");
    pb.build()
}

#[test]
fn v09_per_step_rational_clock_64ms_matches_four_16ms_from_tick_20() {
    let mut batched = EngineWorld::new(WorldConfig {
        world_seed: 0x0909_2026,
        ..Default::default()
    });
    let mut separate = EngineWorld::new(WorldConfig {
        world_seed: 0x0909_2026,
        ..Default::default()
    });
    batched
        .install(weather_graph(), SceneScope::TerminalSurface(1))
        .expect("install batched");
    separate
        .install(weather_graph(), SceneScope::TerminalSurface(1))
        .expect("install separate");

    // Advance both worlds to tick 20.
    for _ in 0..20 {
        assert_eq!(batched.step_ns(16_000_000), 1);
        assert_eq!(separate.step_ns(16_000_000), 1);
    }
    assert_eq!(batched.primary_clock().current_tick, SimTick(20));
    assert_eq!(separate.primary_clock().current_tick, SimTick(20));

    // Single 64 ms catch-up call vs four separate 16 ms calls must evaluate ticks 21..=24.
    assert_eq!(batched.step_ns(64_000_000), 4);
    assert_eq!(
        batched.last_evaluated_ticks(),
        &[SimTick(21), SimTick(22), SimTick(23), SimTick(24)]
    );

    let mut sep_ticks = Vec::new();
    for _ in 0..4 {
        assert_eq!(separate.step_ns(16_000_000), 1);
        sep_ticks.extend_from_slice(separate.last_evaluated_ticks());
    }
    assert_eq!(
        sep_ticks,
        vec![SimTick(21), SimTick(22), SimTick(23), SimTick(24)]
    );
    assert_eq!(batched.primary_clock().current_tick, SimTick(24));
    assert_eq!(separate.primary_clock().current_tick, SimTick(24));
    assert_eq!(batched.sim_time_ns(), separate.sim_time_ns());
    assert_eq!(batched.state_hash(), separate.state_hash());
    assert_eq!(batched.ledger(), separate.ledger());

    // Exact fractional debt preservation across non-aligned sub-tick deltas.
    let mut c_split = TimeDomain::new(1, 16_000_000);
    let mut c_bulk = TimeDomain::new(1, 16_000_000);
    let mut split_steps = 0;
    for _ in 0..5 {
        split_steps += c_split.plan_steps_ns(10_000_000);
    }
    let bulk_steps = c_bulk.plan_steps_ns(50_000_000);
    assert_eq!(split_steps, 3);
    assert_eq!(bulk_steps, 3);
    assert_eq!(
        c_split.remainder_ns_numerator(),
        c_bulk.remainder_ns_numerator()
    );
}

fn build_drag_samples_hz(hz: u64, start_ns: u64, duration_ns: u64) -> Vec<SequencedPointerSample> {
    let dt_ns = 1_000_000_000 / hz;
    let mut out = Vec::new();
    let mut t = 0u64;
    let mut seq = 0u64;
    while t < duration_ns {
        let frac = (t as f64) / (duration_ns as f64);
        let col = (12.0 + 18.0 * frac) as f32;
        let phase = if t == 0 {
            PointerPhase::Down
        } else {
            PointerPhase::Drag
        };
        out.push(SequencedPointerSample {
            seq,
            time_ns: start_ns + t,
            button: 2,
            is_secondary: true,
            phase,
            col,
            row: 23.0,
            ..Default::default()
        });
        seq += 1;
        t = t.saturating_add(dt_ns);
    }
    out.push(SequencedPointerSample {
        seq,
        time_ns: start_ns + duration_ns,
        button: 2,
        is_secondary: true,
        phase: PointerPhase::Up,
        col: 30.0,
        row: 23.0,
        ..Default::default()
    });
    out
}

#[test]
fn v09_pointer_sweeps_30_250_1000_hz_and_batched_catchup_converge_with_zero_extra_steps() {
    let run_sweep = |hz: u64, batch_64ms: bool, inject_zero_time: bool| {
        let mut world = EngineWorld::new(WorldConfig {
            world_seed: 0x5509_0001,
            ..Default::default()
        });
        world.apply_environment_report(&EnvironmentReport {
            ambient_c: -3.0,
            snow_severity: SnowSeverity::Heavy,
            ..Default::default()
        });
        world
            .spawn_deterministic_particles(64, MaterialId(9), None)
            .expect("spawn unrelated particles");
        for _ in 0..80 {
            world.step_ns(16_000_000);
        }
        world.apply_environment_report(&EnvironmentReport {
            ambient_c: -3.0,
            snow_severity: SnowSeverity::Off,
            ..Default::default()
        });
        let unrelated_ball = world.throw_snowball(70.0, 12.0, -2.0, 1.0, 120.0);
        let base_tick = world.primary_clock().current_tick.0;
        let base_steps = world.snow_ref().hand_step_calls;
        let base_int_s = world.snow_ref().hand_integrated_s;
        let start_ns = world.sim_time_ns();

        let mut samples = build_drag_samples_hz(hz, start_ns, 384_000_000); // exact 24 x 16ms
        if inject_zero_time {
            samples.push(SequencedPointerSample {
                seq: 99_999,
                time_ns: start_ns + 192_000_000,
                button: 2,
                is_secondary: true,
                phase: PointerPhase::Drag,
                col: 21.0,
                row: 23.0,
                ..Default::default()
            });
        }
        world.feed_pointer_samples_ns(&samples);

        // Input ingestion MUST NEVER advance physics ticks or hand.step inline!
        assert_eq!(world.primary_clock().current_tick.0, base_tick);
        assert_eq!(world.snow_ref().hand_step_calls, base_steps);

        if batch_64ms {
            for _ in 0..6 {
                assert_eq!(world.step_ns(64_000_000), 4);
            }
        } else {
            for _ in 0..24 {
                assert_eq!(world.step_ns(16_000_000), 1);
            }
        }

        let elapsed_ticks = world.primary_clock().current_tick.0 - base_tick;
        let elapsed_hand_steps = world.snow_ref().hand_step_calls - base_steps;
        let elapsed_hand_s = world.snow_ref().hand_integrated_s - base_int_s;
        let dragged = world
            .snow_ref()
            .hand
            .balls
            .all
            .iter()
            .find(|b| b.id != u64::from(unrelated_ball))
            .expect("dragged snowball created");
        let far = world
            .snow_ref()
            .hand
            .balls
            .get(u64::from(unrelated_ball))
            .expect("unrelated snowball");
        (
            elapsed_ticks,
            elapsed_hand_steps,
            elapsed_hand_s,
            (dragged.x, dragged.z, dragged.mass),
            (
                far.x.to_bits(),
                far.z.to_bits(),
                far.vx.to_bits(),
                far.vz.to_bits(),
            ),
            world.state_hash(),
        )
    };

    let r30 = run_sweep(30, false, false);
    let r250 = run_sweep(250, false, false);
    let r1000 = run_sweep(1000, false, false);
    let r250_batched = run_sweep(250, true, false);
    let r250_zero_dt = run_sweep(250, false, true);

    for r in [&r30, &r250, &r1000, &r250_batched, &r250_zero_dt] {
        assert_eq!(r.0, 24, "exact 24 ticks elapsed across all sample rates");
        assert_eq!(r.1, 24, "exact 24 hand.step calls (zero extra drag steps)");
        assert!(
            (r.2 - 0.384).abs() < 1e-6,
            "exact 0.384 s integrated (got {})",
            r.2
        );
    }

    assert_eq!(r30.4, r250.4, "unrelated snowball identical 30 vs 250 Hz");
    assert_eq!(
        r250.4, r1000.4,
        "unrelated snowball identical 250 vs 1000 Hz"
    );
    assert_eq!(
        r30.5, r250.5,
        "unrelated ParticlePool identical 30 vs 250 Hz"
    );
    assert_eq!(
        r250.5, r1000.5,
        "unrelated ParticlePool identical 250 vs 1000 Hz"
    );

    // Batched 64 ms catch-up matches separate 16 ms ticks bit-for-bit.
    assert_eq!(r250.3 .0.to_bits(), r250_batched.3 .0.to_bits());
    assert_eq!(r250.3 .2.to_bits(), r250_batched.3 .2.to_bits());
    assert_eq!(r250.5, r250_batched.5);

    // Zero-time sample contributes zero elapsed time and preserves trajectory.
    assert!((r250.3 .0 - r250_zero_dt.3 .0).abs() < 1e-4);

    // 30 Hz, 250 Hz, and 1,000 Hz resampled sweeps produce equivalent swept ball motion.
    assert!(
        (r30.3 .0 - r1000.3 .0).abs() < 0.5,
        "30 Hz vs 1000 Hz ball x must match within 0.5 px ({} vs {})",
        r30.3 .0,
        r1000.3 .0
    );
    assert!(
        (r250.3 .0 - r1000.3 .0).abs() < 1e-3,
        "250 Hz vs 1000 Hz ball x must match tightly ({} vs {})",
        r250.3 .0,
        r1000.3 .0
    );
    let mass_rel = (r30.3 .2 - r1000.3 .2).abs() / r1000.3 .2.max(1.0);
    assert!(
        mass_rel < 0.02,
        "30 Hz vs 1000 Hz ball mass must match within 2% ({} vs {})",
        r30.3 .2,
        r1000.3 .2
    );
}

#[test]
fn v09_turnback_interior_sweep_preserved_and_queue_overflow_protects_ownership() {
    // 1. Interior turnback (Down x=2 @ 0ms, Drag x=80 @ 7ms, Drag x=2 @ 14ms) MUST NOT collapse
    //    to stationary x=2 inside [0, 16ms], and must still integrate exact dt == 0.016 s.
    let run_single_tick = |turnback: bool| {
        let mut world = EngineWorld::new(WorldConfig {
            world_seed: 0x0909_7777,
            ..Default::default()
        });
        world.apply_environment_report(&EnvironmentReport {
            ambient_c: -3.0,
            snow_severity: SnowSeverity::Heavy,
            ..Default::default()
        });
        for _ in 0..60 {
            world.step_ns(16_000_000);
        }
        world.apply_environment_report(&EnvironmentReport {
            ambient_c: -3.0,
            snow_severity: SnowSeverity::Off,
            ..Default::default()
        });
        let t0 = world.sim_time_ns();
        let base_int_s = world.snow_ref().hand_integrated_s;
        let samples = if turnback {
            vec![
                SequencedPointerSample {
                    seq: 0,
                    time_ns: t0,
                    button: 2,
                    is_secondary: true,
                    phase: PointerPhase::Down,
                    col: 2.0,
                    row: 23.0,
                    ..Default::default()
                },
                SequencedPointerSample {
                    seq: 1,
                    time_ns: t0 + 7_000_000,
                    button: 2,
                    is_secondary: true,
                    phase: PointerPhase::Drag,
                    col: 80.0,
                    row: 23.0,
                    ..Default::default()
                },
                SequencedPointerSample {
                    seq: 2,
                    time_ns: t0 + 14_000_000,
                    button: 2,
                    is_secondary: true,
                    phase: PointerPhase::Drag,
                    col: 2.0,
                    row: 23.0,
                    ..Default::default()
                },
            ]
        } else {
            vec![
                SequencedPointerSample {
                    seq: 0,
                    time_ns: t0,
                    button: 2,
                    is_secondary: true,
                    phase: PointerPhase::Down,
                    col: 2.0,
                    row: 23.0,
                    ..Default::default()
                },
                SequencedPointerSample {
                    seq: 1,
                    time_ns: t0 + 14_000_000,
                    button: 2,
                    is_secondary: true,
                    phase: PointerPhase::Drag,
                    col: 2.0,
                    row: 23.0,
                    ..Default::default()
                },
            ]
        };
        world.feed_pointer_samples_ns(&samples);
        assert_eq!(world.step_ns(16_000_000), 1);
        let dt_int = world.snow_ref().hand_integrated_s - base_int_s;
        let wakes = world.snow_ref().wakes.len();
        let speed = world.snow_ref().hand.speed;
        (dt_int, wakes, speed)
    };

    let (dt_turn, wakes_turn, speed_turn) = run_single_tick(true);
    let (dt_stat, wakes_stat, speed_stat) = run_single_tick(false);
    assert!(
        (dt_turn - 0.016).abs() < 1e-9,
        "turnback tick must integrate exact 16 ms ({dt_turn})"
    );
    assert!((dt_stat - 0.016).abs() < 1e-9);
    assert!(
        wakes_turn > wakes_stat && speed_turn > speed_stat + 50.0,
        "turnback sweep x2->x80->x2 must differ sharply from stationary x2 (wakes {wakes_turn} vs {wakes_stat}, speed {speed_turn} vs {speed_stat})"
    );

    // 2. Queue saturation MUST preserve Down and Up ownership transitions!
    let mut q = PointerSweepQueue::new();
    let total_drags = MAX_PENDING_POINTER_SAMPLES + 2000;
    let mut batch = Vec::with_capacity(total_drags + 2);
    batch.push(SequencedPointerSample {
        seq: 0,
        time_ns: 0,
        button: 2,
        is_secondary: true,
        phase: PointerPhase::Down,
        col: 10.0,
        row: 20.0,
        ..Default::default()
    });
    for i in 1..=total_drags {
        batch.push(SequencedPointerSample {
            seq: i as u64,
            time_ns: (i as u64) * 1000,
            button: 2,
            is_secondary: true,
            phase: PointerPhase::Drag,
            col: 10.0 + (i % 40) as f32,
            row: 20.0,
            ..Default::default()
        });
    }
    batch.push(SequencedPointerSample {
        seq: (total_drags + 1) as u64,
        time_ns: ((total_drags + 1) as u64) * 1000,
        button: 2,
        is_secondary: true,
        phase: PointerPhase::Up,
        col: 35.0,
        row: 20.0,
        ..Default::default()
    });
    q.push_batch_ns(&batch, 0);
    assert_eq!(q.pending_len(), MAX_PENDING_POINTER_SAMPLES);

    let slice = q.take_tick_slice(0, ((total_drags + 2) as u64) * 1000);
    assert_eq!(
        slice.events.len(),
        2,
        "both Down and Up ownership transitions must survive queue saturation"
    );
    assert_eq!(slice.events[0].phase, PointerPhase::Down);
    assert_eq!(slice.events[1].phase, PointerPhase::Up);
    assert!(slice.events[0].seq < slice.events[1].seq);
}
