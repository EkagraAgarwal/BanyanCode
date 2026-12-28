//! A finished session as a file others can replay: `<name>.banyandemo.json`.
//!
//! The events are worked out from the saved transcript and its real times. Long waits are shortened,
//! private things are taken out, and text is stored whole: the word by word typing is made on replay,
//! so a person reading the file sees everything that is in it.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::demo::{Beat, Seed};
use crate::events::Event;
use crate::model::*;
use crate::store::Store;

mod redact;

pub use redact::{Owner, Redactor};

pub const EXTENSION: &str = "banyandemo.json";
const FORMAT: &str = "banyandemo";
const VERSION: u32 = 1;
/// The longest wait between two events in a replay.
const LONGEST_GAP: f64 = 2_500.0;
/// Time before the first event, so the app is on screen when it starts.
const LEAD_IN: u64 = 600;
/// Pieces one text is typed out in at most.
const MOST_STEPS: u64 = 400;
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
const LEFT_OUT: &str = "[left out when this demo was saved]";
/// What may stay of a tool call's input and result when output and file contents are left out.
const PLAIN_FIELDS: &[&str] = &[
    "path",
    "filePath",
    "file_path",
    "file",
    "files",
    "pattern",
    "query",
    "symbol",
    "name",
    "command",
    "url",
    "title",
    "description",
    "agent",
    "kind",
    "check",
    "workdir",
    "include",
    "sessionID",
    "status",
    "stage",
    "id",
    "variant",
];

/// How the waits were changed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Squeeze {
    pub longest_wait_ms: u64,
    pub waits_shortened: u32,
    pub time_removed_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Timed {
    /// Milliseconds since the event before it.
    pub after: u64,
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub data: Value,
}

/// The file. Times in the seed are milliseconds from the moment the replay opens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recording {
    pub format: String,
    pub version: u32,
    pub title: String,
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub squeeze: Squeeze,
    /// How often each kind of private thing was replaced.
    #[serde(default)]
    pub replaced: BTreeMap<String, u32>,
    #[serde(default)]
    pub tool_output_left_out: bool,
    /// Older messages or agents were not loaded, so they are not in here.
    #[serde(default)]
    pub incomplete: bool,
    pub active: Id,
    pub sessions: Vec<SessionInfo>,
    #[serde(default)]
    pub messages: Vec<(Id, Vec<Message>)>,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub agents: Vec<AgentInfo>,
    #[serde(default)]
    pub models: Vec<ModelInfo>,
    #[serde(default)]
    pub providers: Vec<ProviderInfo>,
    pub events: Vec<Timed>,
}

/// One session with its subagents, copied out of the store so the rest can happen off the UI thread.
#[derive(Clone, Debug, Default)]
pub struct Family {
    /// Parents before children. The first is the lead.
    sessions: Vec<(SessionInfo, Vec<Message>)>,
    running: HashSet<Id>,
    incomplete: bool,
    agents: Vec<AgentInfo>,
    models: Vec<ModelInfo>,
    providers: Vec<ProviderInfo>,
}

impl Family {
    pub fn gather(store: &Store, id: &str) -> Option<Self> {
        let root = store.root_of(id)?;
        let mut ids = vec![root.info.id.clone()];
        let mut ix = 0;
        while ix < ids.len() {
            for child in store.children(&ids[ix]) {
                if !ids.contains(&child.info.id) {
                    ids.push(child.info.id.clone());
                }
            }
            ix += 1;
        }
        let mut family = Self::default();
        for id in ids {
            let Some(session) = store.session(&id) else { continue };
            let transcript = store.transcript(&id).filter(|known| known.loaded);
            family.incomplete |= transcript.is_none_or(|known| known.older.is_some());
            if session.run.is_live() {
                family.running.insert(id);
            }
            let messages = transcript.map(|known| known.messages.clone()).unwrap_or_default();
            family.sessions.push((session.info.clone(), messages));
        }
        family.agents = store.agents.clone();
        family.models = store.models.clone();
        family.providers = store.providers.clone();
        Some(family)
    }

