//! Everything the native app knows about the BanyanCode service, with no UI in it.
//!
//! * [`model`]: wire types, decoded leniently so a newer server never breaks an older app.
//! * [`store`]: the live state, a pure reducer over server events.
//! * [`discovery`]: finds (or starts) the background service.
//! * [`api`]: typed HTTP calls and BanyanCode RPCs.
//! * [`events`]: the reconnecting server event stream.
//! * [`pty`]: terminal sessions over WebSocket.
//! * [`numbers`]: counts, money and times as short text.
//! * [`shorten`]: long names cut where they still make sense.
//! * [`demo`]: a scripted session that needs no server and no model.

pub mod api;
pub mod demo;
pub mod discovery;
pub mod events;
pub mod model;
pub mod numbers;
pub mod pty;
pub mod runtime;
pub mod shorten;
pub mod store;

pub use api::{Api, ApiError};
pub use discovery::Endpoint;
pub use events::{Event, StreamItem};
pub use model::*;
pub use store::{Change, RunState, Store};
