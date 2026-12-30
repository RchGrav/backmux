//! E5 (#195): Natural snowfall settling decay (~82.5 s tall-viewport travel time),
//! paced 60 Hz `PerformancePolicy::Auto` CPU & wakeup optimization, global visibility
//! toggle, weather-transition stock survival, and material-selective plowing.
use backmux_weather::{
    pointer_selective_plow_plan, EffectControls, EnvironmentReport, SnowSeverity,
};
use fluitty_core::{EngineWorld, SequencedPointerSample};
use fluitty_host_adapter::{FluittyScheduler, HostEngineSession};
use fluitty_scene_api::{
    CellRecord, ClusterTable, Command, ComposedCellFrame, GlyphRef, Osc8LinkTable, OutputProgress,
    PerformancePolicy, PlayableBounds, PointerPhase, ProtocolKind, Scene, SceneScope, SimTick,
    TerminalModeWant, ViewProfile, WorldConfig,
};
use std::sync::Arc;
use std::time::Instant;

fn blank_frame(rows: u16, cols: u16) -> (Vec<CellRecord>, ClusterTable, Osc8LinkTable) {
    let mut cells = vec![CellRecord::default(); usize::from(rows) * usize::from(cols)];
    for c in &mut cells {
        c.glyph = GlyphRef::Scalar(' ');
        c.width = 1;
    }
    (cells, ClusterTable::new(), Osc8LinkTable::new())
}

fn bed_mass(session: &HostEngineSession) -> f64 {
    session
        .world()
        .material_state()
        .bed
        .as_ref()
        .map_or(0.0, |b| b.stock.iter().map(|c| f64::from(c.mass)).sum())
}

fn make_session(
    rows: u16,
    cols: u16,
    policy: PerformancePolicy,
    workers: u16,
) -> (HostEngineSession, Arc<FluittyScheduler>) {
    let profile = ViewProfile {
        endpoint_id: 1,
        epoch: 1,
        rows,
        cols,
        preferred_protocol: ProtocolKind::AnsiCell,
        supported_protocols: vec![ProtocolKind::AnsiCell],
        ..Default::default()
    };
    let sched = Arc::new(FluittyScheduler::from_policy(workers, policy));
    let mut session = HostEngineSession::with_scheduler(
        1,
        profile,
        WorldConfig {
            world_seed: 0xE500_0001,
            policy,
            worker_threads: workers,
            ..Default::default()
        },
        Arc::clone(&sched),
    )
    .expect("create HostEngineSession");
    session.set_ground_bounds(Some(PlayableBounds {
        row_start: 1,
        row_end: rows.saturating_sub(1),
        col_start: 0,
        col_end: cols,
    }));
    (session, sched)
}

