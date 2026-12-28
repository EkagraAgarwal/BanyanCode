//! Prompts that wait for the agent: an ordered list per session, kept as plain text.

use std::path::PathBuf;

use super::{Folders, slug};
use crate::model::CommandInfo;
use crate::store::RunState;

const NEXT: &str = "=== next";
const HELD: &str = "=== held";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Only for finding it again while the app runs. Not kept in the file.
    pub id: u64,
    pub text: String,
    /// Stays in the list when the others are sent.
    pub held: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outbox {
    items: Vec<Item>,
    last: u64,
}

/// What "Queue all" would hand to the server, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch {
    pub texts: Vec<String>,
    /// The command that ends it early: the server runs commands at once and cannot keep one waiting.
    pub command: Option<String>,
}

pub fn path(folders: &Folders, key: &str) -> PathBuf {
    folders.shared.join("up-next").join(format!("{}.md", slug(key)))
}

impl Outbox {
    /// Reads the file. Text above the first `===` line is a prompt too, so a file written by hand works.
    pub fn parse(file: &str) -> Self {
        let mut list = Self::default();
        let (mut held, mut lines) = (false, Vec::new());
        for line in file.lines() {
            match line.trim_end() {
                NEXT | HELD => {
                    list.put(list.items.len(), &lines.join("\n"), held);
                    lines.clear();
                    held = line.trim_end() == HELD;
                }
                _ => lines.push(unescaped(line)),
            }
        }
        list.put(list.items.len(), &lines.join("\n"), held);
        list
    }

    pub fn file(&self) -> String {
        let mut out = String::new();
        for item in &self.items {
            out.push_str(if item.held { HELD } else { NEXT });
            out.push('\n');
            for line in item.text.lines() {
                if marks(line) {
                    out.push('\\');
                }
                out.push_str(line);
                out.push('\n');
            }
            out.push('\n');
        }
        out
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn get(&self, id: u64) -> Option<&Item> {
        self.items.iter().find(|item| item.id == id)
    }

    fn at(&self, id: u64) -> Option<usize> {
        self.items.iter().position(|item| item.id == id)
    }

    /// The ones that are not held back, in order.
    pub fn ready(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|item| !item.held && !item.text.trim().is_empty())
    }

    /// Puts a prompt at this place, or at the end when the list is shorter. Blank text is not a prompt.
    pub fn put(&mut self, at: usize, text: &str, held: bool) -> Option<u64> {
        let text = text.trim_matches(['\n', '\r']).trim_end();
        if text.trim().is_empty() {
            return None;
        }
        self.last += 1;
        let item = Item { id: self.last, text: text.to_owned(), held };
        self.items.insert(at.min(self.items.len()), item);
        Some(self.last)
    }

    pub fn push(&mut self, text: &str) -> Option<u64> {
        self.put(self.items.len(), text, false)
    }

    /// Takes over another list's prompts, before its own.
    pub fn adopt(&mut self, other: Self) {
        for (at, item) in other.items.into_iter().enumerate() {
            self.put(at, &item.text, item.held);
        }
    }

    /// Takes a prompt out and says where it was.
    pub fn remove(&mut self, id: u64) -> Option<(usize, Item)> {
        let at = self.at(id)?;
        Some((at, self.items.remove(at)))
    }

    /// Takes out the first waiting prompt with exactly this text, once it was sent.
    pub fn sent(&mut self, text: &str) -> Option<(usize, Item)> {
        let at = self.items.iter().position(|item| !item.held && item.text == text)?;
        Some((at, self.items.remove(at)))
    }

    pub fn duplicate(&mut self, id: u64) -> Option<u64> {
        let at = self.at(id)?;
        let Item { text, held, .. } = self.items[at].clone();
        self.put(at + 1, &text, held)
    }

    pub fn edit(&mut self, id: u64, text: &str) {
        if let Some(at) = self.at(id) {
            text.clone_into(&mut self.items[at].text);
        }
    }

    pub fn hold(&mut self, id: u64, held: bool) {
        if let Some(at) = self.at(id) {
            self.items[at].held = held;
        }
    }

    /// Swaps a prompt with the one before or after it.
    pub fn step(&mut self, id: u64, down: bool) {
        let Some(at) = self.at(id) else { return };
        let to = if down { at + 1 } else { at.wrapping_sub(1) };
        if to < self.items.len() {
            self.items.swap(at, to);
        }
    }

