//! Earlier versions of a draft: when one is worth keeping, and the file they live in.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{keep, load, slug};
use crate::model::Millis;

/// The most versions kept of one draft. Named ones are the last to go.
pub const KEEP: usize = 40;
/// This many characters gone or new at once is not typing: a tool, a paste or a cut did it.
const JUMP: usize = 40;
/// Typing makes a version once this many characters differ from the last one.
const DRIFT: usize = 200;

/// What was about to happen to the draft when this version was kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    /// It had been typed far enough from the version before.
    #[default]
    Written,
    Replaced,
    Extended,
    Cleared,
    Handed,
    Asked,
}

impl Why {
    pub fn label(self) -> &'static str {
        match self {
            Self::Written => "While you wrote",
            Self::Replaced => "Before a large change",
            Self::Extended => "Before text was added",
            Self::Cleared => "Before it was cleared",
            Self::Handed => "Put in the chat",
            Self::Asked => "Kept by you",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Version {
    pub at: Millis,
    pub why: Why,
    /// Given by the user. A version with a name stays when there are too many.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub text: String,
}

/// The versions of one draft, oldest first, and what the draft was when last seen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Versions {
    pub list: Vec<Version>,
    now: String,
    /// Where the typing since the last version began.
    base: String,
}

impl Versions {
    /// Takes the draft as it is, such as after it was read from disk. Nothing is kept.
    pub fn start(&mut self, text: &str) {
        text.clone_into(&mut self.now);
        text.clone_into(&mut self.base);
    }

    /// The draft reads `text` now. Keeps what it was before when that would be a loss. Says whether it did.
    pub fn saw(&mut self, text: &str, at: Millis) -> bool {
        if self.now == text {
            return false;
        }
        let (gone, new) = difference(&self.now, text);
        let why = if text.trim().is_empty() {
            Some(Why::Cleared)
        } else if gone >= JUMP {
            Some(Why::Replaced)
        } else if new >= JUMP {
            Some(Why::Extended)
        } else {
            let (gone, new) = difference(&self.base, &self.now);
            (gone + new >= DRIFT).then_some(Why::Written)
        };
        let before = std::mem::replace(&mut self.now, text.to_owned());
        let Some(why) = why else { return false };
        self.base = if why == Why::Written { before.clone() } else { text.to_owned() };
        self.push(before, why, at)
    }

    /// The user put the draft in the chat, which empties it next.
    pub fn handed(&mut self, text: &str, at: Millis) -> bool {
        self.now.clear();
        self.base.clear();
        self.push(text.to_owned(), Why::Handed, at)
    }

    /// Keeps the draft because the user asked for it.
    pub fn ask(&mut self, text: &str, at: Millis) -> bool {
        self.start(text);
        self.push(text.to_owned(), Why::Asked, at)
    }

    fn push(&mut self, text: String, why: Why, at: Millis) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        let mut version = Version { at, why, name: None, text };
        if let Some(ix) = self.list.iter().position(|known| known.text.trim() == version.text.trim()) {
            // The same words again: one version, as new as the last time.
            version.name = self.list.remove(ix).name;
        } else if why == Why::Written
            && let Some(last) = self.list.last()
            && last.why == Why::Written
            && last.name.is_none()
            && difference(&last.text, &version.text).0 == 0
        {
            // Writing on loses nothing, so a long stretch of it stays one version.
            self.list.pop();
        }
        self.list.push(version);
        while self.list.len() > KEEP {
            let oldest = self.list.iter().position(|version| version.name.is_none()).unwrap_or(0);
            self.list.remove(oldest);
        }
        true
    }

    /// Adds what the file held before the versions made since it was asked for.
    pub fn loaded(&mut self, mut earlier: Vec<Version>) {
        let fresh = std::mem::take(&mut self.list);
        earlier.retain(|known| !fresh.iter().any(|version| version.text.trim() == known.text.trim()));
        earlier.extend(fresh);
        earlier.drain(..earlier.len().saturating_sub(KEEP));
        self.list = earlier;
    }
}

/// How many characters were taken out and put in, seen as one change in the middle.
fn difference(old: &str, new: &str) -> (usize, usize) {
    let head: usize = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    let (old, new) = (&old[head..], &new[head..]);
    let tail = old.chars().rev().zip(new.chars().rev()).take_while(|(a, b)| a == b).count();
    (old.chars().count() - tail, new.chars().count() - tail)
}

pub fn path(folder: &Path, key: &str) -> PathBuf {
    folder.join("versions").join(format!("{}.jsonl", slug(key)))
}

/// Reads a draft's versions, oldest first. Lines that make no sense are passed over.
pub fn read(path: &Path) -> io::Result<Vec<Version>> {
    let text = load(path)?.unwrap_or_default();
    Ok(text
        .lines()
        .filter_map(|line| serde_json::from_str::<Version>(line).ok())
        .filter(|version| !version.text.trim().is_empty())
        .collect())
}

pub fn write(path: &Path, list: &[Version]) -> io::Result<()> {
    let lines: Vec<String> = list.iter().map(serde_json::to_string).collect::<Result<_, _>>()?;
    keep(path, &lines.join("\n"))
}

/// "Added 3 lines, removed 1", for the lines that differ between two versions.
pub fn changes(added: usize, removed: usize) -> String {
    let lines = |number: usize| if number == 1 { "1 line".to_owned() } else { format!("{number} lines") };
    match (added, removed) {
        (0, 0) => "Only spacing changed".to_owned(),
        (added, 0) => format!("Added {}", lines(added)),
        (0, removed) => format!("Removed {}", lines(removed)),
        (added, removed) if added == removed => format!("Changed {}", lines(added)),
        (added, removed) => format!("Added {}, removed {removed}", lines(added)),
    }
}