#[test]
fn e5_natural_snowfall_decay_curve_tall_viewport_quiescence_and_weather_survival() {
    // Tall 120x70 viewport (h ~= 68 * 16 = 1088 px; slowest flake at Off velocity=0.90
    // falls at 15.0 * 0.90 = 13.5 px/s -> ~80.6 s travel time!).
    let (rows, cols) = (70u16, 120u16);
    let (mut session, sched) = make_session(rows, cols, PerformancePolicy::Auto, 4);
    let (cells, clusters, links) = blank_frame(rows, cols);
    let want = TerminalModeWant::default();

    // 1. Run Blizzard for 8 seconds (500 x 16ms) to populate airborne sky + settled stock.
    session.apply_environment_report(&EnvironmentReport {
        ambient_c: -4.0,
        wind_x: 0.85,
        snow_severity: SnowSeverity::Blizzard,
        precip_rate_scale: 1.0,
        ..Default::default()
    });
    for _ in 0..500 {
        session.step_ns(16_000_000);
    }
    let active_at_cut = session.world().material_state().tracers.len();
    assert!(
        active_at_cut > 50,
        "expected active airborne flakes at cut ({active_at_cut})"
    );

    // 2. Cut emission (`Ctrl-Space e o` -> SnowSeverity::Off, precip_rate_scale = 0).
    //    Flakes MUST keep natural fall speed (~80 s tall viewport) and settle cleanly.
    session.apply_environment_report(&EnvironmentReport {
        ambient_c: -4.0,
        wind_x: 0.0,
        snow_severity: SnowSeverity::Off,
        precip_rate_scale: 0.0,
        ..Default::default()
    });
    let t_start = Instant::now();
    let jobs_start = sched.telemetry().scheduled_jobs;
    let mut total_bytes = 0usize;
    let mut decay_secs = 0.0f64;
    let mut active_at_10s = None;
    let mut active_at_40s = None;
    let mut rev = 1u64;

    // Step at 60 Hz (16 ms) until natural quiescence (cap 120 s = 7500 ticks).
    for tick in 1..=7500u32 {
        session.step_ns(16_000_000);
        if tick % 10 == 0 || session.next_deadline_ns().is_none() {
            rev += 1;
            let frame = ComposedCellFrame {
                revision: rev,
                rows,
                cols,
                cells: &cells,
                clusters: &clusters,
                links: &links,
                row_lineage: &[],
                protected_layers: &[],
            };
            let (batch_id, nbytes) = {
                let slice = session
                    .present_composed(&frame, Some(&[]), &want)
                    .expect("present");
                (slice.batch_id, slice.bytes.len())
            };
            total_bytes += nbytes;
            if batch_id > 0 {
                session
                    .output_mut()
                    .on_output_progress(OutputProgress::WriteAccepted {
                        endpoint_id: 1,
                        epoch: 1,
                        batch_id,
                        bytes_written: nbytes,
                        batch_complete: true,
                    });
            }
        }
        let sec = f64::from(tick) * 0.016;
        if tick == 625 {
            active_at_10s = Some(session.world().material_state().tracers.len());
        }
        if tick == 2500 {
            active_at_40s = Some(session.world().material_state().tracers.len());
        }
        if session.next_deadline_ns().is_none()
            && session.world().material_state().tracers.is_empty()
        {
            decay_secs = sec;
            break;
        }
    }
    let decay_cpu_ms = t_start.elapsed().as_secs_f64() * 1000.0;
    let decay_jobs = sched.telemetry().scheduled_jobs - jobs_start;
    let final_mass = bed_mass(&session);

    // Natural settling MUST NOT artificially fast-forward (must still have flakes at 10 s
    // and complete naturally within the ~35..115 s tall-viewport physical envelope).
    assert!(
        active_at_10s.unwrap_or(0) > 0,
        "flakes must still be falling naturally at 10 s on a 70-row viewport"
    );
    assert!(
        (35.0..=115.0).contains(&decay_secs),
        "expected natural tall-viewport settling in 35..=115 s, got {decay_secs:.2} s (at 40s={active_at_40s:?})"
    );
    assert!(
        final_mass > 0.0,
        "settled snow bed stock must persist after emission cut"
    );

    // 3. Once at rest: ZERO recurring simulation jobs, ZERO frames, ZERO bytes!
    let jobs_rest = sched.telemetry().scheduled_jobs;
    assert_eq!(
        session.next_deadline_ns(),
        None,
        "must report no deadline at rest"
    );
    for _ in 0..30 {
        session.step_ns(16_000_000);
        rev += 1;
        let frame = ComposedCellFrame {
            revision: rev,
            rows,
            cols,
            cells: &cells,
            clusters: &clusters,
            links: &links,
            row_lineage: &[],
            protected_layers: &[],
        };
        let slice = session
            .present_composed(&frame, Some(&[]), &want)
            .expect("present at rest");
        assert_eq!(slice.bytes.len(), 0, "must emit 0 bytes at rest");
    }
    assert_eq!(
        sched.telemetry().scheduled_jobs,
        jobs_rest,
        "must schedule 0 worker jobs at rest"
    );

    // 4. Global visibility toggle hides presentation immediately without losing stock!
    session.set_effects_visible(false);
    assert!(!session.effects_visible());
    rev += 1;
    let frame = ComposedCellFrame {
        revision: rev,
        rows,
        cols,
        cells: &cells,
        clusters: &clusters,
        links: &links,
        row_lineage: &[],
        protected_layers: &[],
    };
    let hidden_flush = session
        .present_composed(&frame, None, &want)
        .expect("present hidden");
    assert!(
        !hidden_flush.bytes.contains(&0xE2),
        "hidden presentation must emit clean frame without Braille"
    );
    assert!(
        (bed_mass(&session) - final_mass).abs() < 1e-6,
        "visibility toggle must preserve physical bed stock"
    );
    session.set_effects_visible(true);

    // 5. Weather transition (Off -> Light -> Off) preserves existing old snow stock!
    session.apply_environment_report(&EnvironmentReport {
        ambient_c: -2.0,
        wind_x: 0.1,
        snow_severity: SnowSeverity::Light,
        precip_rate_scale: 0.5,
        ..Default::default()
    });
    session.step_ns(16_000_000);
    assert!(
        bed_mass(&session) >= final_mass - 1e-6,
        "old snow stock must survive weather transition"
    );

    eprintln!(
        "E5_DECAY_METRICS: active_at_cut={active_at_cut} active_at_10s={active_at_10s:?} \
         active_at_40s={active_at_40s:?} settled_at_s={decay_secs:.2} \
         decay_wall_ms={decay_cpu_ms:.2} decay_jobs={decay_jobs} bytes={total_bytes} \
         final_bed_mass={final_mass:.1}"
    );
}

