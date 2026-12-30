#![forbid(unsafe_code)]
mod art;
mod controls;
pub mod environment;
mod layers;
pub mod recipes;
pub use controls::{forcing, EffectControls};
pub use environment::*;
pub use layers::material_view;

mod package;
mod policy;
mod shore;
mod sky;
mod swimmers;
pub use package::{package, preset};

// Historical conformance workloads are never part of a weather export.
#[cfg(feature = "lab-fixtures")]
mod fixtures;
#[cfg(feature = "lab-fixtures")]
pub use fixtures::*;
#[cfg(feature = "lab-fixtures")]
pub mod env_catalog;
#[cfg(feature = "lab-fixtures")]
pub use env_catalog::*;
