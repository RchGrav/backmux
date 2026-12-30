//! RC2 Track E (`§7`, `§8`, `V14`) shared-`FluittyScheduler` multi-worker determinism &
//! stage-wide jitter conformance across all 6 named public demonstration workloads:
//! 1) `Weather Memory` (`weather_memory_plan` + `environmental_world_plan` blizzard/snowman/basin)
//! 2) `Living Type` (`living_type_showcase_plan` SVG tessellation + curl vortex + mid-edit + handoff)
//! 3) `Dual Surface` (`dual_surface_plan` Z-buffered 3D drum + curved XPBD UV terminal + UV pick)
//! 4) `Destructible Sand` (`destructible_sand_plan` + stationary sleeping bed + impact fracture)
//! 5) `Programmable Bytecode Transitions` (`burn` + `crt` + `decrypt` + `melt` + `scroll`)
//! 6) `Orbital Loom` (`orbital_loom_plan` SVG ring + 2D XPBD grid + harmonic bytecode VM + 3D)
#![forbid(unsafe_code)]

use backmux_weather::{
    breeze_plan, burn_transition_plan, crt_transition_plan, decrypt_transition_plan,
    destructible_sand_plan, dual_surface_plan, environmental_world_plan, living_type_showcase_plan,
    melt_transition_plan, orbital_loom_plan, ripple_plan, scroll_transition_plan, stone_stack,
    storm_plan, tidal_foundry_plan, weather_memory_plan, CloudGenus, EffectControls, FrontKind,
    SnowSeverity,
};
use fluitty_core::{
    splitmix64, EngineWorld as RuntimeWorld, MaterialBucket, MaterialId, SourceGlyphSeed,
};
use fluitty_host_adapter::HostOutputSession;
use fluitty_present::BraillePresenter;
use fluitty_render::RetainedCompositor;
use fluitty_scene_api::matter::MatterScene;
use fluitty_scene_api::{
    CellRecord, CellRect, ClusterTable, Command, ComposedCellFrame, DamageRun, EffectPlan,
    GlyphRef, OpKind, Osc8LinkTable, OutputProgress, ParamValue, PerformancePolicy, PointerPhase,
    PointerSample, Query, Scene, SceneScope, SemanticFlags, SessionId, SimTick, SourceRevision,
    SurfaceSourceRef, TerminalModeWant, TimeCursor, Vec2, Vec3, ViewProfile, ViewViewport,
    WorldConfig,
};
use fluitty_scheduler::{FluittyScheduler, SchedulerConfig};
use std::sync::Arc;
use std::thread;

fn src_rev(pane_id: u64, seq: u64) -> SourceRevision {
    SourceRevision {
        pane_id,
        buffer_epoch: 1,
        alt_screen: false,
        commit_seq: seq,
        output_seq: seq,
    }
}

fn glyph_cell(ch: char) -> CellRecord {
    CellRecord {
        glyph: GlyphRef::Scalar(ch),
        semantic: SemanticFlags(SemanticFlags::TEXT_GLYPH),
        ..CellRecord::default()
    }
}

fn attach_view(comp: &mut RetainedCompositor, pid: u64, rc: CellRect) -> SessionId {
    let (s, v, p) = (
        comp.alloc_session(),
        comp.alloc_view(),
        comp.alloc_surface(),
    );
    let cells = vec![CellRecord::default(); usize::from(rc.rows) * usize::from(rc.cols)];
    let vp = ViewViewport::pinned(rc.cols, rc.rows);
    comp.publish_session_full(
        s,
        rc.rows,
        rc.cols,
        src_rev(pid, 1),
        cells,
        ClusterTable::new(),
    );
    comp.bind(v, s, TimeCursor::Live, vp).unwrap();
    comp.surface(p, None, rc, 1).unwrap();
    comp.set_surface_source(p, SurfaceSourceRef::View(v))
        .unwrap();
    s
}

fn seed_line(pid: u64, r: u16, c0: u16, text: &str) -> Vec<SourceGlyphSeed> {
    text.chars()
        .enumerate()
        .map(|(i, ch)| {
            SourceGlyphSeed::from_char(pid, 1, r, c0 + i as u16, ch, [220, 238, 255], true)
        })
        .collect()
}

