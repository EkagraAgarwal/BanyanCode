//! Short movement that shows where things come from and go to.
//!
//! Each feature asks for the next frame only while its own value is on the way, and with motion
//! turned off every value is where it should be at once.

mod dots;
mod notes;
mod panels;
mod stage;

use std::time::Duration;

use gpui_kit::base::motion::{MotionStatus, Transition, transition_with_status};
use gpui_kit::{App, Window};

pub use dots::dot;
pub use notes::linger;
pub use panels::{Drawer, Side, keep};
pub use stage::{enter, strip};

use super::Switch;
use crate::settings::Settings;

pub const SWITCHES: &[Switch] = &[panels::SWITCH, stage::SWITCH, notes::SWITCH, dots::SWITCH];

/// The value on its way to `target`, and whether it still moves. The first value is taken as it is.
fn toward(id: &'static str, target: f32, seconds: f32, window: &mut Window, cx: &mut App) -> (f32, bool) {
    let seconds = if Settings::get(cx).effects.motion { seconds } else { 0.0 };
    let policy = Transition::new(Duration::from_secs_f32(seconds));
    let sample = transition_with_status(id, target, policy, window, cx);
    (sample.value, matches!(sample.status, MotionStatus::Delayed | MotionStatus::Running))
}
