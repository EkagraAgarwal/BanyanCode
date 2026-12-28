//! Wires between agents: when something happens to one, another is told, in words the user set.
//!
//! [`Eye`] turns store changes into [`News`], [`Book::feed`] turns news into [`Delivery`]s.

pub mod board;
mod fill;

use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use fill::{Edit, SLOTS, edits, fill, tokens, unknown_slots};

use crate::model::*;
use crate::store::{Session, Store};

const HOUR: Millis = 3_600_000.0;
const WEEK: Millis = 7.0 * 24.0 * HOUR;
/// Event times and the local clock may differ by this much.
const SLACK: Millis = 2_000.0;
const LOG: usize = 60;
pub const ROUNDS: u32 = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "lowercase")]
pub enum When {
    Finishes,
    Fails,
    Asks,
    Edits { pattern: String },
    Passes { command: String },
    Says { phrase: String },
}

impl When {
    pub const ALL: [&'static str; 6] =
        ["finishes", "fails", "asks something", "edits a file", "gets a check to pass", "says a phrase"];

    pub fn kind(&self) -> usize {
        match self {
            Self::Finishes => 0,
            Self::Fails => 1,
            Self::Asks => 2,
            Self::Edits { .. } => 3,
            Self::Passes { .. } => 4,
            Self::Says { .. } => 5,
        }
    }

    pub fn of(kind: usize, detail: String) -> Self {
        match kind {
            0 => Self::Finishes,
            1 => Self::Fails,
            2 => Self::Asks,
            3 => Self::Edits { pattern: detail },
            4 => Self::Passes { command: detail },
            _ => Self::Says { phrase: detail },
        }
    }

    /// The part the user types, for the events that have one.
    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::Edits { pattern: detail } | Self::Passes { command: detail } | Self::Says { phrase: detail } => {
                Some(detail)
            }
            _ => None,
        }
    }

    /// A message that suits the event. All slots in it are ones the event can fill.
    pub fn message(&self) -> &'static str {
        match self {
            Self::Finishes => {
                "{name} is done. In its own words:\n\n{summary}\n\nFiles it changed:\n{files}\n\nCheck what this means for your work before you go on."
            }
            Self::Fails => {
                "{name} stopped with an error:\n\n{error}\n\nIf your work depends on it, say so and wait. If you know the cause, explain it."
            }
            Self::Asks => {
                "{name} is waiting for an answer:\n\n{question}\n\nIf your work tells you the answer, write it down in one or two lines."
            }
            Self::Edits { .. } => {
                "{name} changed files you may rely on:\n{files}\n\nRead them again before your next edit."
            }
            Self::Passes { .. } => {
                "{name} got a check to pass: {check}\n\nFiles it changed:\n{files}\n\nYou can build on this now."
            }
            Self::Says { .. } => "{name} wrote:\n\n{summary}\n\nTake this into account.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "lowercase")]
pub enum Target {
    Session {
        id: Id,
    },
    /// Started by the first message. The wire then stays with that session.
    New {
        directory: String,
        #[serde(default)]
        model: Option<ModelRef>,
    },
}

impl Target {
    pub fn session(&self) -> Option<&Id> {
        match self {
            Self::Session { id } => Some(id),
            Self::New { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Every {
    #[default]
    Once,
    Rounds(u32),
    Always,
}

impl Every {
    fn limit(self) -> u32 {
        match self {
            Self::Once => 1,
            Self::Rounds(rounds) => rounds.max(1),
            Self::Always => u32::MAX,
        }
    }
}

/// A filled in message that waits on its wire for the user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Held {
    pub text: String,
    pub why: String,
    pub at: Millis,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wire {
    pub id: u64,
    /// With more than one, the wire waits until each has done its part.
    pub sources: Vec<Id>,
    /// Counts what the subagents of a source do as well.
    #[serde(default)]
    pub agents: bool,
    pub when: When,
    pub target: Target,
    pub message: String,
    /// Sends without asking. Off unless the user switched it on for this wire.
    #[serde(default)]
    pub itself: bool,
    #[serde(default)]
    pub every: Every,
    pub per_hour: u32,
    #[serde(default)]
    pub paused: bool,
    pub made: Millis,
    #[serde(default)]
    pub fired: u32,
    #[serde(default)]
    pub held: Option<Held>,
    /// Sources that are done, while the others are not.
    #[serde(default)]
    pub done: Vec<Id>,
    #[serde(default)]
    recent: Vec<Millis>,
    #[serde(default)]
    gone: Option<Millis>,
    #[serde(default)]
    capped: bool,
}

impl Wire {
    pub fn spent(&self) -> bool {
        self.fired >= self.every.limit()
    }

    /// Files changed after this moment belong in the next message.
    pub fn since(&self) -> Millis {
        self.recent.last().copied().unwrap_or(self.made).max(self.made)
    }

    /// The source that `id` counts for.
    fn source_of(&self, store: &Store, id: &Id) -> Option<&Id> {
        let line = lineage(store, id);
        let reach = if self.agents { line.len() } else { 1 };
        self.sources.iter().find(|source| line[..reach].contains(source))
    }

    /// The message as it would go out now.
    pub fn preview(&self, store: &Store) -> String {
        fill(&self.message, store, &self.sources, self.since(), None)
    }

    /// "When Server side finishes, hold a message for Client side."
    pub fn sentence(&self, store: &Store) -> String {
        let to = match &self.target {
            Target::Session { id } => name(store, id),
            Target::New { directory, .. } => format!("a new session in {}", folder(directory)),
        };
        let act = if self.itself { "tell" } else { "hold a message for" };
        format!("When {} {}, {act} {to}.", self.subject(store), self.verb())
    }

    pub fn subject(&self, store: &Store) -> String {
        let names: Vec<String> = self.sources.iter().map(|id| name(store, id)).collect();
        let subject = join(&names);
        match (names.len(), self.agents) {
            (1, true) => format!("{subject} or one of its agents"),
            (1, false) => subject,
            (2, _) => format!("both {subject}"),
            _ => format!("all of {subject}"),
        }
    }

    pub fn verb(&self) -> String {
        let one = self.sources.len() == 1;
        let pick = |single: &str, many: &str| if one { single } else { many }.to_owned();
        match &self.when {
            When::Finishes => pick("finishes", "have finished"),
            When::Fails => pick("fails", "have failed"),
            When::Asks => pick("asks something", "have asked something"),
            When::Edits { pattern } if pattern.is_empty() => pick("edits a file", "have edited a file"),
            When::Edits { pattern } => format!("{} {pattern}", pick("edits", "have edited")),
            When::Passes { command } if command.is_empty() => pick("gets a check to pass", "have got a check to pass"),
            When::Passes { command } => format!("{} {command} to pass", pick("gets", "have got")),
            When::Says { phrase } => format!("{} \"{phrase}\"", pick("says", "have said")),
        }
    }
}

/// Something an agent did that a wire may wait for.
#[derive(Clone, Debug, PartialEq)]
pub struct News {
    pub session: Id,
    pub at: Millis,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Finished,
    Failed,
    Asked,
    Edited(Vec<String>),
    Passed(String),
    Said(String),
}

/// Remembers what it saw of each session, so everything is news only once.
pub struct Eye {
    from: Millis,
    ends: FxHashMap<Id, Millis>,
    seen: FxHashSet<String>,
    /// The newest message of each session that can no longer change.
    settled: FxHashMap<Id, Id>,
}

impl Eye {
    /// What happened before `from` is not news.
    pub fn new(store: &Store, from: Millis) -> Self {
        let asks = store.permissions.iter().map(|ask| ask.id.clone());
        let seen = asks.chain(store.forms.iter().map(|form| form.id.clone())).collect();
        Self { from, ends: FxHashMap::default(), seen, settled: FxHashMap::default() }
    }

    /// Requests the agents wait on. They carry no time, so they count from when they were first seen.
    pub fn asks(&mut self, store: &Store, now: Millis) -> Vec<News> {
        let asks = store.permissions.iter().map(|ask| (&ask.id, &ask.session));
        asks.chain(store.forms.iter().map(|form| (&form.id, &form.session)))
            .filter(|(id, _)| self.seen.insert((*id).clone()))
            .map(|(_, session)| News { session: session.clone(), at: now, what: What::Asked })
            .collect()
    }

    pub fn look(&mut self, store: &Store, id: &Id) -> Vec<News> {
        let Some(session) = store.session(id) else { return Vec::new() };
        let mut news = self.work(store, id);
        news.extend(self.end(session, id));
        news
    }

    fn end(&mut self, session: &Session, id: &Id) -> Option<News> {
        let at = session.info.time.idle.filter(|at| *at >= self.from)?;
        // A list from the server may repeat an end with a slightly different time.
        if session.run.is_live() || self.ends.get(id).is_some_and(|last| at - last < 1_000.0) {
            return None;
        }
        self.ends.insert(id.clone(), at);
        let what = match session.info.outcome? {
            Outcome::Succeeded => What::Finished,
            Outcome::Failed => What::Failed,
            Outcome::Interrupted => return None,
        };
        Some(News { session: id.clone(), at, what })
    }

    fn work(&mut self, store: &Store, id: &Id) -> Vec<News> {
        let Some(transcript) = store.transcript(id) else { return Vec::new() };
        let start = self.settled.get(id).and_then(|known| transcript.position(known)).map_or(0, |ix| ix + 1);
        let mut news = Vec::new();
        let mut open = false;
        for message in &transcript.messages[start.min(transcript.messages.len())..] {
            open |= matches!(message.body, MessageBody::Assistant(_)) && message.time.completed.is_none();
            if !open {
                self.settled.insert(id.clone(), message.id.clone());
            }
            let MessageBody::Assistant(assistant) = &message.body else { continue };
            for part in &assistant.content {
                let Part::Tool(tool) = part else { continue };
                let at = tool.time.completed.unwrap_or_default();
                if at < self.from || !matches!(tool.state, ToolState::Completed { .. }) {
                    continue;
                }
                let what = match ToolKind::of(&tool.name) {
                    ToolKind::Edit => Some(fill::edits_of(tool).into_iter().map(|edit| edit.path).collect::<Vec<_>>())
                        .filter(|paths| !paths.is_empty())
                        .map(What::Edited),
                    ToolKind::Shell | ToolKind::Verify => passed(tool).map(What::Passed),
                    _ => None,
                };
                if let Some(what) = what
                    && self.seen.insert(tool.id.clone())
                {
                    news.push(News { session: id.clone(), at, what });
                }
            }
            let Some(at) = message.time.completed.filter(|at| *at >= self.from) else { continue };
            let said = fill::text_of(assistant);
            if !said.is_empty() && self.seen.insert(message.id.to_string()) {
                news.push(News { session: id.clone(), at, what: What::Said(said) });
            }
        }
        news
    }
}

/// The command of a check that passed. Without an exit code nobody can tell, so that does not count.
fn passed(tool: &ToolPart) -> Option<String> {
    let (input, metadata) = (tool.state.input()?, tool.state.metadata()?);
    let text = |keys: &[&str]| keys.iter().find_map(|key| input.get(key)?.as_str()).map(str::to_owned);
    let command = text(&["command", "code", "kind", "check"]).unwrap_or_else(|| tool.name.clone());
    if ToolKind::of(&tool.name) == ToolKind::Verify {
        return match metadata.get("status").and_then(Value::as_str) {
            Some("passed") => Some(command),
            Some(_) => None,
            None => zero_exit(metadata).then_some(command),
        };
    }
    const CHECKS: [&str; 11] =
        ["test", "typecheck", "tsc", "lint", "clippy", "build", "check", "jest", "vitest", "pytest", "ruff"];
    let words = command.split(|c: char| !c.is_alphanumeric()).collect::<Vec<_>>();
    (zero_exit(metadata) && words.iter().any(|word| CHECKS.contains(word))).then_some(command)
}

fn zero_exit(metadata: &Value) -> bool {
    ["exit", "exitCode", "code"].iter().find_map(|key| metadata.get(key)?.as_f64()) == Some(0.0)
}

/// One message that a wire produced, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Delivery {
    pub wire: u64,
    pub from: Id,
    pub to: Target,
    pub text: String,
    pub why: String,
    pub at: Millis,
    /// Waits on the wire for the user. Otherwise it goes out now.
    pub held: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fate {
    Held,
    Sent,
    Discarded,
    /// The wire had reached its limit for the hour.
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub at: Millis,
    pub wire: u64,
    pub from: String,
    pub to: String,
    pub fate: Fate,
    pub why: String,
    #[serde(default)]
    pub text: String,
}

/// Every wire, and what became of their messages.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Book {
    next: u64,
    pub wires: Vec<Wire>,
    /// Newest first.
    pub log: Vec<Entry>,
}

impl Book {
    pub fn wire(&self, id: u64) -> Option<&Wire> {
        self.wires.iter().find(|wire| wire.id == id)
    }

    pub fn wire_mut(&mut self, id: u64) -> Option<&mut Wire> {
        self.wires.iter_mut().find(|wire| wire.id == id)
    }

    pub fn held(&self) -> impl Iterator<Item = (&Wire, &Held)> {
        self.wires.iter().filter_map(|wire| Some((wire, wire.held.as_ref()?)))
    }

    pub fn remove(&mut self, id: u64) {
        self.wires.retain(|wire| wire.id != id);
    }

    /// Adds a wire that waits for `source` to finish. Drawing the same one twice gives the first back.
    pub fn draw(&mut self, store: &Store, source: Id, target: Target, now: Millis) -> Result<u64, &'static str> {
        self.join(store, vec![source], target, now)
    }

    pub fn join(&mut self, store: &Store, sources: Vec<Id>, target: Target, now: Millis) -> Result<u64, &'static str> {
        if sources.is_empty() {
            return Err("Pick an agent to wait for first.");
        }
        if target.session().is_some_and(|to| sources.contains(to)) {
            return Err("An agent cannot be wired to itself.");
        }
        let same = |wire: &&Wire| wire.sources == sources && wire.target == target && wire.when == When::Finishes;
        if let Some(known) = self.wires.iter().find(same) {
            return Ok(known.id);
        }
        self.next = self.next.max(self.wires.iter().map(|wire| wire.id).max().unwrap_or(0)) + 1;
        let done = if sources.len() > 1 { at_rest(store, &sources) } else { Vec::new() };
        self.wires.push(Wire {
            id: self.next,
            sources,
            agents: false,
            when: When::Finishes,
            target,
            message: When::Finishes.message().to_owned(),
            itself: false,
            every: Every::Once,
            per_hour: 6,
            paused: false,
            made: now,
            fired: 0,
            held: None,
            done,
            recent: Vec::new(),
            gone: None,
            capped: false,
        });
        self.guard(store);
        Ok(self.next)
    }

    /// Adds or removes a source. The last one stays.
    pub fn toggle_source(&mut self, store: &Store, id: u64, source: &Id) {
        let Some(wire) = self.wire_mut(id) else { return };
        if let Some(ix) = wire.sources.iter().position(|known| known == source) {
            if wire.sources.len() > 1 {
                wire.sources.remove(ix);
            }
        } else if wire.target.session() != Some(source) {
            wire.sources.push(source.clone());
        }
        wire.done = if wire.sources.len() > 1 && wire.when == When::Finishes {
            at_rest(store, &wire.sources)
        } else {
            Vec::new()
        };
        self.guard(store);
    }

    /// Changes the event, and the message too while it is still the suggested one.
    pub fn set_when(&mut self, store: &Store, id: u64, when: When) {
        let Some(wire) = self.wire_mut(id) else { return };
        if wire.message == wire.when.message() {
            wire.message = when.message().to_owned();
        }
        if wire.when.kind() != when.kind() {
            wire.done = if wire.sources.len() > 1 && when == When::Finishes {
                at_rest(store, &wire.sources)
            } else {
                Vec::new()
            };
        }
        wire.when = when;
    }

    /// Lets a wire that is used up, or in the middle of a round, start over.
    pub fn rearm(&mut self, id: u64, now: Millis) {
        let Some(wire) = self.wire_mut(id) else { return };
        (wire.fired, wire.made, wire.held, wire.capped) = (0, now, None, false);
        wire.done.clear();
        wire.recent.clear();
    }

    /// The wires whose messages can come back to where they started.
    pub fn loops(&self, store: &Store) -> FxHashSet<u64> {
        let on_loop = |start: &&Wire| {
            let mut queue: Vec<&Id> = start.target.session().into_iter().collect();
            let mut seen: FxHashSet<&Id> = queue.iter().copied().collect();
            while let Some(at) = queue.pop() {
                if start.source_of(store, at).is_some() {
                    return true;
                }
                let next = self.wires.iter().filter(|wire| wire.source_of(store, at).is_some());
                queue.extend(next.filter_map(|wire| wire.target.session()).filter(|to| seen.insert(to)));
            }
            false
        };
        self.wires.iter().filter(on_loop).map(|wire| wire.id).collect()
    }

    /// A loop needs an end, so a wire on one never runs for ever.
    pub fn guard(&mut self, store: &Store) {
        let loops = self.loops(store);
        for wire in self.wires.iter_mut().filter(|wire| wire.every == Every::Always && loops.contains(&wire.id)) {
            wire.every = Every::Rounds(ROUNDS.max(wire.fired));
        }
    }

    /// Turns news into messages. Held ones stay on their wire, the others are for the caller to send.
    pub fn feed(&mut self, news: &[News], store: &Store, now: Millis) -> Vec<Delivery> {
        self.guard(store);
        let mut out = Vec::new();
        for item in news {
            for wire in &mut self.wires {
                if wire.paused || wire.spent() || item.at + SLACK < wire.made || !hears(&wire.when, &item.what) {
                    continue;
                }
                let Some(source) = wire.source_of(store, &item.session).cloned() else { continue };
                if wire.sources.len() > 1 {
                    if !wire.done.contains(&source) {
                        wire.done.push(source);
                    }
                    if wire.done.len() < wire.sources.len() {
                        continue;
                    }
                }
                wire.recent.retain(|at| now - at < HOUR);
                let (from, to) = ends(wire, store);
                if wire.recent.len() >= wire.per_hour as usize {
                    if !wire.capped {
                        wire.capped = true;
                        let why = format!("It already sent {} in the last hour.", wire.per_hour);
                        let entry =
                            Entry { at: now, wire: wire.id, from, to, fate: Fate::Stopped, why, text: String::new() };
                        self.log.insert(0, entry);
                    }
                    continue;
                }
                let actors = if wire.sources.len() > 1 { wire.sources.clone() } else { vec![item.session.clone()] };
                let text = fill(&wire.message, store, &actors, wire.since(), Some(item));
                let why = why(wire, store, item);
                wire.fired += 1;
                wire.capped = false;
                wire.recent.push(now);
                wire.done.clear();
                let held = !wire.itself;
                if held {
                    wire.held = Some(Held { text: text.clone(), why: why.clone(), at: now });
                }
                self.log.insert(
                    0,
                    Entry {
                        at: now,
                        wire: wire.id,
                        from,
                        to,
                        fate: if held { Fate::Held } else { Fate::Sent },
                        why: why.clone(),
                        text: text.clone(),
                    },
                );
                let (wire, to, from) = (wire.id, wire.target.clone(), item.session.clone());
                out.push(Delivery { wire, from, to, text, why, at: now, held });
            }
        }
        self.log.truncate(LOG);
        out
    }

    fn note(&mut self, id: u64, store: &Store, fate: Fate, why: String, text: String, now: Millis) {
        let Some(wire) = self.wire(id) else { return };
        let (from, to) = ends(wire, store);
        self.log.insert(0, Entry { at: now, wire: id, from, to, fate, why, text });
        self.log.truncate(LOG);
    }

    /// The user sends the message that waits on a wire.
    pub fn release(&mut self, id: u64, store: &Store, now: Millis) -> Option<Delivery> {
        let wire = self.wire_mut(id)?;
        let held = wire.held.take()?;
        let (from, to) = (wire.sources.first()?.clone(), wire.target.clone());
        self.note(id, store, Fate::Sent, "You sent it.".into(), held.text.clone(), now);
        Some(Delivery { wire: id, from, to, text: held.text, why: "You sent it.".into(), at: now, held: false })
    }

    pub fn discard(&mut self, id: u64, store: &Store, now: Millis) {
        let Some(held) = self.wire_mut(id).and_then(|wire| wire.held.take()) else { return };
        self.note(id, store, Fate::Discarded, "You discarded it.".into(), held.text, now);
    }

    /// Sends the message as it stands, without waiting for the event.
    pub fn send_now(&mut self, id: u64, store: &Store, now: Millis) -> Option<Delivery> {
        let wire = self.wire(id)?;
        let (text, from, to) = (wire.preview(store), wire.sources.first()?.clone(), wire.target.clone());
        let why = "You did not wait for the event.".to_owned();
        self.note(id, store, Fate::Sent, why.clone(), text.clone(), now);
        Some(Delivery { wire: id, from, to, text, why, at: now, held: false })
    }

    /// Clears held messages that reached their agent another way, such as the line above the stage.
    pub fn confirm(&mut self, store: &Store, now: Millis) -> Vec<u64> {
        let arrived = |wire: &Wire| {
            let (Some(held), Some(to)) = (&wire.held, wire.target.session()) else { return false };
            let queued = store.inbox.get(to).is_some_and(|items| items.iter().any(|item| item.text() == held.text));
            queued
                || store.transcript(to).is_some_and(|known| {
                    let recent = known.messages.iter().rev().take_while(|known| known.time.created + SLACK >= held.at);
                    recent
                        .into_iter()
                        .any(|message| matches!(&message.body, MessageBody::User { text, .. } if *text == held.text))
                })
        };
        let ids: Vec<u64> = self.wires.iter().filter(|wire| arrived(wire)).map(|wire| wire.id).collect();
        for id in &ids {
            let Some(held) = self.wire_mut(*id).and_then(|wire| wire.held.take()) else { continue };
            self.note(*id, store, Fate::Sent, "You sent it.".into(), held.text, now);
        }
        ids
    }

    /// The new session a wire asked for exists now, so the wire ends there from here on.
    pub fn started(&mut self, id: u64, session: Id) {
        if let Some(wire) = self.wire_mut(id) {
            wire.target = Target::Session { id: session };
        }
    }

    /// Drops wires whose sessions have been gone for a week. An empty list only means nothing is loaded yet.
    pub fn tidy(&mut self, store: &Store, now: Millis) {
        if store.sessions.is_empty() {
            return;
        }
        self.wires.retain_mut(|wire| {
            let known = |id: &Id| store.session(id).is_some_and(|session| session.info.time.archived.is_none());
            let whole = wire.sources.iter().all(known) && wire.target.session().is_none_or(known);
            wire.gone = if whole { None } else { Some(wire.gone.unwrap_or(now)) };
            wire.gone.is_none_or(|since| now - since < WEEK)
        });
    }

    /// Sessions a wire names that are not in the store.
    pub fn missing(&self, store: &Store) -> Vec<Id> {
        let ids = self.wires.iter().flat_map(|wire| wire.sources.iter().chain(wire.target.session()));
        let mut missing: Vec<Id> = ids.filter(|id| store.session(id).is_none()).cloned().collect();
        missing.sort();
        missing.dedup();
        missing
    }

    /// All of `sources` done, then a new session looks at everything.
    pub fn reviewer(
        &mut self,
        store: &Store,
        sources: Vec<Id>,
        directory: String,
        now: Millis,
    ) -> Result<Vec<u64>, &'static str> {
        let id = self.join(store, sources, Target::New { directory, model: None }, now)?;
        if let Some(wire) = self.wire_mut(id) {
            wire.message = "Review the finished work of {name}. Read the changes yourself and do not trust the summaries.\n\n{summary}\n\nFiles changed:\n{files}\n\nList real problems first, each with the file and line. Do not edit anything."
                .into();
        }
        Ok(vec![id])
    }

    /// A writer and a critic answer each other for a few rounds.
    pub fn ping_pong(&mut self, store: &Store, writer: Id, critic: Id, now: Millis) -> Result<Vec<u64>, &'static str> {
        let there = self.draw(store, writer.clone(), Target::Session { id: critic.clone() }, now)?;
        let back = self.draw(store, critic, Target::Session { id: writer }, now)?;
        let words = [
            (
                there,
                "{name} has a new version:\n\n{summary}\n\nFiles it changed:\n{files}\n\nName the three most important problems. If there are none left, say that it is ready.",
            ),
            (
                back,
                "{name} looked at your work and wrote:\n\n{summary}\n\nFix what is right, and say what you did not change and why.",
            ),
        ];
        for (id, message) in words {
            if let Some(wire) = self.wire_mut(id) {
                wire.message = message.into();
                wire.every = Every::Rounds(ROUNDS);
            }
        }
        Ok(vec![there, back])
    }

    /// Each one starts when the one before it is done.
    pub fn baton(&mut self, store: &Store, line: &[Id], now: Millis) -> Result<Vec<u64>, &'static str> {
        line.windows(2)
            .map(|pair| {
                let id = self.draw(store, pair[0].clone(), Target::Session { id: pair[1].clone() }, now)?;
                if let Some(wire) = self.wire_mut(id) {
                    wire.message = "{name} is done, so it is your turn.\n\nWhat it said:\n{summary}\n\nFiles it changed:\n{files}\n\nCarry on from there.".into();
                }
                Ok(id)
            })
            .collect()
    }

    /// One finishes, and every agent beside it hears what changed.
    pub fn tell_others(&mut self, store: &Store, source: &Id, now: Millis) -> Result<Vec<u64>, &'static str> {
        let others = beside(store, source);
        if others.is_empty() {
            return Err("No other agent works beside this one right now.");
        }
        others.into_iter().map(|id| self.draw(store, source.clone(), Target::Session { id }, now)).collect()
    }
}

