//! Layer 1: Representation-independent simulation state, multidimensional
//! clocks, environmental pub-sub, deterministic RNG, and authoring context.
mod clock;
mod env;
mod world;

pub use clock::{ClockId, ClockSpec, MultiClockScheduler};
pub use env::{EnvEvent, EnvState};
pub use world::{EffectAuthoringContext, Rng, SimWorld, SurfaceQuery};
