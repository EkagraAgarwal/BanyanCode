//! Somewhere in the app a person can go back to.

use serde::{Deserialize, Serialize};

use crate::model::{Id, Millis};

/// Every part is optional except that an empty place leads nowhere.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    /// A lead or a subagent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<Id>,
    /// A tool call inside the message, or the number of another part of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    /// A path inside the project folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The moment the time machine stands at. None means live.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<Millis>,
    /// `grove`, `map`, `agents`, `review` or `terminal`. None leaves the stage as it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
}

impl Place {
    pub fn session(id: Id) -> Self {
        Self { session: Some(id), ..Self::default() }
    }

    pub fn message(session: Id, message: Id) -> Self {
        Self { session: Some(session), message: Some(message), ..Self::default() }
    }

    pub fn file(path: impl Into<String>) -> Self {
        Self { file: Some(path.into()), view: Some("map".into()), ..Self::default() }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}
