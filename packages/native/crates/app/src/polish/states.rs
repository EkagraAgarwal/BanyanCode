//! What a control looks like while it is used, busy and done.

pub mod busy;
pub mod connection;
pub mod focus;
pub mod look;

use super::Switch;

pub const SWITCHES: &[Switch] = &[busy::BUSY, focus::FOCUS, look::LOOK, connection::STEADY];
