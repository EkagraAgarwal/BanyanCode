//! Short messages, and a way back.

mod desk;
mod log;
mod queue;
mod undo;

pub use desk::Desk;

use super::Switch;

const QUIET: Switch = Switch {
    id: "quiet-notices",
    label: "Quiet notices",
    hint: "Small notices in the corner of the stage, away from the chat. Repeats are counted, errors stay until you close them, and ctrl-shift-n takes the keyboard there.",
};

const UNDO: Switch = Switch {
    id: "undo-settings",
    label: "Undo for settings",
    hint: "Hiding a panel, changing colours or the mode, and deleting a scheme show a short notice with an Undo button.",
};

pub const SWITCHES: &[Switch] = &[QUIET, UNDO];