/// The agents that work beside `id`: under the same lead, or running in the same project.
pub fn beside(store: &Store, id: &Id) -> Vec<Id> {
    let Some(own) = store.session(id) else { return Vec::new() };
    let near = |other: &&Session| match &own.info.parent {
        Some(parent) => other.info.parent.as_ref() == Some(parent),
        None => other.info.parent.is_none() && other.info.project == own.info.project && other.run.is_live(),
    };
    store.sessions.values().filter(near).map(|other| other.info.id.clone()).filter(|other| other != id).collect()
}

fn at_rest(store: &Store, sources: &[Id]) -> Vec<Id> {
    let rests = |id: &&Id| {
        store
            .session(id)
            .is_some_and(|session| !session.run.is_live() && session.info.outcome == Some(Outcome::Succeeded))
    };
    sources.iter().filter(rests).cloned().collect()
}

fn hears(when: &When, what: &What) -> bool {
    match (when, what) {
        (When::Finishes, What::Finished) | (When::Fails, What::Failed) | (When::Asks, What::Asked) => true,
        (When::Edits { pattern }, What::Edited(paths)) => paths.iter().any(|path| matches_path(pattern, path)),
        (When::Passes { command }, What::Passed(ran)) => {
            ran.to_lowercase().contains(command.trim().to_lowercase().as_str())
        }
        // An empty phrase would match every word the agent writes.
        (When::Says { phrase }, What::Said(text)) => {
            !phrase.trim().is_empty() && text.to_lowercase().contains(phrase.trim().to_lowercase().as_str())
        }
        _ => false,
    }
}

