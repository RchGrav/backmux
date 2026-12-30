//! Versioned Appendix A reference settings, in reference grid units and seconds.
//! The compact particle system has its own mass scale.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct SnowRecipe {
    pub version: u16,
    pub area_per_flake: f64,
    pub max_flakes: usize,
    pub maximum_ball_mass: f64,
    pub relaxation_passes: usize,
    pub tier_mass: [f64; 3],
    pub compact_tier_mass: [f32; 3],
    pub settle_steps: [usize; 2],
    pub tick_s: f64,
    pub ledge_pass_through: f32,
    pub ledge_capacity: usize,
}

pub const SNOW_V1: SnowRecipe = SnowRecipe {
    version: 1,
    area_per_flake: 2400.,
    max_flakes: 8000,
    maximum_ball_mass: 5300.,
    relaxation_passes: 144,
    tier_mass: [2500., 1450., 820.],
    compact_tier_mass: [140., 72., 34.],
    settle_steps: [45, 55],
    tick_s: 0.016,
    ledge_pass_through: 0.42,
    ledge_capacity: 3,
};
