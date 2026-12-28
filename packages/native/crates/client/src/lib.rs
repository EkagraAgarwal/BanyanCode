//! Everything the native app knows about the BanyanCode service, with no UI in it.
//!
//! * [`model`]: wire types, decoded leniently so a newer server never breaks an older app.
//! * [`store`]: the live state, a pure reducer over server events.
//! * [`discovery`]: finds (or starts) the background service.
//! * [`api`]: typed HTTP calls and BanyanCode RPCs.
//! * [`events`]: the reconnecting server event stream.
//! * [`failure`]: why the service could not be reached, and what to do about it.
//! * [`pty`]: terminal sessions over WebSocket.
//! * [`demo`]: a scripted session that needs no server and no model.

pub mod api;
pub mod demo;
pub mod discovery;
pub mod events;
pub mod failure;
pub mod model;
pub mod pty;
pub mod runtime;
pub mod store;

pub use api::{Api, ApiError};
pub use discovery::Endpoint;
pub use events::{Event, StreamItem};
pub use model::*;
pub use store::{Change, RunState, Store};