    fn folders(&self) -> Vec<String> {
        let mut folders: Vec<String> = Vec::new();
        for (info, _) in &self.sessions {
            if !info.location.directory.is_empty() && !folders.contains(&info.location.directory) {
                folders.push(info.location.directory.clone());
            }
        }
        folders
    }
}

/// Makes the file for `family`. Blocks for a moment on a long session.
pub fn record(mut family: Family, owner: &Owner, leave_out_output: bool) -> Result<Recording, String> {
    let mut left_out = 0;
    if leave_out_output {
        family.sessions.iter_mut().flat_map(|(_, messages)| messages).for_each(|message| trim(message, &mut left_out));
    }
    let raw = derive(&family)?;
    let mut redactor = Redactor::new(owner, &family.folders());
    let value = serde_json::to_value(&raw).map_err(|error| format!("The session could not be written: {error}."))?;
    let clean = redactor.value(value);
    let mut recording: Recording =
        serde_json::from_value(clean).map_err(|error| format!("The session could not be cleaned: {error}."))?;
    recording.tool_output_left_out = leave_out_output;
    recording.replaced = redactor.counts().clone();
    if left_out > 0 {
        recording.replaced.insert("tool output or file text".to_owned(), left_out);
    }
    Ok(recording)
}

impl Recording {
    pub fn write(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|error| format!("The demo could not be written: {error}."))
    }

    /// Reads a file someone made, and says in words what is wrong with it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim_start_matches('\u{feff}');
        let value: Value = serde_json::from_str(text).map_err(|error| {
            format!("This file is not complete JSON (line {}). It may have been cut short.", error.line())
        })?;
        if value.get("format").and_then(Value::as_str) != Some(FORMAT) {
            return Err("This is not a BanyanCode demo file.".to_owned());
        }
        match value.get("version").and_then(Value::as_u64) {
            Some(version) if version > u64::from(VERSION) => {
                return Err("A newer version of BanyanCode made this demo. Update the app to play it.".to_owned());
            }
            Some(1..) => {}
            _ => return Err("This demo file does not say which version it is.".to_owned()),
        }
        let recording: Self = serde_json::from_value(value)
            .map_err(|error| format!("Part of this demo file is missing or in the wrong shape: {error}."))?;
        if !recording.sessions.iter().any(|session| session.id == recording.active) {
            return Err("This demo file does not hold the session it should open on.".to_owned());
        }
        if recording.events.is_empty() {
            return Err("This demo file has no events, so there is nothing to play.".to_owned());
        }
        if let Some(event) = recording.events.iter().find(|event| !playable(&event.kind)) {
            return Err(format!("This demo file holds an event a demo cannot play: {}.", event.kind));
        }
        Ok(recording)
    }

    pub fn length(&self) -> u64 {
        self.events.iter().fold(0, |sum, event| sum.saturating_add(event.after))
    }

    pub fn seed(&self, now: Millis) -> Seed {
        let mut sessions = self.sessions.clone();
        for session in &mut sessions {
            let time = &mut session.time;
            time.created += now;
            time.updated += now;
            for slot in [&mut time.busy, &mut time.idle, &mut time.viewed, &mut time.archived] {
                *slot = slot.map(|at| at + now);
            }
        }
        let mut messages = self.messages.clone();
        messages.iter_mut().flat_map(|(_, messages)| messages).for_each(|message| shift(message, now));
        Seed {
            sessions,
            messages,
            projects: self.projects.clone(),
            agents: self.agents.clone(),
            models: self.models.clone(),
            providers: self.providers.clone(),
            commands: Vec::new(),
            limits: UsageLimits::default(),
            active: self.active.clone(),
            files: Vec::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
            diffs: Vec::new(),
        }
    }

    pub fn beats(&self, now: Millis) -> Vec<Beat> {
        let mut at = 0_u64;
        let mut cues: Vec<(u64, Event)> = Vec::with_capacity(self.events.len());
        // Where each part that is being written began.
        let mut open: BTreeMap<String, u64> = BTreeMap::new();
        for timed in &self.events {
            at = at.saturating_add(timed.after);
            let part = ["sessionID", "assistantMessageID", "ordinal"].map(|key| timed.data[key].to_string()).join(" ");
            if let Some(kind) = writing(&timed.kind, ".started") {
                open.insert(format!("{kind} {part}"), at);
            }
            if let Some(kind) = writing(&timed.kind, ".ended")
                && let Some(from) = open.remove(&format!("{kind} {part}"))
                && let Some(text) = timed.data["text"].as_str()
            {
                type_out(&mut cues, timed, kind, text, (from, at));
            }
            cues.push((at, event(&timed.id, &timed.kind, timed.data.clone())));
        }
        // Stable, so events of the same moment stay in the order they were made.
        cues.sort_by_key(|(at, _)| *at);
        let mut last = 0;
        cues.into_iter()
            .map(|(at, mut event)| {
                event.created = now + at as f64;
                let after = at - last;
                last = at;
                Beat { after, event }
            })
            .collect()
    }
}

