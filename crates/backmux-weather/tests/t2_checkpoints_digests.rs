//! T2 (#189): Deterministic keyed RNG, canonical package/simulation digests independent of
//! viewer/protocol output, and bit-exact pre-boundary vs post-boundary checkpoints (`§T1`/`§T2`).
use backmux_weather::{
    pointer_selective_plow_plan, EffectControls, EnvironmentReport, SnowSeverity,
};
use fluitty_core::EngineWorld;
use fluitty_host_adapter::HostEngineSession;
use fluitty_scene_api::{
    BoundaryCutPhase, Command, KeyedRng, OpKind, PackageDigest, ParamValue, PerformancePolicy,
    PlanBuilder, ProtocolKind, Query, Scene, SceneScope, SimTick, Vec3, ViewProfile, WorldConfig,
};

#[test]
fn t2_keyed_rng_package_digests_and_viewer_independent_simulation_digest() {
    // 1. Keyed RNG streams are independent of access order across entities.
    let mut a1 = KeyedRng::keyed(0xCAFE, "snow", 1);
    let mut b1 = KeyedRng::keyed(0xCAFE, "snow", 2);
    let mut b2 = KeyedRng::keyed(0xCAFE, "snow", 2);
    let mut a2 = KeyedRng::keyed(0xCAFE, "snow", 1);
    let seq_a1 = [a1.next_u64(), a1.next_u64(), a1.next_u64()];
    let seq_b1 = [b1.next_u64(), b1.next_u64(), b1.next_u64()];
    let seq_b2 = [b2.next_u64(), b2.next_u64(), b2.next_u64()];
    let seq_a2 = [a2.next_u64(), a2.next_u64(), a2.next_u64()];
    assert_eq!(seq_a1, seq_a2);
    assert_eq!(seq_b1, seq_b2);
    assert_ne!(seq_a1, seq_b1);

    // 2. PackageDigest is invariant to cosmetic name/label renames, sensitive to parameters.
    let mut p1 = pointer_selective_plow_plan(1);
    let mut p2 = pointer_selective_plow_plan(1);
    p2.name = "renamed-package".into();
    p2.nodes[0].label = "renamed-node".into();
    let p3 = pointer_selective_plow_plan(2);
    assert_eq!(
        PackageDigest::from_plan(&p1).digest,
        PackageDigest::from_plan(&p2).digest
    );
    assert_ne!(
        PackageDigest::from_plan(&p1).digest,
        PackageDigest::from_plan(&p3).digest
    );
    p1.name = "still-same".into();
    assert_eq!(
        PackageDigest::from_plan(&p1).digest,
        PackageDigest::from_plan(&p2).digest
    );

    // 3. Simulation digest validates identically across different viewers/protocols/visibility!
    let run_viewer = |proto: ProtocolKind, endpoint: u64, visible: bool| {
        let mut session = HostEngineSession::new(
            1,
            ViewProfile {
                endpoint_id: endpoint,
                epoch: endpoint,
                rows: 24,
                cols: 80,
                preferred_protocol: proto,
                supported_protocols: vec![proto],
                ..Default::default()
            },
            WorldConfig {
                world_seed: 0x7200_0003,
                policy: PerformancePolicy::Auto,
                ..Default::default()
            },
        )
        .expect("session");
        session.set_effects_visible(visible);
        session.apply_environment_report(&EnvironmentReport {
            ambient_c: -3.0,
            wind_x: 0.4,
            snow_severity: SnowSeverity::Heavy,
            precip_rate_scale: 1.0,
            ..Default::default()
        });
        for _ in 0..10 {
            session.step_ns(16_000_000);
        }
        session.simulation_digest()
    };
    let d_ansi = run_viewer(ProtocolKind::AnsiCell, 1, true);
    let d_kitty = run_viewer(ProtocolKind::KittyGraphics, 9, true);
    let d_hidden = run_viewer(ProtocolKind::AnsiCell, 5, false);
    assert_eq!(
        d_ansi, d_kitty,
        "simulation digest must be viewer/protocol independent"
    );
    assert_eq!(
        d_ansi, d_hidden,
        "simulation digest must be visibility independent"
    );
}

