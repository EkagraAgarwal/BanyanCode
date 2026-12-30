//! Everything the native app knows about the BanyanCode service, with no UI in it.
//!
//! * [`model`]: wire types, decoded leniently so a newer server never breaks an older app.
//! * [`store`]: the live state, a pure reducer over server events.
//! * [`discovery`]: finds (or starts) the background service.
//! * [`api`]: typed HTTP calls and BanyanCode RPCs.
//! * [`events`]: the reconnecting server event stream.
//! * [`link`]: a place as a link, and back.
//! * [`place`]: somewhere in the app to go back to.
//! * [`plan`]: the session's plan, with its HTML read into blocks to draw.
//! * [`pty`]: terminal sessions over WebSocket.
//! * [`seen`]: what happened in a session while the user was away.
//! * [`demo`]: a scripted session that needs no server and no model.
//! * [`estimate`]: likely cost of a new run from finished sessions.
//! * [`file_graph`]: the code graph added up per file.
//! * [`stress`]: made-up sessions of any size, for timings and tests.
//! * [`update`]: updates of an app the Windows setup program installed.
//! * [`watch`]: pulse (stuck agents) and fuel (usage forecast), pure readings over the store.

pub mod api;
pub mod connections;
pub mod demo;
pub mod discovery;
pub mod engine;
pub mod estimate;
pub mod events;
#[cfg(test)]
mod fake_server;
pub mod file_graph;
pub mod find;
pub mod goal;
pub mod index;
pub mod insight;
pub mod link;
pub mod model;
pub mod place;
pub mod plan;
pub mod pty;
pub mod queue;
pub mod runtime;
pub mod seen;
pub mod session_tools;
pub mod spend;
pub mod store;
pub mod stress;
pub mod todo;
pub mod update;
pub mod watch;

pub use api::{Api, ApiError};
pub use discovery::Endpoint;
pub use events::{Event, StreamItem};
pub use file_graph::{FileGraph, FileLink, LinkKind};
pub use model::*;
pub use place::Place;
pub use store::{Change, RunState, Store};
