//! Numbers, times and long names that read well.

mod figures;

pub use figures::{context, cost, done};

use super::Switch;

pub const SWITCHES: &[Switch] = &[figures::PLAIN];