#[test]
fn t2_pre_and_post_boundary_checkpoints_reproduce_next_steps_bit_identically() {
    let mut live = EngineWorld::new(WorldConfig {
        world_seed: 0x7200_0004,
        ..Default::default()
    });
    live.set_primary_rate_hz(240, 1);
    let mut tl = PlanBuilder::new("t2-clock-driver");
    let tl_node = tl.node("tl", OpKind::Timeline);
    tl.param(tl_node, "duration_ms", ParamValue::Int(1000));
    live.install(tl.build(), SceneScope::TerminalSurface(1))
        .expect("install timeline");
    live.install(
        pointer_selective_plow_plan(1),
        SceneScope::TerminalSurface(1),
    )
    .expect("install");
    live.transact(
        SimTick(0),
        &[
            Command::DepositAt {
                material: 1,
                x: 40.0,
                z: 0.0,
                quanta: 15,
            },
            Command::DepositAt {
                material: 9,
                x: 40.0,
                z: 0.0,
                quanta: 10,
            },
        ],
    )
    .expect("deposit");
    // Advance partial fractional phase + keyed RNG draws.
    live.step_ns(10_000_000); // 2 ticks @ 240 Hz with non-zero rational remainder!
    let _ = live.keyed_rng_next_u64("gust", 7);

    // 1. Capture PRE-boundary-input checkpoint before applying the boundary impulse.
    let cp_pre = live.capture_checkpoint(10, BoundaryCutPhase::PreBoundaryInput, vec![]);
    assert_eq!(cp_pre.boundary_phase, BoundaryCutPhase::PreBoundaryInput);
    assert!(cp_pre.clock_phase.remainder() > 0);

    // Apply boundary input (direct impulse on MaterialId(1)) and capture POST-boundary checkpoint.
    live.impulse_material(
        Query {
            center: Vec3::new(40.0, 0.0, 0.0),
            radius: 5.0,
            limit: usize::MAX,
        },
        fluitty_core::MaterialId(1),
        Vec3::new(3.0, 4.0, 0.0),
    )
    .expect("impulse");
    let cp_post = live.capture_checkpoint(11, BoundaryCutPhase::PostBoundaryInput, vec![]);
    assert_eq!(cp_post.boundary_phase, BoundaryCutPhase::PostBoundaryInput);
    assert_ne!(
        cp_pre.simulation_digest, cp_post.simulation_digest,
        "pre-boundary and post-boundary checkpoints must be distinct"
    );

    // Step live world 12 more steps (50 ms) with another keyed RNG draw.
    live.step_ns(50_000_000);
    let live_rng = live.keyed_rng_next_u64("gust", 7);
    let live_final = live.simulation_digest();

    // 2. Restore PRE-boundary checkpoint into a brand-new world, replay the boundary impulse
    //    and 50 ms steps -> MUST match live bit-for-bit!
    let mut from_pre = EngineWorld::new(WorldConfig {
        world_seed: 0x7200_0004,
        ..Default::default()
    });
    from_pre.restore_checkpoint(&cp_pre).expect("restore pre");
    from_pre
        .impulse_material(
            Query {
                center: Vec3::new(40.0, 0.0, 0.0),
                radius: 5.0,
                limit: usize::MAX,
            },
            fluitty_core::MaterialId(1),
            Vec3::new(3.0, 4.0, 0.0),
        )
        .expect("replay impulse");
    from_pre.step_ns(50_000_000);
    assert_eq!(from_pre.keyed_rng_next_u64("gust", 7), live_rng);
    assert_eq!(from_pre.simulation_digest(), live_final);

    // 3. Restore POST-boundary checkpoint into a brand-new world and step 50 ms directly
    //    (without re-applying the boundary impulse!) -> MUST match live bit-for-bit!
    let mut from_post = EngineWorld::new(WorldConfig {
        world_seed: 0x7200_0004,
        ..Default::default()
    });
    from_post
        .restore_checkpoint(&cp_post)
        .expect("restore post");
    from_post.step_ns(50_000_000);
    assert_eq!(from_post.keyed_rng_next_u64("gust", 7), live_rng);
    assert_eq!(from_post.simulation_digest(), live_final);
}

#[test]
fn t2_fluid_advect_basin_pour_changes_digest_and_restores_identical_multitick_trajectory() {
    // Gate 1 c1278 #1 regression: FluidAdvect Basin state MUST affect simulation_digest(),
    // survive capture_checkpoint + restore_checkpoint, and match multi-tick flow trajectories.
    let mut pb = PlanBuilder::new("fluid-basin-cp");
    let fl = pb.node("fluid", OpKind::FluidAdvect);
    let plan = pb.build();

    let mut live = EngineWorld::new(WorldConfig {
        world_seed: 0x7200_00F1,
        ..Default::default()
    });
    live.set_viewport(20, 12);
    live.set_primary_rate_hz(240, 1);
    let inst = live.install(plan, SceneScope::TerminalSurface(1)).unwrap();

    let digest_before_pour = live.simulation_digest();
    live.basin_mut(inst, fl).expect("basin").pour(21, 1_000_000);
    let digest_after_pour = live.simulation_digest();
    assert_ne!(
        digest_before_pour, digest_after_pour,
        "pouring 1_000_000 subunits into FluidAdvect Basin MUST change simulation_digest()"
    );

    let cp = live.capture_checkpoint(1, BoundaryCutPhase::PostBoundaryInput, vec![]);
    let mut restored = EngineWorld::new(WorldConfig {
        world_seed: 0x7200_00F1,
        ..Default::default()
    });
    restored.restore_checkpoint(&cp).expect("restore basin cp");
    assert_eq!(
        restored
            .basin_mut(inst, fl)
            .expect("restored basin")
            .total(),
        1_000_000,
        "restored Basin must preserve exact poured water mass"
    );
    assert_eq!(restored.simulation_digest(), live.simulation_digest());

    // Step BOTH worlds 20 ticks and verify identical cell depths and canonical digests at every step!
    for step in 0..20 {
        live.step_ns(16_000_000);
        restored.step_ns(16_000_000);
        let live_b = live.basin_mut(inst, fl).unwrap();
        let rest_b = restored.basin_mut(inst, fl).unwrap();
        assert_eq!(
            live_b.total(),
            rest_b.total(),
            "water mass mismatch at step {step}"
        );
        for cell in 0..(20 * 12) {
            assert_eq!(
                live_b.depth(cell).to_bits(),
                rest_b.depth(cell).to_bits(),
                "basin depth mismatch at step {step} cell {cell}"
            );
        }
        assert_eq!(
            live.simulation_digest(),
            restored.simulation_digest(),
            "digest mismatch at step {step}"
        );
    }
}

