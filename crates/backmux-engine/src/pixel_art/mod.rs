//! Layer 2: Pixel-art surfaces, dirty-tile bitmask damage tracking,
//! inverse-mapped hole-free rotation, blank-margin helper, and mesh warping.
mod mesh;
mod surface;
mod transform;

pub use mesh::ArticulatedMesh;
pub use surface::{PixelSurface, TileDamage};
pub use transform::{add_blank_margin, blit_inverse_rotated, render_procedural_snowball};