#[test]
fn e5_auto_policy_avoids_light_frame_worker_wakeups_on_paced_blizzard_and_tail() {
    let measure = |policy: PerformancePolicy| -> (u64, u64, f64, f64) {
        let (rows, cols) = (30u16, 100u16);
        let (mut session, sched) = make_session(rows, cols, policy, 4);
        let (cells, clusters, links) = blank_frame(rows, cols);
        let want = TerminalModeWant::default();
        session.apply_environment_report(&EnvironmentReport {
            ambient_c: -4.0,
            wind_x: 0.85,
            snow_severity: SnowSeverity::Blizzard,
            precip_rate_scale: 1.0,
            ..Default::default()
        });
        let mut rev = 1u64;
        for _ in 0..60 {
            session.step_ns(16_000_000);
        }
        // Prime initial full-frame baseline before measuring steady-state paced 60 Hz loop.
        rev += 1;
        let init_frame = ComposedCellFrame {
            revision: rev,
            rows,
            cols,
            cells: &cells,
            clusters: &clusters,
            links: &links,
            row_lineage: &[],
            protected_layers: &[],
        };
        let (init_bid, init_bytes) = {
            let s = session.present_composed(&init_frame, None, &want).unwrap();
            (s.batch_id, s.bytes.len())
        };
        if init_bid > 0 {
            session
                .output_mut()
                .on_output_progress(OutputProgress::WriteAccepted {
                    endpoint_id: 1,
                    epoch: 1,
                    batch_id: init_bid,
                    bytes_written: init_bytes,
                    batch_complete: true,
                });
        }
        // Measure 120 steady-state paced 60 Hz blizzard frames (2.0 s).
        let j0 = sched.telemetry().scheduled_jobs;
        let t0 = Instant::now();
        for _ in 0..120 {
            session.step_ns(16_000_000);
            rev += 1;
            let frame = ComposedCellFrame {
                revision: rev,
                rows,
                cols,
                cells: &cells,
                clusters: &clusters,
                links: &links,
                row_lineage: &[],
                protected_layers: &[],
            };
            let (batch_id, nbytes) = {
                let s = session.present_composed(&frame, Some(&[]), &want).unwrap();
                (s.batch_id, s.bytes.len())
            };
            if batch_id > 0 {
                session
                    .output_mut()
                    .on_output_progress(OutputProgress::WriteAccepted {
                        endpoint_id: 1,
                        epoch: 1,
                        batch_id,
                        bytes_written: nbytes,
                        batch_complete: true,
                    });
            }
        }
        let bliz_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let bliz_jobs = sched.telemetry().scheduled_jobs - j0;

        // Cut emission and measure 120 paced airborne-tail frames.
        session.apply_environment_report(&EnvironmentReport {
            ambient_c: -4.0,
            wind_x: 0.0,
            snow_severity: SnowSeverity::Off,
            precip_rate_scale: 0.0,
            ..Default::default()
        });
        let j1 = sched.telemetry().scheduled_jobs;
        let t1 = Instant::now();
        for _ in 0..120 {
            session.step_ns(16_000_000);
            rev += 1;
            let frame = ComposedCellFrame {
                revision: rev,
                rows,
                cols,
                cells: &cells,
                clusters: &clusters,
                links: &links,
                row_lineage: &[],
                protected_layers: &[],
            };
            let (batch_id, nbytes) = {
                let s = session.present_composed(&frame, Some(&[]), &want).unwrap();
                (s.batch_id, s.bytes.len())
            };
            if batch_id > 0 {
                session
                    .output_mut()
                    .on_output_progress(OutputProgress::WriteAccepted {
                        endpoint_id: 1,
                        epoch: 1,
                        batch_id,
                        bytes_written: nbytes,
                        batch_complete: true,
                    });
            }
        }
        let tail_ms = t1.elapsed().as_secs_f64() * 1000.0;
        let tail_jobs = sched.telemetry().scheduled_jobs - j1;
        (bliz_jobs, tail_jobs, bliz_ms, tail_ms)
    };

    let (auto_bliz_jobs, auto_tail_jobs, auto_bliz_ms, auto_tail_ms) =
        measure(PerformancePolicy::Auto);
    let (manual_bliz_jobs, manual_tail_jobs, manual_bliz_ms, manual_tail_ms) =
        measure(PerformancePolicy::Manual {
            fps_cap: 60.0,
            cpu_budget_pct: 100,
            workers: 4,
        });

    eprintln!(
        "E5_PACED_60HZ_CPU: Auto(bliz_jobs={auto_bliz_jobs} tail_jobs={auto_tail_jobs} \
         bliz_ms={auto_bliz_ms:.2} tail_ms={auto_tail_ms:.2}) vs \
         Manual4(bliz_jobs={manual_bliz_jobs} tail_jobs={manual_tail_jobs} \
         bliz_ms={manual_bliz_ms:.2} tail_ms={manual_tail_ms:.2})"
    );
    assert_eq!(
        auto_bliz_jobs, 0,
        "Auto must keep light 100x30 paced blizzard inline without waking 4 Rayon workers"
    );
    assert_eq!(
        auto_tail_jobs, 0,
        "Auto must keep airborne tail inline without waking 4 Rayon workers"
    );
    assert!(
        manual_bliz_jobs > 0,
        "Manual(4) comparison baseline should exercise parallel worker dispatch"
    );
}