fn scope_band(mut p: EffectPlan, r0: u16, r1: u16, dur: i64) -> EffectPlan {
    for n in &mut p.nodes {
        if matches!(n.op, OpKind::LiveRegion | OpKind::CaptureOnEvent) {
            n.params.insert("pane_id".into(), ParamValue::Int(1));
            n.params
                .insert("row_start".into(), ParamValue::Int(i64::from(r0)));
            n.params
                .insert("row_end".into(), ParamValue::Int(i64::from(r1)));
        } else if n.params.contains_key("duration_ms") {
            n.params.insert("duration_ms".into(), ParamValue::Int(dur));
        } else if matches!(n.op, OpKind::GuideToTargets | OpKind::ParticlesToText) {
            n.params.insert("return_ms".into(), ParamValue::Int(dur));
        }
    }
    p
}

fn present_cells(
    out: &mut HostOutputSession,
    rev: u64,
    grid: (u16, u16),
    cells: &[CellRecord],
    dmg: Option<&[DamageRun]>,
) -> Vec<u8> {
    let (cl, ln) = (ClusterTable::new(), Osc8LinkTable::new());
    let f = ComposedCellFrame {
        revision: rev,
        rows: grid.0,
        cols: grid.1,
        cells,
        clusters: &cl,
        links: &ln,
        row_lineage: &[],
        protected_layers: &[],
    };
    let slice = out
        .present_clean_frame(&f, dmg, &TerminalModeWant::default())
        .unwrap();
    let (bid, wire) = (slice.batch_id, slice.bytes.to_vec());
    if bid != 0 {
        out.on_output_progress(OutputProgress::WriteAccepted {
            endpoint_id: 1,
            epoch: 1,
            batch_id: bid,
            bytes_written: wire.len(),
            batch_complete: true,
        });
    }
    wire
}

fn fold_digest(prev: u64, step: usize, sim_h: u64, cells: &[CellRecord], wire: &[u8]) -> u64 {
    let mut h = splitmix64(prev ^ ((step as u64) + 1) ^ sim_h ^ (cells.len() as u64));
    for (idx, c) in cells.iter().enumerate() {
        if let GlyphRef::Scalar(ch) = c.glyph {
            let rgb = (u64::from(c.fg.rgb[0]) << 16)
                | (u64::from(c.fg.rgb[1]) << 8)
                | u64::from(c.fg.rgb[2]);
            h = splitmix64(h ^ u64::from(ch as u32) ^ (rgb << 24) ^ ((idx as u64) << 4));
        }
    }
    wire.iter()
        .fold(h, |acc, &b| splitmix64(acc ^ u64::from(b)))
}

