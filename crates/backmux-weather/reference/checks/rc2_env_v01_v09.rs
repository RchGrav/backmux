//! RC2 Track 1 + Track 3 runtime integration tests (`V01`/`CORE-DEBT-01`):
//! - Structural environment-stock coupling & single-stock suppression ignore plan/node names.
//! - Legacy weather param normalization on `install` and `Command::SetParam`.
//! - Generic `EmitParticles` never spawns snowmen even when legacy `snowman_seq` is set.
use crate::EngineWorld;
use backmux_weather::{weather_memory_plan, EnvironmentReport, SnowSeverity};
use fluitty_scene_api::{
    Command, EffectPlan, OpKind, ParamValue, PlanBuilder, Scene, SceneScope, SimTick, WorldConfig,
};

fn rename_plan_and_labels(mut plan: EffectPlan, new_name: &str) -> EffectPlan {
    plan.name = new_name.to_string();
    for (i, node) in plan.nodes.iter_mut().enumerate() {
        node.label = format!("renamed_lbl_{}_{}", i, node.id.0);
    }
    plan
}

fn env_stock_graph() -> EffectPlan {
    let mut pb = PlanBuilder::new("environmental-world");
    let emit = pb.node("env_precip", OpKind::EmitParticles);
    let thermal = pb.node("env_thermal", OpKind::ThermalTransfer);
    let fluid = pb.node("env_hydro", OpKind::FluidAdvect);
    let compose = pb.node("env_compose", OpKind::BlendCompose);
    pb.param(emit, "environment_version", ParamValue::Int(1))
        .param(emit, "rate_per_sec", ParamValue::Float(0.0))
        .param(thermal, "ambient_c", ParamValue::Float(-2.0))
        .connect(emit, thermal, "stock")
        .connect(thermal, fluid, "melt")
        .connect(fluid, compose, "layer");
    pb.build()
}

#[test]
fn v01_env_coupling_suppression_normalization_and_no_emit_snowman() {
    // 1. Structural environment-stock coupling ignores plan/node names.
    let renamed_env = rename_plan_and_labels(env_stock_graph(), "totally-custom-name-99");
    let mut w_env = EngineWorld::new(WorldConfig::default());
    assert!(!w_env.env_sim().enabled);
    w_env
        .install(renamed_env, SceneScope::PersistentWorld(1))
        .expect("install renamed env graph");
    assert!(
        w_env.env_sim().enabled,
        "env activation must follow compiled stock binding, never literal plan name"
    );

    // 2. Single-stock suppression ignores plan/node names.
    let mut w_sup = EngineWorld::new(WorldConfig::default());
    w_sup
        .install(
            rename_plan_and_labels(weather_memory_plan(), "renamed-precip-pipeline"),
            SceneScope::TerminalSurface(1),
        )
        .expect("install renamed precip");
    w_sup.apply_environment_report(&EnvironmentReport {
        ambient_c: -3.0,
        snow_severity: SnowSeverity::Ordinary,
        ..Default::default()
    });
    for _ in 0..30 {
        w_sup.step_ns(16_000_000);
    }
    assert_eq!(
        w_sup.pool().total_particles(),
        0,
        "single-stock suppression must follow compiled topology, not literal plan name"
    );

    // 3. Legacy weather param normalization (install + SetParam) & generic EmitParticles never
    //    spawns snowmen (`RC2` §1).
    let mut pb = PlanBuilder::new("legacy-weather-params");
    let emit = pb.node("e", OpKind::EmitParticles);
    pb.param(emit, "burst_count", ParamValue::Int(6))
        .param(emit, "snow_material", ParamValue::Int(13))
        .param(emit, "snow_speed", ParamValue::Float(4.0))
        .param(emit, "snowman_seq", ParamValue::Int(1));
    let mut w = EngineWorld::new(WorldConfig::default());
    let id = w
        .install(pb.build(), SceneScope::TerminalSurface(1))
        .expect("install");
    w.step_ns(16_000_000);
    assert_eq!(
        w.snowman_count(),
        0,
        "EmitParticles must never spawn snowmen"
    );
    assert_eq!(w.snowball_count(), 0);
    let mut count_13 = 0usize;
    for idx in 0..w.pool().page_count() {
        if let Some(page) = w.pool().page(idx) {
            count_13 += page
                .material
                .iter()
                .take(page.count)
                .filter(|m| m.0 == 13)
                .count();
        }
    }
    assert_eq!(count_13, 6, "snow_material must normalize to material=13");

    // SetParam normalizes rain_mix -> droplet_mix and rain_material -> droplet_material.
    w.transact(
        SimTick(1),
        &[
            Command::SetParam {
                instance: id,
                node: emit,
                key: "rate_per_sec".into(),
                value: ParamValue::Float(250.0),
            },
            Command::SetParam {
                instance: id,
                node: emit,
                key: "rain_mix".into(),
                value: ParamValue::Float(1.0),
            },
            Command::SetParam {
                instance: id,
                node: emit,
                key: "rain_material".into(),
                value: ParamValue::Int(27),
            },
        ],
    )
    .expect("transact");
    for _ in 0..5 {
        w.step_ns(16_000_000);
    }
    let mut count_27 = 0usize;
    for idx in 0..w.pool().page_count() {
        if let Some(page) = w.pool().page(idx) {
            count_27 += page
                .material
                .iter()
                .take(page.count)
                .filter(|m| m.0 == 27)
                .count();
        }
    }
    assert!(
        count_27 > 0,
        "rain_mix + rain_material must normalize cleanly"
    );
}

