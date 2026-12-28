//! Everything the native app knows about the BanyanCode service, with no UI in it.
//!
//! * [`mru`]: which sessions to flip through, last used first.
//! * [`model`]: wire types, decoded leniently so a newer server never breaks an older app.
//! * [`store`]: the live state, a pure reducer over server events.
//! * [`discovery`]: finds (or starts) the background service.
//! * [`api`]: typed HTTP calls and BanyanCode RPCs.
//! * [`events`]: the reconnecting server event stream.
//! * [`link`]: a place as a link, and back.
//! * [`place`]: somewhere in the app to go back to.
//! * [`bookmarks`]: places the user keeps, with notes and pins.
//! * [`trail`]: where the user has been, for back, forward and recent places.
//! * [`pty`]: terminal sessions over WebSocket.
//! * [`seen`]: what happened in a session while the user was away.
//! * [`demo`]: a scripted session that needs no server and no model.

pub mod api;
pub mod bookmarks;
pub mod demo;
pub mod discovery;
pub mod events;
pub mod find;
pub mod index;
pub mod link;
pub mod model;
pub mod mru;
pub mod place;
pub mod pty;
pub mod runtime;
pub mod seen;
pub mod outline;
pub mod place;
pub mod pty;
pub mod runtime;
pub mod steps;
pub mod store;
pub mod trail;

pub use api::{Api, ApiError};
pub use discovery::Endpoint;
pub use events::{Event, StreamItem};
pub use model::*;
pub use place::Place;
pub use store::{Change, RunState, Store};