fn run_demo_rolling_digest(kind: u8, workers: usize, jitter: bool) -> (u64, u64) {
    let (cols, rows, seed) = (160u16, 48u16, 20261229u64);
    let sched = Arc::new(FluittyScheduler::new(SchedulerConfig {
        workers: workers.max(1) as u16,
        policy: PerformancePolicy::Uncapped,
        min_parallel_items: 2,
        thread_name_prefix: "fluitty-test".into(),
    }));
    if jitter {
        sched.set_debug_jitter_seed(Some(seed ^ 0xCAFE_BABE_1234_5678));
    }
    let wcfg = WorldConfig {
        world_seed: seed,
        max_particles: 131_072,
        worker_threads: workers.max(1) as u16,
        policy: PerformancePolicy::Uncapped,
        ..WorldConfig::default()
    };
    let mut world = RuntimeWorld::with_scheduler(wcfg, Arc::clone(&sched));
    world.set_viewport(cols, rows);
    let mut comp = RetainedCompositor::with_scheduler(rows, cols, Arc::clone(&sched));
    comp.enable_subpixel_effects(2, 4).unwrap();
    let sa = attach_view(&mut comp, 1, CellRect::new(0, 0, rows, cols));

    match kind {
        0 => {
            world
                .install(weather_memory_plan(), SceneScope::TerminalSurface(1))
                .unwrap();
            world
                .install(environmental_world_plan(), SceneScope::PersistentWorld(1))
                .unwrap();
            let mut r = world.environment_report();
            (r.snow_severity, r.front_kind, r.cloud_genus) = (
                SnowSeverity::Blizzard,
                FrontKind::CycloneBand,
                CloudGenus::Cumulonimbus,
            );
            world.apply_environment_report(&r);
            world.spawn_snowman(0.32);
            MatterScene::execute(&mut world, stone_stack(96.0));
            world.throw_snowball(24.0, 16.0, 14.0, -4.0, 180.0);
        }
        1 => {
            world.sync_source_glyphs(cols, rows, &seed_line(1, 6, 8, "LIVING-TYPE-SVG-RC2"));
            let p = scope_band(living_type_showcase_plan(), 4, 12, 160);
            world.install(p, SceneScope::TerminalSurface(1)).unwrap();
        }
        2 => {
            world.sync_pane_glyphs(1, 80, 48, &seed_line(1, 4, 4, "DRUM-SURFACE-ONE"));
            world.sync_pane_glyphs(2, 80, 48, &seed_line(2, 8, 6, "CURVED-SURFACE-TWO"));
            world
                .install(dual_surface_plan(), SceneScope::TerminalSurface(1))
                .unwrap();
        }
        3 => {
            world.sync_source_glyphs(cols, rows, &seed_line(1, 14, 10, "SAND-FRACTURE-LEDGE"));
            world
                .install(destructible_sand_plan(), SceneScope::TerminalSurface(1))
                .unwrap();
            world
                .pool_mut()
                .seed_dormant_bodies(8_192, MaterialId(2), Some(rows - 2))
                .unwrap();
            world.ledger_mut().import(MaterialBucket::OnSupports, 8_192);
            let mut dorm = Vec::new();
            world.collect_dormant_subpixel_samples(&mut dorm);
            comp.commit_stationary_subpixel_samples(&dorm).unwrap();
        }
        4 => {
            let seeds: Vec<_> = (0..5u16)
                .flat_map(|b| seed_line(1, 2 + b * 6, 6, "PORTABLE-BYTECODE-VM-RC2"))
                .collect();
            world.sync_source_glyphs(cols, rows, &seeds);
            for (b, plan) in [
                burn_transition_plan(),
                crt_transition_plan(),
                decrypt_transition_plan(),
                melt_transition_plan(),
                scroll_transition_plan(),
            ]
            .into_iter()
            .enumerate()
            {
                let r0 = 2 + (b as u16) * 6;
                let sp = scope_band(plan, r0, r0 + 4, 160);
                world.install(sp, SceneScope::TerminalSurface(1)).unwrap();
            }
        }
        _ => {
            world
                .install(orbital_loom_plan(), SceneScope::TerminalSurface(1))
                .unwrap();
            world
                .install(tidal_foundry_plan(), SceneScope::TerminalSurface(1))
                .unwrap();
            for wp in [ripple_plan(), breeze_plan(), storm_plan()] {
                world.install(wp, SceneScope::TerminalSurface(1)).unwrap();
            }
        }
    }
    world
        .spawn_deterministic_particles(8_192, MaterialId(1), (kind == 3).then_some(rows / 2))
        .unwrap();
    comp.commit(1);
    let mut out = HostOutputSession::with_scheduler(
        ViewProfile {
            rows,
            cols,
            endpoint_id: 1,
            epoch: 1,
            ..ViewProfile::default()
        },
        PerformancePolicy::Uncapped,
        Arc::clone(&sched),
    );
    let _ = present_cells(
        &mut out,
        1,
        (rows, cols),
        comp.committed_frame().cells,
        None,
    );
    sched.reset_telemetry();

    let (braille, mut samples, mut rolling) = (
        BraillePresenter,
        Vec::with_capacity(16_384),
        splitmix64(seed),
    );
    for step in 0..12usize {
        let (seq, col) = ((step + 2) as u64, (step as u16) + 2);
        let ch = if step == 6 { '!' } else { 'm' };
        comp.publish_session_span(sa, src_rev(1, seq), rows - 2, col, &[glyph_cell(ch)], None)
            .unwrap();
        if kind == 0 && step % 4 == 0 {
            world.feed_pointer_samples(&[PointerSample {
                button: 2,
                is_secondary: true,
                phase: PointerPhase::Move,
                col: (step * 6) as f32,
                row: 18.0,
                timestamp_ms: ((step + 1) * 16) as u64,
            }]);
        } else if kind == 1 && step == 5 {
            world.sync_source_glyphs(cols, rows, &seed_line(1, 9, 14, "MID-EDIT-NEW-TARGET!"));
            world.invalidate_pane_source(1, Some(1));
        } else if kind == 3 && step == 4 {
            let q = Query {
                center: Vec3::new(30.0, 1.5, 0.0),
                radius: 18.0,
                limit: 512,
            };
            let _ = world.impulse_material(q, MaterialId(2), Vec3::new(4.0, 10.0, 0.0));
            let cmd = Command::ApplyImpulse {
                center: Vec3::new(45.0, 12.0, 0.0),
                radius: 30.0,
                impulse: Vec3::new(5.0, -14.0, 0.0),
            };
            let _ = world.transact(SimTick(world.primary_clock().current_tick.0), &[cmd]);
            let mut dorm = Vec::new();
            world.collect_dormant_subpixel_samples(&mut dorm);
            comp.commit_stationary_subpixel_samples(&dorm).unwrap();
        }
        world.step_ns(16_000_000);
        assert!(world.ledger().verify_closure() && world.telemetry().last_step_sleeper_visits == 0);
        if kind == 2 {
            assert!(world
                .pick_mesh_at_ndc(Vec2::new(-0.35, 0.0), None)
                .is_some());
            assert!(world.pick_mesh_at_ndc(Vec2::new(0.35, 0.0), None).is_some());
        }
        world.collect_active_subpixel_samples(&mut samples);
        comp.set_glyph_leases(&world.active_auto_leases());
        let fx_runs = comp.sync_active_subpixel_samples(&samples).unwrap();
        let rep = comp.commit(seq);
        let mut wire = present_cells(
            &mut out,
            seq,
            (rows, cols),
            comp.committed_frame().cells,
            Some(&rep.damage_runs),
        );
        let cv = comp.subpixel_canvas().unwrap().view();
        wire.extend_from_slice(&braille.encode_dirty_with_scheduler(cv, &fx_runs, &sched));
        rolling = fold_digest(
            rolling,
            step,
            world.state_hash(),
            comp.committed_frame().cells,
            &wire,
        );
    }
    if matches!(kind, 1 | 4) {
        assert!(world.active_auto_leases().is_empty());
    }
    (rolling, sched.telemetry().scheduled_jobs)
}

