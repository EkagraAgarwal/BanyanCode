//! What the agent is told before the prompt, and how the draft sits with it.
//!
//! The files and their order follow the service's own loader
//! (`packages/core/src/config/plugin/instruction.ts`).

mod compare;
mod gather;
mod outline;

pub use compare::{ASIDE, Clash, KEEP, Match, Near, Reading, Repeat, Standing, compare, without};
pub use gather::{Roots, Source, Why, demo, gather, mentioned};
pub use outline::{Rule, Section, outline};
