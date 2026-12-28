//! Short messages, and a way back.

mod desk;
mod log;
mod queue;

pub use desk::Desk;

use super::Switch;

const QUIET: Switch = Switch {
    id: "quiet-notices",
    label: "Quiet notices",
    hint: "Small notices in the corner of the stage, away from the chat. Repeats are counted, errors stay until you close them, and ctrl-shift-n takes the keyboard there.",
};

pub const SWITCHES: &[Switch] = &[QUIET];
