//! An account of a session in chapters, written from its transcript alone. No model is asked.
//!
//! [`tell`] cuts the steps of every agent into episodes and writes each one down. A sentence only
//! says what a step shows; anything that judges or explains is a quote from the agent itself.

pub(crate) mod episode;
pub mod mask;
pub mod page;
mod strip;
mod tell;
pub mod words;

pub use strip::{Lane, Strip};
pub use tell::tell;
pub use words::{Line, Mark};

use crate::model::{Id, Millis, Outcome};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Story {
    pub title: String,
    pub directory: String,
    pub from: Millis,
    pub to: Millis,
    /// Something was still at work at the moment the story was told.
    pub running: bool,
    /// How the lead ended, when it has.
    pub outcome: Option<Outcome>,
    /// Older messages are not loaded, so the beginning is missing.
    pub partial: bool,
    pub cost: f64,
    /// The part of the cost no loaded step accounts for.
    pub unplaced: f64,
    pub cast: Vec<Actor>,
    /// Two or three sentences that sum it up.
    pub summary: Line,
    pub chapters: Vec<Chapter>,
    /// How it ended, or where it stands.
    pub ending: Vec<Line>,
    /// Every file that was changed, in the order of the first change.
    pub files: Vec<Change>,
    pub strip: Strip,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Actor {
    pub session: Id,
    /// "the lead", "the second coder".
    pub name: String,
    /// The kind of agent, as the server names it.
    pub agent: String,
    pub model: String,
    /// What it was asked to do. Empty for the lead.
    pub task: String,
    pub cost: f64,
}

/// What a chapter is mostly about. Decides its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Something the user said.
    Asked,
    Looked,
    Changed,
    Checked,
    /// A check failed and passed later in the same chapter.
    Recovered,
    Failed,
    Handed,
    Said,
}

impl Tone {
    pub fn label(self) -> &'static str {
        match self {
            Self::Asked => "Request",
            Self::Looked => "Reading",
            Self::Changed => "Changes",
            Self::Checked => "Checks",
            Self::Recovered => "Recovery",
            Self::Failed => "Failure",
            Self::Handed => "Handing out work",
            Self::Said => "Report",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub title: String,
    pub tone: Tone,
    pub from: Millis,
    pub to: Millis,
    /// What its steps cost. None while none of them has reported a price.
    pub cost: Option<f64>,
    /// Places in [`Story::cast`]. The first one is who the chapter follows.
    pub who: Vec<usize>,
    /// What the user said, when the chapter opens with it.
    pub asked: Option<Quote>,
    pub prose: Line,
    pub quotes: Vec<Quote>,
    pub turning: Option<Turning>,
    pub files: Vec<Change>,
    pub open: bool,
}

/// Somebody's own words.
#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    /// "You", "The coder", "The coder, thinking".
    pub by: String,
    pub text: String,
    pub session: Id,
    pub at: Millis,
}

/// The step after which things went right.
#[derive(Clone, Debug, PartialEq)]
pub struct Turning {
    pub text: Line,
    pub session: Id,
    pub at: Millis,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub path: String,
    pub additions: u32,
    pub deletions: u32,
    /// Unified diffs, oldest first. Empty when the server sent none.
    pub patches: Vec<String>,
    /// The agent that changed it last, and when.
    pub session: Id,
    pub at: Millis,
}
