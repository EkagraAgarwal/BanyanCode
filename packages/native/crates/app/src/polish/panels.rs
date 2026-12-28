//! Panels that fit the window and remember their size.

mod edges;

use super::Switch;

pub use edges::{Edge, drag as drag_edge, handles as edge_handles, room, split};

pub const SWITCHES: &[Switch] = &[edges::SWITCH];