fn playable(kind: &str) -> bool {
    ["session.", "form.", "permission."].iter().any(|prefix| kind.starts_with(prefix))
}

fn writing<'a>(kind: &'a str, end: &str) -> Option<&'a str> {
    kind.strip_prefix("session.")?.strip_suffix(end).filter(|kind| matches!(*kind, "text" | "reasoning"))
}

fn event(id: &str, kind: &str, data: Value) -> Event {
    Event { id: id.to_owned(), kind: kind.to_owned(), created: 0.0, data: data.into(), location: None }
}

/// Spreads a text over the time it took, a few words at a time.
fn type_out(cues: &mut Vec<(u64, Event)>, timed: &Timed, kind: &str, text: &str, (from, to): (u64, u64)) {
    let words: Vec<&str> = text.split_inclusive(' ').collect();
    let steps = ((to - from) / 40).min(words.len().div_ceil(2) as u64).min(MOST_STEPS) as usize;
    if steps < 2 {
        return;
    }
    let each = words.len().div_ceil(steps);
    let Value::Object(whole) = &timed.data else { return };
    let named: serde_json::Map<String, Value> =
        whole.iter().filter(|(key, _)| *key != "text").map(|(key, value)| (key.clone(), value.clone())).collect();
    for (ix, chunk) in words.chunks(each).enumerate() {
        let mut data = Value::Object(named.clone());
        data["delta"] = chunk.concat().into();
        let at = from.saturating_add((to - from) / (steps as u64 + 1) * (ix as u64 + 1));
        cues.push((at.min(to), event(&format!("{}_{ix}", timed.id), &format!("session.{kind}.delta"), data)));
    }
}

fn shift(message: &mut Message, by: Millis) {
    message.time.created += by;
    message.time.streamed = message.time.streamed.map(|at| at + by);
    message.time.completed = message.time.completed.map(|at| at + by);
    let MessageBody::Assistant(assistant) = &mut message.body else { return };
    for part in &mut assistant.content {
        let time = match part {
            Part::Tool(tool) => &mut tool.time,
            Part::Reasoning { time: Some(time), .. } => time,
            _ => continue,
        };
        time.created += by;
        time.ran = time.ran.map(|at| at + by);
        time.completed = time.completed.map(|at| at + by);
    }
}

