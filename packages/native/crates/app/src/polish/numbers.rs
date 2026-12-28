//! Numbers, times and long names that read well.

mod figures;
mod names;

pub use figures::{context, cost, digits, done};
pub use names::{fitted, line};

use super::Switch;

pub const SWITCHES: &[Switch] = &[figures::PLAIN, names::SWITCH, figures::STEADY];
