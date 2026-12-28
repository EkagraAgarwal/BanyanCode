//! Two sessions side by side: which ones are worth comparing, both on one clock, and what the numbers say.

pub mod attempt;
pub mod demo;
pub mod pairs;
pub mod verdict;

pub use attempt::{Attempt, Totals};
pub use pairs::{Kin, Pair, pairs};
pub use verdict::verdict;