/// Takes tool output, file contents and attachments out of one message.
fn trim(message: &mut Message, count: &mut u32) {
    let mut blank = |text: &mut String| {
        if !text.is_empty() {
            *text = LEFT_OUT.to_owned();
            *count += 1;
        }
    };
    match &mut message.body {
        MessageBody::User { files, .. } => files.iter_mut().for_each(|file| {
            if !file.data.is_empty() {
                file.data.clear();
                *count += 1;
            }
        }),
        MessageBody::System { text, .. } => blank(text),
        MessageBody::Shell { command, output, .. } => {
            first_line(command);
            if let Some(output) = output {
                blank(&mut output.output);
            }
        }
        MessageBody::Idle { error: Some(error), .. } => blank(&mut error.message),
        MessageBody::Assistant(assistant) => {
            if let Some(error) = &mut assistant.error {
                blank(&mut error.message);
            }
            for part in &mut assistant.content {
                let Part::Tool(tool) = part else { continue };
                match &mut tool.state {
                    ToolState::Streaming { input } => input.clear(),
                    ToolState::Running { input, metadata } => [input, metadata].into_iter().for_each(plain),
                    ToolState::Completed { input, content, metadata }
                    | ToolState::Error { input, content, metadata, .. } => {
                        [input, metadata].into_iter().for_each(plain);
                        if !content.is_empty() {
                            *content = vec![ToolContent::Text { text: LEFT_OUT.to_owned() }];
                            *count += 1;
                        }
                    }
                }
                if let ToolState::Error { error, .. } = &mut tool.state
                    && !error.message.is_empty()
                {
                    error.message = LEFT_OUT.to_owned();
                }
            }
        }
        _ => {}
    }
}

/// Keeps numbers, switches and the fields that only name something.
fn plain(value: &mut Value) {
    let Value::Object(map) = value else {
        if value.is_string() || value.is_array() {
            *value = Value::Null;
        }
        return;
    };
    for (key, value) in map.iter_mut() {
        let known = PLAIN_FIELDS.contains(&key.as_str());
        match value {
            Value::String(text) if known => first_line(text),
            Value::Array(items) if known && items.iter().all(Value::is_string) => {}
            Value::Number(_) | Value::Bool(_) | Value::Null => {}
            Value::Object(_) => plain(value),
            _ => *value = LEFT_OUT.into(),
        }
    }
}

/// A command can carry a whole file in a here-document, so only its first line stays.
fn first_line(text: &mut String) {
    if let Some(end) = text.find(['\n', '\r']) {
        text.truncate(end);
        text.push_str(" ...");
    }
}

/// One event at the time it really happened.
struct Raw {
    at: Millis,
    kind: &'static str,
    id: String,
    data: Value,
}

struct Writer {
    session: Id,
    /// Nothing that comes later may be dated before this.
    floor: Millis,
    raws: Vec<Raw>,
}

impl Writer {
    fn push(&mut self, at: Millis, kind: &'static str, mut data: Value) -> Millis {
        data["sessionID"] = json!(self.session);
        let id = format!("evt_replay_{}_{}", self.session, self.raws.len());
        let at = at.max(self.floor);
        self.raws.push(Raw { at, kind, id, data });
        at
    }

    /// The store names such a message after the event that made it.
    fn append(&mut self, message: &Message, kind: &'static str, data: Value) {
        self.floor = self.push(message.time.created, kind, data);
        if let Some(raw) = self.raws.last_mut() {
            raw.id = message.id.strip_prefix("msg_").map_or_else(|| message.id.to_string(), |id| format!("evt_{id}"));
        }
    }
}

