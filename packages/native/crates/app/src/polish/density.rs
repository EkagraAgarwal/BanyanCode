//! Row heights, spacing and type sizes.

mod bars;
mod scale;

pub use bars::Bars;
pub use scale::{Step, even, even_lines, rem_size};

use super::Switch;

pub const SWITCHES: &[Switch] = &[bars::SWITCH, scale::SWITCH];
