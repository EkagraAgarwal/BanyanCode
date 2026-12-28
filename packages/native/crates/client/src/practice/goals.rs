//! What the learner is asked to do, in order.

use crate::model::Id;

/// A first message for a learner who has no idea what to write.
pub const EXAMPLE: &str = "Add a light and dark switch";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Goal {
    Send,
    Open,
    Steer,
    Permit,
    Answer,
    Stop,
    FollowUp,
}

impl Goal {
    pub const ALL: [Self; 7] =
        [Self::Send, Self::Open, Self::Steer, Self::Permit, Self::Answer, Self::Stop, Self::FollowUp];

    /// Counts from 1.
    pub fn number(self) -> usize {
        self as usize + 1
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Send => "Send a first message",
            Self::Open => "Open one of the agents",
            Self::Steer => "Steer the coder back",
            Self::Permit => "Decide about a command",
            Self::Answer => "Answer a question",
            Self::Stop => "Stop the scout",
            Self::FollowUp => "Read the wrap-up and reply",
        }
    }

    /// Where on the screen the thing is.
    pub fn place(self) -> &'static str {
        match self {
            Self::Send => "The message box is at the bottom of the chat, on the right side of the window.",
            Self::Open => {
                "Each agent has a card in the chat. In the Grove, each agent is a branch, and its label opens it too."
            }
            Self::Steer => {
                "The coder's chat is open now. Write in the box at the bottom and press Enter. Leave Queue for after off, because a queued message waits until the agent finishes."
            }
            Self::Permit => "The request sits right above the message box, whichever agent you have open.",
            Self::Answer => "The question sits right above the message box. Pick one choice, then press Submit.",
            Self::Stop => {
                "The scout's chat is open now. With the message box empty, the Stop button is at its bottom right. Escape in the box does the same."
            }
            Self::FollowUp => {
                "The lead's chat is open now. Its last message is the wrap-up. Reply in the box below it."
            }
        }
    }
}

/// Where the learner is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lesson {
    /// What to do now. `None` once every goal is done or skipped.
    pub goal: Option<Goal>,
    pub help: String,
    /// The chat the goal happens in, when it is one chat.
    pub session: Option<Id>,
    pub done: usize,
    pub skipped: usize,
}