/// The replay without any cleaning. Fails when there is nothing to replay.
fn derive(family: &Family) -> Result<Recording, String> {
    let Some((root, _)) = family.sessions.first() else { return Err("This session is not open.".to_owned()) };
    let mut raws: Vec<Raw> = Vec::new();
    for (ix, (info, messages)) in family.sessions.iter().enumerate() {
        let mut writer = Writer { session: info.id.clone(), floor: f64::NEG_INFINITY, raws: Vec::new() };
        if ix > 0 {
            writer.floor = writer.push(
                info.time.created,
                "session.created",
                json!({
                    "parentID": info.parent, "projectID": "project", "title": info.title,
                    "agent": info.agent, "model": info.model, "location": info.location,
                }),
            );
        }
        transcript(&mut writer, info, messages, family.running.contains(&info.id));
        // Tools of one message can overlap, so the order within a session is by time too.
        writer.raws.sort_by(|a, b| a.at.total_cmp(&b.at));
        raws.append(&mut writer.raws);
    }
    if raws.iter().all(|raw| raw.kind == "session.created") {
        return Err("This session has no messages yet, so there is nothing to replay.".to_owned());
    }
    raws.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut squeeze = Squeeze { longest_wait_ms: LONGEST_GAP as u64, ..Default::default() };
    let mut last = raws.first().map_or(0.0, |raw| raw.at);
    let mut events: Vec<Timed> = raws
        .into_iter()
        .map(|raw| {
            let gap = (raw.at - last).max(0.0);
            last = raw.at;
            if gap > LONGEST_GAP {
                squeeze.waits_shortened += 1;
                squeeze.time_removed_ms += (gap - LONGEST_GAP) as u64;
            }
            Timed { after: gap.min(LONGEST_GAP) as u64, id: raw.id, kind: raw.kind.to_owned(), data: raw.data }
        })
        .collect();
    if let Some(first) = events.first_mut() {
        first.after = LEAD_IN;
    }

    let title = root.title.clone().unwrap_or_else(|| "A recorded session".to_owned());
    let lead = SessionInfo {
        project: "project".to_owned(),
        cost: 0.0,
        tokens: Tokens::default(),
        outcome: None,
        time: SessionTime::default(),
        metadata: Default::default(),
        revert: None,
        parent: None,
        ..root.clone()
    };
    let (agents, models, providers) = catalog(family);
    Ok(Recording {
        format: FORMAT.to_owned(),
        version: VERSION,
        about: "Recorded from a real session. No model runs in the replay.".to_owned(),
        title,
        squeeze,
        replaced: BTreeMap::new(),
        tool_output_left_out: false,
        incomplete: family.incomplete,
        active: root.id.clone(),
        // The store drops messages of sessions it holds no transcript for, so each one gets an empty one.
        messages: family.sessions.iter().map(|(info, _)| (info.id.clone(), Vec::new())).collect(),
        sessions: vec![lead],
        projects: vec![Project {
            id: "project".to_owned(),
            canonical: root.location.directory.clone(),
            ..Default::default()
        }],
        agents,
        models,
        providers,
        events,
    })
}

/// Only what the recorded sessions used, and no descriptions, which can be private.
fn catalog(family: &Family) -> (Vec<AgentInfo>, Vec<ModelInfo>, Vec<ProviderInfo>) {
    let mut agents: HashSet<&str> = HashSet::new();
    let mut models: HashSet<(&str, &str)> = HashSet::new();
    for (info, messages) in &family.sessions {
        agents.extend(info.agent.as_deref());
        models.extend(info.model.as_ref().map(|model| (model.provider.as_str(), model.id.as_str())));
        for message in messages {
            if let MessageBody::Assistant(assistant) = &message.body {
                agents.insert(&assistant.agent);
                models.insert((&assistant.model.provider, &assistant.model.id));
            }
        }
    }
    (
        family
            .agents
            .iter()
            .filter(|agent| agents.contains(agent.id.as_str()) || agents.contains(agent.name.as_str()))
            .map(|agent| AgentInfo { description: None, ..agent.clone() })
            .collect(),
        family.models.iter().filter(|model| models.contains(&(&*model.provider, &*model.id))).cloned().collect(),
        family.providers.iter().filter(|one| models.iter().any(|(provider, _)| *provider == one.id)).cloned().collect(),
    )
}

