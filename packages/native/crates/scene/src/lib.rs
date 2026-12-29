//! Geometry and motion for everything the app draws by hand.
//!
//! All of it is plain data in, plain data out: time is a parameter, randomness
//! is seeded, and no type here belongs to the UI toolkit. That keeps layouts
//! testable and lets them run on a background thread.

pub mod anim;
pub mod camera;
mod cells;
pub mod graph;
pub mod jump;
pub mod math;
pub mod timeline;
pub mod tree;

pub use camera::Camera;
pub use math::{V2, V3, v2, v3};
