//! Lenses that help someone understand what their agents did. Every lens has a switch and is off
//! until chosen. Merging keeps both sides of this file: one `mod` line and one list line per lens.

mod bands;
mod catchup;
mod context;
mod decisions;
mod desk;
mod gantt;
mod hotspots;
pub mod kit;
mod ledger;
mod receipts;
mod search;
mod story;
pub mod study;
mod versus;
mod waste;
mod why;

pub use desk::{Desk, any_on, switches};

use gpui_kit::{AnyView, App, Entity, Window};

use crate::state::AppState;

pub struct Lens {
    /// Its key in the settings file.
    pub id: &'static str,
    pub name: &'static str,
    /// One line for the settings page.
    pub about: &'static str,
    pub build: fn(Entity<AppState>, &mut Window, &mut App) -> AnyView,
}

pub const LENSES: &[Lens] = &[
    Lens {
        id: "receipts",
        name: "Said and did",
        about: "Holds what agents claim against what the log shows, and lists what you asked for that left no trace.",
        build: receipts::build,
    },
    Lens {
        id: "waste",
        name: "Lost time",
        about: "Finds steps that took time or money and led nowhere, and what to write down to avoid them.",
        build: waste::build,
    },
    Lens { id: "why", name: "Why this line", about: "From a changed line back to its reasoning.", build: why::build },
    Lens { id: "decisions", name: "Decisions", about: "What agents chose and turned down.", build: decisions::build },
    Lens {
        id: "gantt",
        name: "Critical path",
        about: "Every agent over time, the chain of work that set the finish, and what could have gone faster.",
        build: gantt::build,
    },
    Lens {
        id: "versus",
        name: "Side by side",
        about: "Two sessions compared: the numbers, where they went different ways, and what each did to the same files.",
        build: versus::build,
    },
    Lens {
        id: "story",
        name: "Story",
        about: "The session told in chapters, with quotes from the agents. Can be saved as a web page.",
        build: story::build,
    },
    Lens {
        id: "catchup",
        name: "While you were away",
        about: "What finished, failed or waits for you in all sessions since you last looked.",
        build: catchup::build,
    },
    Lens {
        id: "ledger",
        name: "Money",
        about: "What a session cost, what the tokens were for, and when a budget runs out.",
        build: ledger::build,
    },
    Lens {
        id: "context",
        name: "Context X-ray",
        about: "What fills an agent's context window at every step, and what is carried for nothing.",
        build: context::build,
    },
    Lens {
        id: "search",
        name: "Search everything",
        about: "Find any prompt, answer, thought, command, output or change across your sessions.",
        build: search::build,
    },
    Lens {
        id: "hotspots",
        name: "Hot files",
        about: "Files that keep changing across sessions, what changes with them, and lines that did not last.",
        build: hotspots::build,
    },
];