fn transcript(writer: &mut Writer, info: &SessionInfo, messages: &[Message], running: bool) {
    let mut started = false;
    let (mut cost, mut tokens) = (0.0, Tokens::default());
    for message in messages {
        let at = message.time.created;
        match &message.body {
            MessageBody::User { text, files } => {
                let mut payload = json!({ "text": text });
                if !files.is_empty() {
                    payload["files"] = json!(files);
                }
                let item = json!({ "type": "user", "payload": payload, "delivery": "steer" });
                let at = writer.push(at, "session.inbox.enqueued", json!({ "inboxID": message.id, "item": item }));
                writer.floor = writer.push(at, "session.inbox.delivered", json!({ "inboxID": message.id }));
            }
            MessageBody::Synthetic { text, description } => {
                writer.append(message, "session.synthetic", json!({ "text": text, "description": description }));
            }
            MessageBody::System { text, description } => {
                let source = description.as_ref().map(|text| text.trim_start_matches("Instructions updated: "));
                let mut data = json!({ "text": text });
                if let Some(source) = source {
                    data["delta"] = json!({ source: true });
                }
                writer.append(message, "session.instructions.updated", data);
            }
            MessageBody::Skill { name } => writer.append(message, "session.skill.activated", json!({ "name": name })),
            MessageBody::AgentSwitched { agent } => {
                writer.append(message, "session.agent.selected", json!({ "agent": agent }));
            }
            MessageBody::ModelSwitched { model } => {
                writer.append(message, "session.model.selected", json!({ "model": model }));
            }
            MessageBody::Shell { command, status, exit, output, shell } => {
                let begun = json!({ "id": shell, "command": command, "status": "running" });
                writer.append(message, "session.shell.started", json!({ "shell": begun }));
                if let Some(done) = message.time.completed {
                    let ended = json!({ "id": shell, "command": command, "status": status, "exit": exit });
                    writer.push(done, "session.shell.ended", json!({ "shell": ended, "output": output }));
                }
            }
            MessageBody::Compaction { status, reason, summary } => {
                let begun = json!({ "reason": reason, "inputID": message.id });
                writer.floor = writer.push(at, "session.compaction.started", begun);
                let done = message.time.completed.unwrap_or(at);
                match status.as_str() {
                    "completed" => writer.push(done, "session.compaction.ended", json!({ "text": summary })),
                    "failed" => writer.push(done, "session.compaction.failed", json!({})),
                    _ => continue,
                };
            }
            MessageBody::Idle { outcome, error } => {
                started = false;
                writer.append(message, ending(*outcome), json!({ "error": error }));
            }
            MessageBody::Assistant(assistant) => {
                if !std::mem::replace(&mut started, true) {
                    writer.push(at, "session.execution.started", json!({}));
                }
                step(writer, message, assistant);
                cost += assistant.cost.unwrap_or_default();
                if let Some(used) = assistant.tokens {
                    tokens = sum(tokens, used);
                }
                writer.push(writer.floor, "session.usage.updated", json!({ "cost": cost, "tokens": tokens }));
            }
            MessageBody::Unknown => {}
        }
    }
    if messages.is_empty() {
        return;
    }
    writer.push(writer.floor, "session.usage.updated", json!({ "cost": info.cost, "tokens": info.tokens }));
    // Older servers save no end, and without one the agent would look busy forever.
    if started && !running {
        writer.push(writer.floor, ending(info.outcome), json!({}));
    }
}

fn ending(outcome: Option<Outcome>) -> &'static str {
    match outcome {
        Some(Outcome::Failed) => "session.execution.failed",
        Some(Outcome::Interrupted) => "session.execution.interrupted",
        _ => "session.execution.succeeded",
    }
}

fn sum(a: Tokens, b: Tokens) -> Tokens {
    Tokens {
        input: a.input + b.input,
        output: a.output + b.output,
        reasoning: a.reasoning + b.reasoning,
        cache: CacheTokens { read: a.cache.read + b.cache.read, write: a.cache.write + b.cache.write },
    }
}