#[test]
fn t2_mesh_constraints_pins_and_topology_affect_simulation_digest_and_checkpoint() {
    // Gate 1 c1431 regression: mutating mesh constraint/pin/topology fields MUST change
    // simulation_digest() and round-trip cleanly through capture/restore_checkpoint.
    let mut world = EngineWorld::new(WorldConfig {
        world_seed: 0x7200_00F2,
        ..Default::default()
    });
    world.add_mesh(fluitty_core::DeformableMesh::new_ribbon(3, 1.0));
    let d0 = world.simulation_digest();

    world.meshes_mut()[0].constraints[0].rest_len = 7.0;
    let d1 = world.simulation_digest();
    assert_ne!(
        d0, d1,
        "mutating mesh constraint rest_len MUST change simulation_digest"
    );

    world.meshes_mut()[0].inv_mass[1] = 0.0;
    let d2 = world.simulation_digest();
    assert_ne!(
        d1, d2,
        "mutating mesh pin inv_mass MUST change simulation_digest"
    );

    world.meshes_mut()[0].constraints[0].broken = true;
    let d3 = world.simulation_digest();
    assert_ne!(
        d2, d3,
        "mutating mesh constraint broken flag MUST change simulation_digest"
    );

    let cp = world.capture_checkpoint(1, BoundaryCutPhase::PostBoundaryInput, vec![]);
    let mut restored = EngineWorld::new(WorldConfig {
        world_seed: 0x7200_00F2,
        ..Default::default()
    });
    restored.restore_checkpoint(&cp).unwrap();
    assert_eq!(restored.meshes()[0].constraints[0].rest_len, 7.0);
    assert_eq!(restored.meshes()[0].inv_mass[1], 0.0);
    assert!(restored.meshes()[0].constraints[0].broken);
    assert_eq!(restored.simulation_digest(), d3);
}

#[test]
fn t2_checkpoint_replays_owned_projectile_through_fracture_and_cancel() {
    let plan = backmux_weather::destructible_sand_plan();
    let panel = plan
        .nodes
        .iter()
        .find(|n| n.op == OpKind::FractureTemplate)
        .unwrap()
        .id;
    let mut live = EngineWorld::new(WorldConfig::default());
    live.set_viewport(80, 24);
    let id = live.install(plan, SceneScope::TerminalSurface(1)).unwrap();
    *live.primary_clock_mut() = fluitty_core::TimeDomain::hz_240(0);
    assert_eq!(live.step_ns(4_166_667), 1);
    assert_eq!(live.pool().total_particles(), 1);
    assert!(!live.instances()[&id].fracture(panel).unwrap().fractured());
    let cp = live.capture_checkpoint(1, BoundaryCutPhase::PostBoundaryInput, vec![]);
    let mut replay = EngineWorld::new(WorldConfig::default());
    replay.restore_checkpoint(&cp).unwrap();
    for frame in 0..8 {
        live.step_ns(16_000_000);
        replay.step_ns(16_000_000);
        assert_eq!(
            live.simulation_digest(),
            replay.simulation_digest(),
            "frame {frame}"
        );
    }
    for world in [&mut live, &mut replay] {
        assert!(world.instances()[&id].fracture(panel).unwrap().fractured());
        world
            .transact(world.primary_clock().current_tick, &[Command::Cancel(id)])
            .unwrap();
        assert_eq!(world.pool().total_particles(), 0);
        assert!(world.meshes().is_empty());
        assert!(world.ledger().verify_closure());
    }
    assert_eq!(live.simulation_digest(), replay.simulation_digest());
}
