//! Historical algorithms compiled only as a reference test executable.
#![forbid(unsafe_code)]
pub use fluitty_core::*;
pub use world::EngineWorld;
pub mod env_sim;
pub mod snow_ref;
pub mod snowman;
mod snowman_render;
pub mod weather_sim;
pub mod world;
mod world_env;
pub use env_sim::EnvironmentSim;
pub use snow_ref::SnowRefEngine;
pub use snowman::{SnowBall, SnowBallSystem};
pub use weather_sim::{MATERIAL_RAIN, MATERIAL_SNOW};
#[path = "checks/environmental_transitions_e1.rs"]
mod environmental_transitions_e1;
#[path = "checks/packages.rs"]
mod packages;
#[path = "checks/rc2_clock_pointer_v09.rs"]
mod rc2_clock_pointer_v09;
#[path = "checks/rc2_env_v01_v09.rs"]
mod rc2_env_v01_v09;
#[path = "checks/rc2_snowman_stability_v11.rs"]
mod rc2_snowman_stability_v11;
#[path = "checks/snow_physics_s13.rs"]
mod snow_physics_s13;
#[path = "checks/v11_basins.rs"]
mod v11_basins;