#[test]
fn v14_all_six_public_demos_match_across_1w_2w_nw_and_stage_wide_jitter() {
    let n_avail = thread::available_parallelism()
        .map_or(4, |n| n.get())
        .max(4);
    for kind in 0..6u8 {
        let (d_1w, jobs_1w) = run_demo_rolling_digest(kind, 1, false);
        let (d_2w, jobs_2w) = run_demo_rolling_digest(kind, 2, false);
        let (d_nw, jobs_nw) = run_demo_rolling_digest(kind, n_avail, false);
        let (d_jit, jobs_jit) = run_demo_rolling_digest(kind, n_avail, true);
        assert!(jobs_1w == 0 && jobs_2w > 0 && jobs_nw > 0 && jobs_jit > 0);
        assert_eq!(
            (d_1w, d_1w, d_1w),
            (d_2w, d_nw, d_jit),
            "kind={kind} digest drift"
        );
    }
}

#[test]
fn state_hash_distinguishes_physical_stone_stack_positions_and_matches_across_workers() {
    let build = |x: f32, workers: u16| {
        let mut w = RuntimeWorld::new(WorldConfig {
            world_seed: 20261229,
            worker_threads: workers,
            policy: PerformancePolicy::Uncapped,
            ..WorldConfig::default()
        });
        w.set_viewport(100, 30);
        MatterScene::execute(&mut w, stone_stack(x));
        let h0 = w.state_hash();
        for _ in 0..8 {
            w.step_ns(16_000_000);
        }
        (h0, w.state_hash())
    };
    let (h30_0, h30_8_1w) = build(30.0, 1);
    let (h100_0, h100_8_1w) = build(100.0, 1);
    let (h30_0_4w, h30_8_4w) = build(30.0, 4);
    assert_ne!(
        h30_0, h100_0,
        "stone_stack(30.0) vs stone_stack(100.0) must produce distinct state_hash"
    );
    assert_ne!(h30_8_1w, h100_8_1w);
    assert_eq!((h30_0, h30_8_1w), (h30_0_4w, h30_8_4w));
}
