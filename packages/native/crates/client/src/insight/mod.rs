//! Reads finished and running sessions back: what happened, what it cost, where the time went.
//!
//! Every lens takes a [`case::Case`], a plain copy of a session with its subagents, so the work
//! can run on a background thread. Merging keeps both sides of this file: one line per lens.

pub mod case;
pub mod catchup;
pub mod context;
pub mod decisions;
pub mod gantt;
pub mod hotspots;
pub mod ledger;
pub mod receipts;
pub mod sample;
pub mod search;
pub mod story;
pub mod versus;
pub mod waste;
pub mod why;
pub mod window;
