//! Layer 2: Pixel-art surfaces, per-effect `LayerStack`, dirty-tile bitmask
//! damage tracking, inverse-mapped hole-free rotation, blank-margin helper, and mesh warping.
mod layers;
mod mesh;
mod surface;
mod transform;

pub use layers::LayerStack;
pub use mesh::ArticulatedMesh;
pub use surface::{PixelSurface, TileDamage, TILE_SIZE};
pub use transform::{add_blank_margin, blit_inverse_rotated, render_procedural_snowball};
