//! A scripted BanyanCode server for learning to steer agents with nothing at stake.
//!
//! [`Practice`] is the lesson: a state machine that turns what the learner does into the events a
//! real server would send. [`Server`] serves it over HTTP on 127.0.0.1, so the app talks to it with
//! the same code it uses for the real service. No model runs and no file is read or written.

mod goals;
mod http;
mod lesson;
mod project;
mod routes;
mod server;
#[cfg(test)]
mod tests;

pub use goals::{EXAMPLE, Goal, Lesson};
pub use lesson::{Action, Practice, Refusal};
pub use server::Server;