/// One assistant message: its start, its parts and its end.
fn step(writer: &mut Writer, message: &Message, assistant: &Assistant) {
    let of = |mut data: Value| {
        data["assistantMessageID"] = json!(message.id);
        data
    };
    let snapshot = assistant.snapshot.clone().unwrap_or_default();
    let begun = json!({ "agent": assistant.agent, "model": assistant.model, "snapshot": snapshot.start });
    let start = writer.push(message.time.created, "session.step.started", of(begun));
    writer.floor = start;
    let done = message.time.streamed.or(message.time.completed);
    // Parts begin in the order they are listed, while each may end after the next has begun.
    let (mut begun, mut last) = (start, start);
    let (mut texts, mut thoughts) = (0, 0);
    for (ix, part) in assistant.content.iter().enumerate() {
        match part {
            Part::Text { text } => {
                // Text carries no time: it was written between the parts around it.
                let next = assistant.content[ix + 1..].iter().find_map(|part| match part {
                    Part::Tool(tool) => Some(tool.time.created),
                    Part::Reasoning { time, .. } => time.map(|time| time.created),
                    _ => None,
                });
                let end = next.or(done).unwrap_or(last).max(last);
                writer.push(last, "session.text.started", of(json!({ "ordinal": texts })));
                writer.push(end, "session.text.ended", of(json!({ "ordinal": texts, "text": text })));
                texts += 1;
                (begun, last) = (last, end);
            }
            Part::Reasoning { text, time } => {
                let from = time.map_or(last, |time| time.created).max(begun);
                let end = time.and_then(|time| time.completed).unwrap_or(from).max(from);
                writer.push(from, "session.reasoning.started", of(json!({ "ordinal": thoughts })));
                writer.push(end, "session.reasoning.ended", of(json!({ "ordinal": thoughts, "text": text })));
                thoughts += 1;
                (begun, last) = (from, last.max(end));
            }
            Part::Tool(part) => {
                let from = part.time.created.max(begun);
                last = last.max(tool(writer, part, from, &of));
                begun = from;
            }
            Part::Unknown => {}
        }
    }
    if let Some(at) = message.time.streamed {
        writer.push(at, "session.step.streamed", of(json!({})));
    }
    let Some(done) = message.time.completed else {
        writer.floor = last;
        return;
    };
    let failed = assistant.error.is_some();
    let mut end = json!({ "finish": assistant.finish, "cost": assistant.cost, "tokens": assistant.tokens });
    if let Some(error) = &assistant.error {
        end["error"] = json!(error);
    }
    if snapshot.end.is_some() || !snapshot.files.is_empty() {
        end["snapshot"] = json!(snapshot.end);
        end["files"] = json!(snapshot.files);
    }
    let kind = if failed { "session.step.failed" } else { "session.step.ended" };
    writer.floor = writer.push(done.max(last), kind, of(end));
}

/// One tool call. Returns when it ended.
fn tool(writer: &mut Writer, part: &ToolPart, from: Millis, of: &impl Fn(Value) -> Value) -> Millis {
    let id = &part.id;
    writer.push(from, "session.tool.input.started", of(json!({ "id": id, "name": part.name })));
    let ran = part.time.ran.unwrap_or(from).max(from);
    let empty = |input: &Value| input.as_object().is_some_and(serde_json::Map::is_empty);
    let call = |input: &Value| of(json!({ "id": id, "input": input }));
    let done = part.time.completed.unwrap_or(ran).max(ran);
    match &part.state {
        ToolState::Streaming { input } => {
            writer.push(from, "session.tool.input.ended", of(json!({ "id": id, "text": input })));
            from
        }
        ToolState::Running { input, metadata } => {
            writer.push(ran, "session.tool.called", call(input));
            if !metadata.is_null() && !empty(metadata) {
                writer.push(ran, "session.tool.progress", of(json!({ "id": id, "metadata": metadata })));
            }
            ran
        }
        ToolState::Completed { input, content, metadata } => {
            writer.push(ran, "session.tool.called", call(input));
            let data = json!({ "id": id, "content": content, "metadata": metadata });
            writer.push(done, "session.tool.success", of(data))
        }
        ToolState::Error { input, error, content, metadata } => {
            // A call that failed while it was being written never ran.
            if part.time.ran.is_some() || !empty(input) {
                writer.push(ran, "session.tool.called", call(input));
            }
            let data = json!({ "id": id, "error": error, "content": content, "metadata": metadata });
            writer.push(done, "session.tool.failed", of(data))
        }
    }
}

#[cfg(test)]
mod tests;