#[test]
fn v01_generic_emit_to_thermal_plan_executes_identically_in_runtime_and_core() {
    // Exact strict_magma combined-pin repro: ordinary PlanBuilder E(burst_count=3) ->
    // E.stock Current -> T(ThermalTransfer).stock with NO environment_version / environment_stock.
    let make_generic = || {
        let mut pb = PlanBuilder::new("generic-emit-thermal");
        let e = pb.node("emit", OpKind::EmitParticles);
        let t = pb.node("thermal", OpKind::ThermalTransfer);
        pb.param(e, "burst_count", ParamValue::Int(3))
            .bind_current(e, "stock", t, "stock");
        (pb.build(), e, t)
    };

    let (plan_core, ec, tc) = make_generic();
    let (plan_rt, er, tr) = make_generic();

    let mut core_w = fluitty_core::EngineWorld::new(WorldConfig::default());
    let mut rt_w = EngineWorld::new(WorldConfig::default());

    let cid = core_w
        .install(plan_core, SceneScope::TerminalSurface(1))
        .expect("core install");
    let rid = rt_w
        .install(plan_rt, SceneScope::TerminalSurface(1))
        .expect("runtime install");

    assert!(
        !rt_w.env_sim().enabled,
        "generic EmitParticles.stock -> ThermalTransfer without environment_version must not enable EnvironmentSim"
    );
    assert_eq!(core_w.step_ns(16_000_000), 1);
    assert_eq!(rt_w.step_ns(16_000_000), 1);

    let cinsp = core_w.inspect_plan(cid).expect("core inspect");
    let rinsp = rt_w.inspect_plan(rid).expect("runtime inspect");
    assert_eq!(
        (cinsp.node_exec_counts[&ec], cinsp.node_exec_counts[&tc]),
        (1, 1)
    );
    assert_eq!(
        (rinsp.node_exec_counts[&er], rinsp.node_exec_counts[&tr]),
        (1, 1)
    );
    assert_eq!(core_w.pool().total_particles(), 3);
    assert_eq!(rt_w.pool().total_particles(), 3);
    assert_eq!(rt_w.state_hash(), core_w.state_hash());

    // Even when EnvironmentSim IS explicitly active via apply_environment_report, an unrelated
    // generic plan (without environment_stock / environment_version) MUST still execute while
    // an explicitly owned weather_memory_plan (even renamed) is suppressed.
    let (plan_coexist, e2, t2) = make_generic();
    let mut w_co = EngineWorld::new(WorldConfig::default());
    w_co.install(
        rename_plan_and_labels(weather_memory_plan(), "renamed-env-stock"),
        SceneScope::TerminalSurface(1),
    )
    .expect("install renamed weather plan");
    let gid = w_co
        .install(plan_coexist, SceneScope::TerminalSurface(2))
        .expect("install generic plan");
    w_co.apply_environment_report(&EnvironmentReport {
        ambient_c: -3.0,
        snow_severity: SnowSeverity::Ordinary,
        ..Default::default()
    });
    assert_eq!(w_co.step_ns(16_000_000), 1);
    let ginsp = w_co.inspect_plan(gid).expect("generic inspect");
    assert_eq!(
        (ginsp.node_exec_counts[&e2], ginsp.node_exec_counts[&t2]),
        (1, 1)
    );
    assert_eq!(
        w_co.pool().total_particles(),
        3,
        "only the 3 generic particles emit; renamed weather_memory_plan stays suppressed"
    );
}