    /// Moves a prompt to the place another one has now.
    pub fn take_place(&mut self, id: u64, of: u64) {
        let (Some(from), Some(to)) = (self.at(id), self.at(of)) else { return };
        let item = self.items.remove(from);
        self.items.insert(to, item);
    }

    /// The waiting prompts up to the first command. `commands` are the ones the server knows.
    pub fn batch(&self, commands: &[CommandInfo]) -> Batch {
        let mut batch = Batch::default();
        for item in self.ready() {
            if let Some(name) = command(&item.text, commands) {
                batch.command = Some(name.to_owned());
                break;
            }
            batch.texts.push(item.text.clone());
        }
        batch
    }
}

/// The command a prompt runs, when the server knows it. Any other text that starts with `/` is a prompt.
pub fn command<'a>(text: &'a str, commands: &[CommandInfo]) -> Option<&'a str> {
    let name = text.strip_prefix('/')?.split(char::is_whitespace).next()?;
    commands.iter().any(|known| known.name == name).then_some(name)
}

/// A line of a prompt that would read as a divider, with any backslashes in front of it.
fn marks(line: &str) -> bool {
    matches!(line.trim_start_matches('\\').trim_end(), NEXT | HELD)
}

fn unescaped(line: &str) -> &str {
    if marks(line) { line.strip_prefix('\\').unwrap_or(line) } else { line }
}

/// What the agent of the shown session does, as far as sending is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// There is no session yet: the first prompt starts one.
    pub fresh: bool,
    pub live: bool,
    /// Prompts that already wait on the server.
    pub waiting: usize,
}

/// What "Send the first" does now.
pub fn about_sending(place: Place) -> &'static str {
    match place {
        Place { fresh: true, .. } => {
            "Send the first: it starts a new session in this folder, and the rest of the list moves there with it."
        }
        Place { live: true, .. } => {
            "Send the first: the agent reads it before its next step, as part of what it does now."
        }
        Place { waiting: 0, .. } => "Send the first: the agent starts on it now.",
        _ => "Send the first: the agent starts on it now, and then goes on with what waits on the server.",
    }
}

/// What "Queue all" does now, for this many prompts.
pub fn about_queueing(count: usize, place: Place) -> String {
    let single = count == 1;
    let all = if single { "Queue it".to_owned() } else { format!("Queue all {count}") };
    let what = match (place, single) {
        (Place { fresh: true, .. }, _) => "possible once there is a session.".to_owned(),
        (Place { live: false, waiting: 0, .. }, true) => "the agent is free, so it starts on it now.".to_owned(),
        (Place { live: false, waiting: 0, .. }, false) => {
            "the agent starts on the first now. The server keeps the rest and gives them one at a time, each once the one before is done.".to_owned()
        }
        (Place { waiting: 0, .. }, true) => {
            "the server keeps it, and the agent gets it once it is done with everything else.".to_owned()
        }
        (Place { waiting: 0, .. }, false) => {
            "the server keeps them, and the agent gets them one at a time in this order, each once the one before is done.".to_owned()
        }
        (Place { waiting, .. }, true) => format!("it goes behind the {waiting} already on the server."),
        (Place { waiting, .. }, false) => format!("they go behind the {waiting} already on the server, one at a time."),
    };
    format!("{all}: {what}")
}

/// What becomes of the prompts that wait on the server.
pub fn about_waiting(live: bool) -> &'static str {
    if live {
        "The agent gets these one at a time, after what it does now. If you stop it, they stay here until your next message."
    } else {
        "The agent is not working, so these stay here until it gets a message or you send one of them now."
    }
}

/// The line shown when the agent stops while prompts wait here.
pub fn finished(run: RunState) -> &'static str {
    match run {
        RunState::Failed => "The agent stopped with an error. Send the first anyway?",
        RunState::Interrupted => "The agent was stopped. Send the first?",
        _ => "The agent is done. Send the first?",
    }
}

/// Prompts to try the list with in the demo, where nobody has written any.
pub const SAMPLES: [(&str, bool); 3] = [
    (
        "Add a test for the cookie flags the reviewer mentioned: a session created by a passkey must be httpOnly and secure.",
        false,
    ),
    (
        "Write the release note for passkey sign-in.\nTwo or three sentences for berth owners, no technical words.\nSay that the email link still works.",
        false,
    ),
    ("Remove the old password reset page once the release is out.", true),
];