/// `*` stands for anything. Without one, the pattern may be any part of the path.
pub fn matches_path(pattern: &str, path: &str) -> bool {
    let clean = |text: &str| text.trim().replace('\\', "/").to_lowercase();
    let (pattern, path) = (clean(pattern), clean(path));
    if !pattern.contains('*') {
        return path.contains(&pattern);
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    // A pattern names the end of a path, so its start may sit after any folder.
    let starts = std::iter::once(0).chain(path.match_indices('/').map(|(ix, _)| ix + 1));
    starts.into_iter().any(|start| {
        let Some(mut rest) = path[start..].strip_prefix(first) else { return false };
        for part in &parts[1..parts.len() - 1] {
            let Some(ix) = rest.find(part) else { return false };
            rest = &rest[ix + part.len()..];
        }
        rest.ends_with(last)
    })
}

fn why(wire: &Wire, store: &Store, item: &News) -> String {
    let who = name(store, &item.session);
    if wire.sources.len() > 1 {
        return format!("All {} are done. {who} was the last.", wire.sources.len());
    }
    match &item.what {
        What::Finished => format!("{who} finished."),
        What::Failed => format!("{who} failed."),
        What::Asked => format!("{who} asked something."),
        What::Edited(paths) => match &wire.when {
            When::Edits { pattern } => {
                let path = paths.iter().find(|path| matches_path(pattern, path)).unwrap_or(&paths[0]);
                format!("{who} edited {path}.")
            }
            _ => format!("{who} edited a file."),
        },
        What::Passed(command) => format!("{who} ran {command} and it passed."),
        What::Said(_) => format!("{who} said \"{}\".", wire.when.detail().unwrap_or_default().trim()),
    }
}

fn ends(wire: &Wire, store: &Store) -> (String, String) {
    let names: Vec<String> = wire.sources.iter().map(|id| name(store, id)).collect();
    let to = match &wire.target {
        Target::Session { id } => name(store, id),
        Target::New { directory, .. } => format!("New session in {}", folder(directory)),
    };
    (join(&names), to)
}

/// `id` first, then its lead, and so on up.
fn lineage(store: &Store, id: &Id) -> Vec<Id> {
    let mut line = vec![id.clone()];
    while let Some(parent) = store.session(&line[line.len() - 1]).and_then(|session| session.info.parent.clone()) {
        if line.contains(&parent) {
            break;
        }
        line.push(parent);
    }
    line
}

pub fn name(store: &Store, id: &Id) -> String {
    let title = store.session(id).and_then(|session| session.info.title.clone());
    title.filter(|title| !title.trim().is_empty()).unwrap_or_else(|| "a session that is gone".into())
}

pub fn folder(path: &str) -> &str {
    path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path)
}

pub(crate) fn join(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests;
