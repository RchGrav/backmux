//! Fixture graphs used by the original application conformance suites.
pub use fluitty_effects::{
    burn_transition_plan, crt_transition_plan, decrypt_transition_plan, demos,
    destructible_sand_plan, dual_surface_plan, living_type_plan, living_type_showcase_plan,
    load_external_plan_json, melt_transition_plan, orbital_loom_plan, pointer_selective_plow_plan,
    ripple_plan, scroll_transition_plan, stone_stack, tidal_foundry_plan,
};
use fluitty_scene_api::{EffectPlan, OpKind, ParamValue, PlanBuilder, Vec3};

fn wave(name: &str, speed: f64, drift: f64, rgb: Vec3) -> EffectPlan {
    let mut b = PlanBuilder::new(name);
    let src = b.node("typing", OpKind::LiveRegion);
    let field = b.node("wave", OpKind::WaveField);
    let layer = b.node("tint", OpKind::BlendCompose);
    b.param(field, "speed", ParamValue::Float(speed))
        .param(field, "drift", ParamValue::Float(drift))
        .param(field, "rgb", ParamValue::Vec3(rgb))
        .bind_current(src, "surface", field, "surface")
        .bind_current(field, "layer", layer, "layer");
    b.build()
}

pub fn breeze_plan() -> EffectPlan {
    wave("breeze", 6., 12., Vec3::new(129., 214., 182.))
}

pub fn storm_plan() -> EffectPlan {
    wave("storm", 26., -6., Vec3::new(170., 150., 252.))
}
/// Scene-B: Weather Memory — snow emission, ballistic settling, thermal thaw, and fluid coupling.
pub fn weather_memory_plan() -> EffectPlan {
    let mut pb = PlanBuilder::new("weather-memory");
    let emit = pb.node("snow_emit", OpKind::EmitParticles);
    let step = pb.node("ballistic_step", OpKind::IntegrateBallistic);
    let deposit = pb.node("support_deposit", OpKind::MaterialDeposit);
    let thermal = pb.node("solar_thaw", OpKind::ThermalTransfer);
    let fluid = pb.node("meltwater_advect", OpKind::FluidAdvect);
    let density = pb.node("density_field", OpKind::ParticlesToDensity);
    let compose = pb.node("readability_compose", OpKind::BlendCompose);
    let shade = pb.node("depth_ramp", OpKind::ShadeField);
    pb.param(shade, "low", ParamValue::Int(0x76cfff))
        .param(shade, "high", ParamValue::Int(0x163f93))
        .bind_current(fluid, "water", shade, "water")
        .bind_current(shade, "layer", compose, "layer");

    pb.param(fluid, "evaporation", ParamValue::Float(4.0))
        .param(emit, "environment_stock", ParamValue::Bool(true))
        .param(
            emit,
            "alias.rain_mix",
            ParamValue::Text("droplet_mix".into()),
        )
        .param(
            emit,
            "alias.rain_rgb",
            ParamValue::Text("droplet_rgb".into()),
        )
        .param(emit, "shared_source", ParamValue::Bool(true))
        .param(emit, "rate_per_sec", ParamValue::Float(180.0))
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

/// Persistent Environmental World (`BM-124`, `weathersim.md` §7, `Environmental-State-and-Backmux-Snow.md`):
/// continuous reversible multi-system atmosphere, clouds, fog, rain/snow/glaze, thunderstorms,
/// and reference snow physics/interactions with `SurfacePatchLedger` conservation.
pub fn environmental_world_plan() -> EffectPlan {
    let mut pb = PlanBuilder::new("environmental-world");
    let emit = pb.node("env_precip", OpKind::EmitParticles);
    let thermal = pb.node("env_thermal", OpKind::ThermalTransfer);
    let fluid = pb.node("env_hydro", OpKind::FluidAdvect);
    let compose = pb.node("env_compose", OpKind::BlendCompose);
    let shade = pb.node("depth_ramp", OpKind::ShadeField);
    pb.param(shade, "low", ParamValue::Int(0x76cfff))
        .param(shade, "high", ParamValue::Int(0x163f93))
        .bind_current(fluid, "water", shade, "water")
        .bind_current(shade, "layer", compose, "layer");

    pb.param(emit, "environment_version", ParamValue::Int(1))
        .param(emit, "shared_source", ParamValue::Bool(true))
        .param(emit, "rate_per_sec", ParamValue::Float(0.0))
        .param(thermal, "ambient_c", ParamValue::Float(-2.0))
        .connect(emit, thermal, "stock")
        .connect(thermal, fluid, "melt");
    pb.build()
}

pub fn builtin_plan_by_name(name: &str) -> Option<EffectPlan> {
    match name {
        "storm" => Some(storm_plan()),
        "breeze" => Some(breeze_plan()),
        "weather-memory" | "scene-b" | "particles" => Some(weather_memory_plan()),
        "environmental-world" | "environment" | "weather-world" => Some(environmental_world_plan()),

        other => fluitty_effects::builtin_plan_by_name(other),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_plans_roundtrip_json_for_scene_d() {
        for name in [
            "living-type",
            "weather-memory",
            "destructible-sand",
            "dual-surface",
            "environmental-world",
            "ripple",
            "tidal-foundry",
            "dry-grains",
            "burn-transition",
            "orbital-loom",
            "aegis-chronoforge",
        ] {
            let plan = builtin_plan_by_name(name).expect("builtin plan");
            let json = plan.to_json_pretty().expect("serialize plan");
            let reloaded = load_external_plan_json(&json).expect("reload plan");
            assert_eq!(plan, reloaded);
        }
    }
}
