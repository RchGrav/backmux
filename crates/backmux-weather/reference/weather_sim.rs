//! Weather-package material constants and legacy parameter-key normalization into
//! domain-neutral `fluitty-core` operator parameters (`CORE-DEBT-01`).
use fluitty_core::{MaterialId, DEFAULT_DROPLET_MATERIAL, DEFAULT_SOLID_MATERIAL};
use fluitty_scene_api::EffectPlan;
use std::collections::BTreeMap;

pub const MATERIAL_SNOW: MaterialId = DEFAULT_SOLID_MATERIAL;
pub const MATERIAL_RAIN: MaterialId = DEFAULT_DROPLET_MATERIAL;

/// Map legacy weather-specific parameter keys onto domain-neutral `fluitty-core` keys.
pub fn normalize_weather_param_key(key: &str) -> &str {
    match key {
        "snow_material" => "material",
        "rain_material" => "droplet_material",
        "snow_speed" => "speed",
        "rain_speed" => "droplet_speed",
        "snow_rate_per_sec" => "solid_rate_per_sec",
        "rain_rate_per_sec" => "droplet_rate_per_sec",
        "rain_mix" => "droplet_mix",
        "snow_rgb" => "rgb",
        "rain_rgb" => "droplet_rgb",
        other => other,
    }
}

/// Normalize all legacy weather parameter keys across an `EffectPlan` before compiling in `fluitty-core`.
pub fn normalize_weather_plan(mut plan: EffectPlan) -> EffectPlan {
    for node in &mut plan.nodes {
        let mut normalized = BTreeMap::new();
        for (k, v) in std::mem::take(&mut node.params) {
            let nk = normalize_weather_param_key(&k).to_string();
            normalized.insert(nk, v);
        }
        node.params = normalized;
    }
    plan
}