#[test]
fn e5_material_selective_plowing_leaves_unrelated_material_dormant_and_conserved() {
    let mut world = EngineWorld::new(WorldConfig {
        world_seed: 0xE500_0002,
        ..Default::default()
    });
    // Seed 20 dormant snow grains (MaterialId(1)) AND 20 unrelated dormant grains (MaterialId(9))
    // at the exact same location (col=40, y=0 on floor) using public `Scene::transact`.
    world
        .transact(
            SimTick(0),
            &[
                Command::DepositAt {
                    material: 1,
                    x: 40.0,
                    z: 0.0,
                    quanta: 20,
                },
                Command::DepositAt {
                    material: 9,
                    x: 40.0,
                    z: 0.0,
                    quanta: 20,
                },
            ],
        )
        .expect("deposit two materials");
    assert_eq!(world.pool().dormant_count(), 40);

    // Install declarative selective plow targeting ONLY MaterialId(1).
    let plan = pointer_selective_plow_plan(1);
    world
        .install(plan, SceneScope::TerminalSurface(1))
        .expect("install");

    // Sweep secondary pointer across (col=36..44, row=24 -> floor y=0).
    world.feed_pointer_samples_ns(&[
        SequencedPointerSample {
            seq: 1,
            time_ns: 1_000_000,
            button: 2,
            is_secondary: true,
            phase: PointerPhase::Down,
            col: 38.0,
            row: 24.0,
            ..Default::default()
        },
        SequencedPointerSample {
            seq: 2,
            time_ns: 10_000_000,
            button: 2,
            is_secondary: true,
            phase: PointerPhase::Drag,
            col: 42.0,
            row: 24.0,
            ..Default::default()
        },
    ]);
    world.step_ns(16_000_000);

    // MaterialId(1) grains must be woken & plowed into Airborne; MaterialId(9) must stay
    // 100% dormant (20 dormant particles) and total quanta conserved at 40!
    assert_eq!(
        world.pool().dormant_count(),
        20,
        "only MaterialId(9) should remain dormant after plowing MaterialId(1)"
    );
    assert_eq!(world.pool().active_count(), 20);
    assert_eq!(world.ledger().on_supports, 20);
    assert_eq!(world.ledger().airborne, 20);
    assert_eq!(world.ledger().ending_total(), 40);
    assert!(world.ledger().verify_closure());
}
