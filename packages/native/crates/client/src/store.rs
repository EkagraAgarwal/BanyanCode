//! The live state of every session, kept current by server events.
//!
//! The store is a pure reducer: `apply` takes one event and reports what
//! changed, so a view repaints only for changes it shows. Nothing here blocks,
//! allocates per frame or knows about the UI.

use std::sync::Arc;

use indexmap::IndexMap;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;

use crate::events::Event;
use crate::model::*;

/// One thing that changed. Views subscribe and ignore what they do not show.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// The set or order of sessions.
    Sessions,
    /// One session's info or run state.
    Session(Id),
    /// Messages were added, removed or replaced as a whole.
    Transcript(Id),
    /// One message changed in place (streaming text, a tool finishing).
    Message {
        session: Id,
        message: Id,
    },
    Inbox(Id),
    Permissions,
    Forms,
    /// Agents, models, providers or commands should be fetched again.
    Catalog,
    /// The working tree or branch may have changed.
    Files,
    /// A BanyanCode plugin event: `rpc.<name>` with its payload.
    Rpc {
        name: String,
        data: Arc<Value>,
    },
}

/// What a session is doing right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunState {
    #[default]
    Idle,
    /// Waiting for the model to answer.
    Thinking,
    /// Text is arriving.
    Writing,
    /// A tool is running.
    Working,
    /// The provider failed and a retry is scheduled.
    Retrying,
    Failed,
    Interrupted,
}

impl RunState {
    pub fn is_live(self) -> bool {
        matches!(self, Self::Thinking | Self::Writing | Self::Working | Self::Retrying)
    }
}

#[derive(Clone, Debug)]
pub struct Session {
    pub info: SessionInfo,
    pub run: RunState,
    /// Local time of the last event, for pulses that fade after activity.
    pub last_activity: Millis,
}

#[derive(Clone, Debug, Default)]
pub struct Transcript {
    pub messages: Vec<Message>,
    index: FxHashMap<Id, usize>,
    /// Cursor for older messages, when the server has more.
    pub older: Option<String>,
    pub loaded: bool,
}

impl Transcript {
    pub fn get(&self, id: &str) -> Option<&Message> {
        self.index.get(id).map(|&ix| &self.messages[ix])
    }

    pub fn position(&self, id: &str) -> Option<usize> {
        self.index.get(id).copied()
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Message> {
        let ix = *self.index.get(id)?;
        self.messages.get_mut(ix)
    }

    fn upsert(&mut self, message: Message) {
        if let Some(&ix) = self.index.get(&message.id) {
            self.messages[ix] = message;
            return;
        }
        self.index.insert(message.id.clone(), self.messages.len());
        self.messages.push(message);
    }

    fn reindex(&mut self) {
        self.index = self.messages.iter().enumerate().map(|(ix, message)| (message.id.clone(), ix)).collect();
    }

    fn assistant(&mut self, id: &str) -> Option<&mut Assistant> {
        match &mut self.get_mut(id)?.body {
            MessageBody::Assistant(assistant) => Some(assistant),
            _ => None,
        }
    }

    fn last_assistant(&mut self) -> Option<&mut Assistant> {
        self.messages.iter_mut().rev().find_map(|message| match &mut message.body {
            MessageBody::Assistant(assistant) => Some(assistant),
            _ => None,
        })
    }

    fn open_assistant(&mut self) -> Option<&mut MessageTime> {
        self.messages.iter_mut().rev().find_map(|message| {
            let open = matches!(message.body, MessageBody::Assistant(_)) && message.time.completed.is_none();
            open.then_some(&mut message.time)
        })
    }

    fn tool(&mut self, message: &str, tool: &str) -> Option<&mut ToolPart> {
        self.assistant(message)?.content.iter_mut().rev().find_map(|part| match part {
            Part::Tool(part) if part.id == tool => Some(part),
            _ => None,
        })
    }
}

#[derive(Default)]
pub struct Store {
    pub sessions: IndexMap<Id, Session>,
    pub transcripts: FxHashMap<Id, Transcript>,
    pub inbox: FxHashMap<Id, Vec<InboxItem>>,
    pub permissions: Vec<PermissionRequest>,
    pub forms: Vec<FormInfo>,
    pub projects: Vec<Project>,
    pub agents: Vec<AgentInfo>,
    pub models: Vec<ModelInfo>,
    pub providers: Vec<ProviderInfo>,
    pub commands: Vec<CommandInfo>,
    pub limits: Option<UsageLimits>,
    awaited: FxHashMap<Id, Awaited>,
}

/// What happened in a session while its transcript was on the way.
#[derive(Default)]
struct Awaited {
    requests: usize,
    /// Each event with the waiting prompt it delivered.
    events: Vec<(Event, Option<InboxItem>)>,
}

impl Store {
    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.get(id)
    }

    pub fn transcript(&self, id: &str) -> Option<&Transcript> {
        self.transcripts.get(id)
    }

    /// Direct subagents of a session, oldest first.
    pub fn children(&self, id: &str) -> Vec<&Session> {
        let mut children: Vec<_> =
            self.sessions.values().filter(|session| session.info.parent.as_deref() == Some(id)).collect();
        children.sort_by(|a, b| a.info.time.created.total_cmp(&b.info.time.created));
        children
    }

    /// A session and all its subagents, parents before children, siblings oldest first.
    pub fn family(&self, id: &Id) -> Vec<Id> {
        let mut children: FxHashMap<&str, Vec<&Session>> = FxHashMap::default();
        for session in self.sessions.values() {
            if let Some(parent) = session.info.parent.as_deref() {
                children.entry(parent).or_default().push(session);
            }
        }
        let mut family = vec![id.clone()];
        let mut ix = 0;
        while ix < family.len() {
            if let Some(mut found) = children.remove(&*family[ix]) {
                found.sort_by(|a, b| a.info.time.created.total_cmp(&b.info.time.created));
                // Only `id` could come up twice: every other session is listed under one parent.
                family.extend(found.into_iter().map(|child| child.info.id.clone()).filter(|child| child != id));
            }
            ix += 1;
        }
        family
    }

    /// The session at the top of the tree `id` belongs to.
    pub fn root_of(&self, id: &str) -> Option<&Session> {
        let mut current = self.sessions.get(id)?;
        let mut seen = FxHashSet::default();
        while let Some(parent) = current.info.parent.as_deref() {
            if !seen.insert(current.info.id.clone()) {
                break;
            }
            let Some(next) = self.sessions.get(parent) else { break };
            current = next;
        }
        Some(current)
    }

    /// Top-level sessions, most recently used first.
    pub fn roots(&self) -> Vec<&Session> {
        let mut roots: Vec<_> = self
            .sessions
            .values()
            .filter(|session| session.info.parent.is_none() && session.info.time.archived.is_none())
            .collect();
        roots.sort_by(|a, b| b.info.time.updated.total_cmp(&a.info.time.updated));
        roots
    }

    pub fn model(&self, reference: &ModelRef) -> Option<&ModelInfo> {
        self.models.iter().find(|model| model.id == reference.id && model.provider == reference.provider)
    }

    /// Share of the model's context window the last finished step used, 0 to 1.
    pub fn context_used(&self, id: &str) -> Option<f32> {
        let transcript = self.transcripts.get(id)?;
        let (model, tokens) = transcript.messages.iter().rev().find_map(|message| match &message.body {
            MessageBody::Assistant(assistant) => assistant.tokens.map(|tokens| (&assistant.model, tokens)),
            _ => None,
        })?;
        let limit = self.model(model)?.limit.context;
        (limit > 0.0).then(|| (tokens.total() / limit).clamp(0.0, 1.0) as f32)
    }

    pub fn set_sessions(&mut self, sessions: Vec<SessionInfo>) -> Change {
        for info in sessions {
            self.put_session(info);
        }
        Change::Sessions
    }

    pub fn put_session(&mut self, info: SessionInfo) -> Change {
        let id = info.id.clone();
        match self.sessions.get_mut(&id) {
            Some(session) => session.info = info,
            None => {
                let run = resting(info.outcome);
                self.sessions.insert(id.clone(), Session { last_activity: info.time.updated, info, run });
                return Change::Sessions;
            }
        }
        Change::Session(id)
    }

    /// Marks exactly the listed sessions as running, after a (re)connect.
    pub fn set_active(&mut self, active: &[String]) {
        let active: FxHashSet<&str> = active.iter().map(String::as_str).collect();
        for session in self.sessions.values_mut() {
            let running = active.contains(&*session.info.id);
            if running && !session.run.is_live() {
                session.run = RunState::Thinking;
            }
            if !running && session.run.is_live() {
                session.run = resting(session.info.outcome);
            }
        }
    }

    pub fn set_permissions(&mut self, dir: &str, listed: Vec<PermissionRequest>) {
        let mut known = std::mem::take(&mut self.permissions);
        known.retain(|ask| self.elsewhere(&ask.session, dir) && listed.iter().all(|other| other.id != ask.id));
        known.extend(listed);
        self.permissions = known;
    }

    pub fn set_forms(&mut self, dir: &str, listed: Vec<FormInfo>) {
        let mut known = std::mem::take(&mut self.forms);
        known.retain(|form| self.elsewhere(&form.session, dir) && listed.iter().all(|other| other.id != form.id));
        known.extend(listed);
        self.forms = known;
    }

    fn elsewhere(&self, session: &str, dir: &str) -> bool {
        self.sessions.get(session).is_some_and(|session| session.info.location.directory != dir)
    }

    /// Call before asking the server for a transcript. The copy it sends may be older than events that
    /// arrive before it, so [`Store::set_messages`] applies those again.
    pub fn await_messages(&mut self, session: &Id) {
        self.awaited.entry(session.clone()).or_default().requests += 1;
    }

    /// Call when a transcript asked for will not come.
    pub fn give_up_messages(&mut self, session: &Id) {
        drop(self.missed(session));
    }

    fn missed(&mut self, session: &Id) -> Vec<(Event, Option<InboxItem>)> {
        let Some(awaited) = self.awaited.get_mut(session) else { return Vec::new() };
        awaited.requests -= 1;
        if awaited.requests > 0 {
            return awaited.events.clone();
        }
        self.awaited.remove(session).unwrap_or_default().events
    }

    /// Replaces a transcript with the server's copy. `messages` is oldest first.
    pub fn set_messages(&mut self, session: &Id, messages: Vec<Message>, older: Option<String>) -> Change {
        let transcript = self.transcripts.entry(session.clone()).or_default();
        transcript.messages = messages;
        transcript.older = older;
        transcript.loaded = true;
        transcript.reindex();
        for (event, delivered) in self.missed(session) {
            let inbox = self.inbox.entry(session.clone()).or_default();
            inbox.extend(delivered.filter(|item| inbox.iter().all(|known| known.id != item.id)));
            self.apply_event(&event);
        }
        Change::Transcript(session.clone())
    }

    pub fn keep_transcripts(&mut self, keep: &[Id]) {
        self.transcripts.retain(|id, _| keep.contains(id));
    }

    /// Adds an older page in front. `messages` is oldest first.
    pub fn prepend_messages(&mut self, session: &Id, mut messages: Vec<Message>, older: Option<String>) -> Change {
        let transcript = self.transcripts.entry(session.clone()).or_default();
        messages.retain(|message| !transcript.index.contains_key(&message.id));
        for ix in transcript.index.values_mut() {
            *ix += messages.len();
        }
        transcript.index.extend(messages.iter().enumerate().map(|(ix, message)| (message.id.clone(), ix)));
        messages.append(&mut transcript.messages);
        transcript.messages = messages;
        transcript.older = older;
        Change::Transcript(session.clone())
    }

    /// Applies one server event and says what it changed.
    pub fn apply(&mut self, event: &Event) -> Vec<Change> {
        if let Some(session) = event.str("sessionID")
            && let Some(awaited) = self.awaited.get_mut(session)
            && event.kind.starts_with("session.")
        {
            let item = event.str("inboxID").filter(|_| event.kind == "session.inbox.delivered");
            let item = item.and_then(|id| self.inbox.get(session)?.iter().find(|item| *item.id == *id));
            awaited.events.push((event.clone(), item.cloned()));
        }
        self.apply_event(event)
    }

    fn apply_event(&mut self, event: &Event) -> Vec<Change> {
        if let Some(name) = event.kind.strip_prefix("rpc.") {
            return vec![Change::Rpc { name: name.to_owned(), data: event.data.clone() }];
        }
        let Some(kind) = event.kind.strip_prefix("session.") else {
            return self.apply_global(event);
        };
        let Some(id) = event.str("sessionID") else {
            return Vec::new();
        };
        // Text arrives hundreds of times a second, so known ids are shared instead of copied.
        let Some((_, known, session)) = self.sessions.get_full_mut(id) else {
            return self.apply_session(kind, id.into(), event);
        };
        session.last_activity = event.created;
        if touches(kind) {
            session.info.time.updated = event.created;
        }
        let id = known.clone();
        self.apply_session(kind, id, event)
    }

    fn apply_global(&mut self, event: &Event) -> Vec<Change> {
        match event.kind.as_str() {
            "permission.asked" => {
                let Some(request) = read::<PermissionRequest>(Some(&event.data)) else {
                    return vec![Change::Permissions];
                };
                self.permissions.retain(|known| known.id != request.id);
                self.permissions.push(request);
                vec![Change::Permissions]
            }
            "permission.replied" => {
                let id = event.str("requestID").or_else(|| event.str("id")).unwrap_or_default().to_owned();
                self.permissions.retain(|known| known.id != id);
                vec![Change::Permissions]
            }
            "form.created" => {
                let Some(form) = read::<FormInfo>(event.data.get("form")) else {
                    return vec![Change::Forms];
                };
                self.forms.retain(|known| known.id != form.id);
                self.forms.push(form);
                vec![Change::Forms]
            }
            "form.replied" | "form.cancelled" => {
                let id = event.str("id").unwrap_or_default().to_owned();
                self.forms.retain(|known| known.id != id);
                vec![Change::Forms]
            }
            kind if kind.starts_with("filesystem.") || kind.starts_with("vcs.") || kind.starts_with("worktree.") => {
                vec![Change::Files]
            }
            kind if [
                "model.",
                "provider.",
                "agent.",
                "command.",
                "credential.",
                "integration.",
                "models-dev.",
                "mcp.",
            ]
            .iter()
            .any(|prefix| kind.starts_with(prefix)) =>
            {
                vec![Change::Catalog]
            }
            _ => Vec::new(),
        }
    }

    fn apply_session(&mut self, kind: &str, id: Id, event: &Event) -> Vec<Change> {
        let session = || Change::Session(id.clone());
        let transcript = || Change::Transcript(id.clone());
        match kind {
            "created" | "forked" => {
                // A fork's event carries no project or location; the server copies the source's.
                let mut value = (*event.data).clone();
                if let Value::Object(map) = &mut value {
                    map.insert("id".into(), Value::from(&*id));
                    map.insert(
                        "time".into(),
                        serde_json::json!({ "created": event.created, "updated": event.created }),
                    );
                    if kind == "forked" {
                        // A fork's `parentID` names the session it copied, not one it works for.
                        let source = map.remove("parentID");
                        self.inherit(source.as_ref().and_then(Value::as_str), map);
                    }
                }
                match decode::<SessionInfo>(value) {
                    Some(info) if !self.sessions.contains_key(&id) => vec![self.put_session(info)],
                    _ => vec![session()],
                }
            }
            "deleted" => {
                self.sessions.shift_remove(&id);
                self.transcripts.remove(&id);
                self.inbox.remove(&id);
                vec![Change::Sessions]
            }
            "archived" | "unarchived" => {
                self.update(&id, |known| {
                    known.info.time.archived = (kind == "archived").then_some(event.created);
                });
                vec![Change::Sessions]
            }
            "renamed" => {
                let title = event.str("title").map(str::to_owned);
                self.update(&id, |known| known.info.title = title);
                vec![session()]
            }
            "viewed" => {
                let seen = event.f64("idle").unwrap_or(event.created);
                self.update(&id, |known| {
                    known.info.time.viewed = Some(known.info.time.viewed.map_or(seen, |viewed| viewed.max(seen)));
                });
                vec![session()]
            }
            "metadata.updated" => {
                let metadata = read(event.data.get("metadata")).unwrap_or_default();
                self.update(&id, |known| known.info.metadata = metadata);
                vec![session()]
            }
            "agent.selected" => {
                let agent = event.str("agent").unwrap_or_default().to_owned();
                self.update(&id, |known| known.info.agent = Some(agent.clone()));
                self.append(&id, event, MessageBody::AgentSwitched { agent });
                vec![session(), transcript()]
            }
            "model.selected" => {
                let Some(model) = read::<ModelRef>(event.data.get("model")) else { return Vec::new() };
                self.update(&id, |known| known.info.model = Some(model.clone()));
                self.append(&id, event, MessageBody::ModelSwitched { model });
                vec![session(), transcript()]
            }
            "usage.updated" => {
                let cost = event.f64("cost");
                let tokens = read::<Tokens>(event.data.get("tokens"));
                self.update(&id, |known| {
                    known.info.cost = cost.unwrap_or(known.info.cost);
                    known.info.tokens = tokens.unwrap_or(known.info.tokens);
                });
                vec![session()]
            }
            "inbox.enqueued" => {
                let mut item = event.payload("item");
                if let Value::Object(map) = &mut item {
                    map.insert("id".into(), event.payload("inboxID"));
                    map.insert("sessionID".into(), Value::from(&*id));
                }
                if let Some(item) = decode::<InboxItem>(item) {
                    let items = self.inbox.entry(id.clone()).or_default();
                    // A list fetched after the server published this already has it.
                    match items.iter_mut().find(|known| known.id == item.id) {
                        Some(known) => *known = item,
                        None => items.push(item),
                    }
                }
                vec![Change::Inbox(id)]
            }
            "inbox.cancelled" => {
                self.take_inbox(&id, event);
                vec![Change::Inbox(id)]
            }
            "inbox.delivery.changed" => {
                let inbox = event.str("inboxID").unwrap_or_default();
                let delivery = event.str("delivery").unwrap_or_default();
                if let Some(item) =
                    self.inbox.get_mut(&id).and_then(|items| items.iter_mut().find(|item| *item.id == *inbox))
                {
                    item.delivery = delivery.to_owned();
                }
                vec![Change::Inbox(id)]
            }
            "inbox.delivered" => {
                let Some(item) = self.take_inbox(&id, event) else {
                    return vec![Change::Inbox(id.clone()), transcript()];
                };
                let text = item.text().to_owned();
                let body = match item.kind.as_str() {
                    "user" => MessageBody::User { text, files: read(item.payload.get("files")).unwrap_or_default() },
                    "synthetic" => MessageBody::Synthetic {
                        text,
                        description: item.payload.get("description").and_then(Value::as_str).map(str::to_owned),
                    },
                    _ => return vec![Change::Inbox(id)],
                };
                self.put_message(&id, Message { id: item.id, time: created(event), body });
                vec![Change::Inbox(id.clone()), transcript()]
            }
            "execution.started" => {
                self.update(&id, |known| {
                    known.run = RunState::Thinking;
                    known.info.outcome = None;
                    known.info.time.busy = Some(event.created);
                });
                vec![session()]
            }
            "execution.succeeded" | "execution.failed" | "execution.interrupted" => {
                let (run, outcome) = match kind {
                    "execution.succeeded" => (RunState::Idle, Outcome::Succeeded),
                    "execution.failed" => (RunState::Failed, Outcome::Failed),
                    _ => (RunState::Interrupted, Outcome::Interrupted),
                };
                // The next start resumes a session that a shutdown cut off, so the server records no end.
                let shutdown = event.str("reason") == Some("shutdown");
                self.update(&id, |known| {
                    known.run = run;
                    if !shutdown {
                        known.info.outcome = Some(outcome);
                        known.info.time.idle = Some(event.created);
                    }
                });
                if let Some(assistant) = self.transcripts.get_mut(&id).and_then(Transcript::last_assistant) {
                    assistant.retry = None;
                }
                if shutdown {
                    return vec![session(), transcript()];
                }
                self.append(
                    &id,
                    event,
                    MessageBody::Idle { outcome: Some(outcome), error: read(event.data.get("error")) },
                );
                vec![session(), transcript()]
            }
            "synthetic" => {
                self.append(
                    &id,
                    event,
                    MessageBody::Synthetic {
                        text: event.str("text").unwrap_or_default().to_owned(),
                        description: event.str("description").map(str::to_owned),
                    },
                );
                vec![transcript()]
            }
            "instructions.updated" => {
                let Some(text) = event.str("text").filter(|text| !text.is_empty()) else { return Vec::new() };
                let sources = event.data.get("delta").and_then(Value::as_object);
                let sources = sources.map(|delta| delta.keys().cloned().collect::<Vec<_>>().join(", "));
                let description = sources.map(|sources| format!("Instructions updated: {sources}"));
                self.append(&id, event, MessageBody::System { text: text.to_owned(), description });
                vec![transcript()]
            }
            "moved" => {
                let Some(location) = read(event.data.get("location")) else { return Vec::new() };
                self.update(&id, |known| {
                    known.info.location = location;
                    if let Some(project) = event.str("projectID") {
                        known.info.project = project.to_owned();
                    }
                });
                // The server records the move in the transcript; the app has nothing to show for it.
                self.append(&id, event, MessageBody::Unknown);
                vec![Change::Sessions, session(), transcript()]
            }
            "skill.activated" => {
                self.append(&id, event, MessageBody::Skill { name: event.str("name").unwrap_or_default().to_owned() });
                vec![transcript()]
            }
            "shell.started" | "shell.ended" => {
                self.apply_shell(kind, &id, event);
                vec![transcript()]
            }
            "compaction.started" | "compaction.delta" | "compaction.ended" | "compaction.failed" => {
                self.apply_compaction(kind, &id, event);
                vec![transcript()]
            }
            "revert.staged" => {
                let revert = read::<Revert>(event.data.get("revert"));
                self.update(&id, |known| known.info.revert = revert);
                vec![session(), transcript()]
            }
            "revert.cleared" => {
                self.update(&id, |known| known.info.revert = None);
                vec![session(), transcript()]
            }
            "revert.committed" => {
                self.update(&id, |known| known.info.revert = None);
                let to = event.str("to").unwrap_or_default();
                if let Some(known) = self.transcripts.get_mut(&id)
                    && let Some(ix) = known.position(to)
                {
                    known.messages.truncate(ix);
                    known.reindex();
                }
                vec![session(), transcript()]
            }
            _ => self.apply_step(kind, id, event),
        }
    }

    /// Everything that happens inside one assistant message.
    fn apply_step(&mut self, kind: &str, id: Id, event: &Event) -> Vec<Change> {
        let Some(message) = event.str("assistantMessageID") else {
            return Vec::new();
        };
        let run = match kind {
            "step.started" | "reasoning.started" | "tool.success" | "tool.failed" => Some(RunState::Thinking),
            "text.started" => Some(RunState::Writing),
            "tool.input.started" | "tool.called" => Some(RunState::Working),
            "retry.scheduled" => Some(RunState::Retrying),
            _ => None,
        };
        let mut changes = Vec::with_capacity(2);
        // A tool that reports back after its run ended starts nothing. A run the app missed the start of has no outcome.
        if let Some(run) = run
            && self.sessions.get(&id).is_some_and(|known| {
                let unfinished = known.run == RunState::Idle && known.info.outcome.is_none();
                known.run != run && (kind == "step.started" || known.run.is_live() || unfinished)
            })
        {
            self.update(&id, |known| known.run = run);
            changes.push(Change::Session(id.clone()));
        }

        if kind == "step.started" {
            changes.push(self.start_step(id, message.into(), event));
            return changes;
        }

        let Some(transcript) = self.transcripts.get_mut(&id) else { return changes };
        apply_part(transcript, kind, message, event);
        let message = transcript.get(message).map_or_else(|| message.into(), |known| known.id.clone());
        changes.push(Change::Message { session: id, message });
        changes
    }

    /// Gives a forked session what the server copies from its source.
    fn inherit(&self, source: Option<&str>, map: &mut serde_json::Map<String, Value>) {
        let Some(source) = source.and_then(|id| self.sessions.get(id)) else { return };
        let info = &source.info;
        map.insert("projectID".into(), Value::from(info.project.clone()));
        map.insert("location".into(), serde_json::json!(info.location));
        map.insert("agent".into(), serde_json::json!(info.agent));
        map.insert("model".into(), serde_json::json!(info.model));
        map.insert("metadata".into(), serde_json::json!(info.metadata));
    }

    fn start_step(&mut self, id: Id, message: Id, event: &Event) -> Change {
        // The server dates a step by when its request was sent, not by when the event was.
        let started = event.f64("started").unwrap_or(event.created);
        let agent = event.str("agent").unwrap_or_default().to_owned();
        let model = read(event.data.get("model")).unwrap_or_default();
        let start = event.str("snapshot").map(str::to_owned);
        // A retried step reuses its message: keep what it already wrote.
        if let Some(known) = self.transcripts.get_mut(&id).and_then(|known| known.get_mut(&message))
            && let MessageBody::Assistant(assistant) = &mut known.body
        {
            assistant.agent = agent;
            assistant.model = model;
            assistant.retry = None;
            assistant.error = None;
            assistant.finish = None;
            if start.is_some() {
                assistant.snapshot.get_or_insert_default().start = start;
            }
            known.time = MessageTime { created: started, ..Default::default() };
            return Change::Message { session: id, message };
        }
        // A step a crash cut off never ended: the next one closes it.
        if let Some(open) = self.transcripts.get_mut(&id).and_then(Transcript::open_assistant) {
            open.completed = Some(event.created);
        }
        let snapshot = start.map(|start| Snapshots { start: Some(start), ..Default::default() });
        let body = MessageBody::Assistant(Assistant { agent, model, snapshot, ..Default::default() });
        let time = MessageTime { created: started, ..Default::default() };
        self.put_message(&id, Message { id: message, time, body });
        Change::Transcript(id)
    }

    fn apply_shell(&mut self, kind: &str, id: &Id, event: &Event) {
        let shell = event.data.get("shell");
        let field = |key: &str| shell.and_then(|shell| shell.get(key));
        let text = |key: &str| field(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        let shell_id = text("id");
        let output = read::<ShellOutput>(event.data.get("output"));
        let Some(transcript) = self.transcripts.get_mut(id) else { return };
        let known = transcript.messages.iter_mut().rev().find_map(|message| match &mut message.body {
            MessageBody::Shell { shell, status, exit, output, .. } if *shell == shell_id => {
                Some((&mut message.time, status, exit, output))
            }
            _ => None,
        });
        if let Some((time, status, exit, slot)) = known {
            // A transcript fetched after the server published this start already shows the command.
            if kind == "shell.started" {
                return;
            }
            time.completed = Some(event.created);
            *status = text("status");
            *exit = field("exit").and_then(Value::as_f64);
            *slot = output;
            return;
        }
        let body = MessageBody::Shell {
            command: text("command"),
            status: text("status"),
            exit: None,
            output,
            shell: shell_id,
        };
        self.append(id, event, body);
    }

    fn apply_compaction(&mut self, kind: &str, id: &Id, event: &Event) {
        if kind == "compaction.started" {
            let body = MessageBody::Compaction {
                status: "running".into(),
                reason: event.str("reason").unwrap_or_default().to_owned(),
                summary: String::new(),
            };
            match event.str("inputID") {
                Some(input) => self.put_message(id, Message { id: input.into(), time: created(event), body }),
                None => self.append(id, event, body),
            }
            return;
        }
        let Some(transcript) = self.transcripts.get_mut(id) else { return };
        let text = event.str("text").unwrap_or_default();
        let running = transcript.messages.iter_mut().rev().find_map(|message| match &mut message.body {
            MessageBody::Compaction { status, summary, .. } if status == "running" => Some((status, summary)),
            _ => None,
        });
        let Some((status, summary)) = running else {
            // A transcript fetched after the server published this end already has the summary.
            let last = transcript.messages.iter().rev().find_map(|message| match &message.body {
                MessageBody::Compaction { status, summary, .. } => Some((status.as_str(), summary.as_str())),
                _ => None,
            });
            let listed = kind == "compaction.ended" && last == Some(("completed", text));
            if kind != "compaction.delta" && !listed {
                let body = MessageBody::Compaction {
                    status: if kind == "compaction.ended" { "completed" } else { "failed" }.into(),
                    reason: event.str("reason").unwrap_or_default().to_owned(),
                    summary: text.to_owned(),
                };
                self.append(id, event, body);
            }
            return;
        };
        match kind {
            "compaction.delta" => summary.push_str(text),
            "compaction.ended" => {
                *status = "completed".into();
                *summary = text.to_owned();
            }
            _ => *status = "failed".into(),
        }
    }

    fn update(&mut self, id: &str, change: impl FnOnce(&mut Session)) {
        if let Some(session) = self.sessions.get_mut(id) {
            change(session);
        }
    }

    /// Transcripts not opened yet stay empty: opening one loads the server's copy.
    fn put_message(&mut self, id: &Id, message: Message) {
        if let Some(transcript) = self.transcripts.get_mut(id) {
            transcript.upsert(message);
        }
    }

    fn append(&mut self, id: &Id, event: &Event, body: MessageBody) {
        // The server derives a projected message's id from its event's id.
        let message = event.id.replacen("evt_", "msg_", 1);
        self.put_message(id, Message { id: message.into(), time: created(event), body });
    }

    fn take_inbox(&mut self, id: &Id, event: &Event) -> Option<InboxItem> {
        let inbox = event.str("inboxID")?;
        let items = self.inbox.get_mut(id)?;
        let ix = items.iter().position(|item| *item.id == *inbox)?;
        Some(items.remove(ix))
    }
}

fn touches(kind: &str) -> bool {
    matches!(
        kind,
        "archived"
            | "unarchived"
            | "renamed"
            | "metadata.updated"
            | "agent.selected"
            | "model.selected"
            | "inbox.enqueued"
            | "moved"
            | "revert.staged"
            | "revert.cleared"
            | "revert.committed"
    )
}

fn resting(outcome: Option<Outcome>) -> RunState {
    match outcome {
        Some(Outcome::Failed) => RunState::Failed,
        Some(Outcome::Interrupted) => RunState::Interrupted,
        _ => RunState::Idle,
    }
}

fn apply_part(transcript: &mut Transcript, kind: &str, message: &str, event: &Event) {
    let tool = || event.str("id").unwrap_or_default();
    // A transcript fetched after the server published this start already holds its part.
    let started =
        kind.ends_with(".started") && transcript.assistant(message).is_some_and(|known| holds(known, kind, event));
    match kind {
        _ if started => {}
        "text.started" => push_part(transcript, message, Part::Text { text: String::new() }),
        "reasoning.started" => push_part(
            transcript,
            message,
            Part::Reasoning {
                text: String::new(),
                time: Some(PartTime { created: event.created, ..Default::default() }),
            },
        ),
        "text.delta" | "text.ended" | "reasoning.delta" | "reasoning.ended" => {
            let reasoning = kind.starts_with("reasoning");
            let ordinal = event.f64("ordinal").unwrap_or_default() as usize;
            let Some(assistant) = transcript.assistant(message) else { return };
            let Some(part) = written(&mut assistant.content, reasoning, ordinal) else { return };
            match part {
                Part::Text { text } | Part::Reasoning { text, .. } if kind.ends_with("delta") => {
                    text.push_str(event.str("delta").unwrap_or_default());
                }
                Part::Text { text } => *text = event.str("text").unwrap_or_default().to_owned(),
                Part::Reasoning { text, time } => {
                    *text = event.str("text").unwrap_or_default().to_owned();
                    if let Some(time) = time {
                        time.completed = Some(event.created);
                    }
                }
                _ => {}
            }
        }
        "tool.input.started" => push_part(
            transcript,
            message,
            Part::Tool(ToolPart {
                id: tool().to_owned(),
                name: event.str("name").unwrap_or_default().to_owned(),
                state: ToolState::Streaming { input: String::new() },
                time: PartTime { created: event.created, ..Default::default() },
            }),
        ),
        "tool.input.delta" | "tool.input.ended" => {
            if let Some(ToolPart { state: ToolState::Streaming { input }, .. }) = transcript.tool(message, tool()) {
                match event.str("delta") {
                    Some(delta) => input.push_str(delta),
                    None => *input = event.str("text").unwrap_or_default().to_owned(),
                }
            }
        }
        "tool.called" => {
            if let Some(part) = transcript.tool(message, tool()) {
                part.time.ran = Some(event.created);
                let metadata = Value::Object(Default::default());
                part.state = ToolState::Running { input: event.payload("input"), metadata };
            }
        }
        "tool.progress" => {
            if let Some(ToolPart { state: ToolState::Running { metadata, .. }, .. }) = transcript.tool(message, tool())
            {
                *metadata = event.payload("metadata");
            }
        }
        "tool.success" | "tool.failed" => {
            let Some(part) = transcript.tool(message, tool()) else { return };
            // A call that failed while its input was still streaming has none.
            let input = match &mut part.state {
                ToolState::Streaming { .. } => Value::Object(Default::default()),
                ToolState::Running { input, .. }
                | ToolState::Completed { input, .. }
                | ToolState::Error { input, .. } => input.take(),
            };
            let content = read(event.data.get("content")).unwrap_or_default();
            let metadata = event.payload("metadata");
            part.time.completed = Some(event.created);
            part.state = if kind == "tool.success" {
                ToolState::Completed { input, content, metadata }
            } else {
                ToolState::Error { input, error: read(event.data.get("error")).unwrap_or_default(), content, metadata }
            };
        }
        "step.streamed" => {
            if let Some(known) = transcript.get_mut(message) {
                known.time.streamed = Some(event.created);
            }
        }
        "retry.scheduled" => {
            if let Some(assistant) = transcript.assistant(message) {
                assistant.retry = Some(Retry {
                    attempt: event.f64("attempt").unwrap_or_default() as u32,
                    at: event.f64("at").unwrap_or_default(),
                    error: read(event.data.get("error")).unwrap_or_default(),
                });
            }
        }
        "step.ended" | "step.failed" => {
            if let Some(known) = transcript.get_mut(message) {
                known.time.completed = Some(event.created);
            }
            let Some(assistant) = transcript.assistant(message) else { return };
            assistant.retry = None;
            let failed = kind == "step.failed";
            assistant.finish = event.str("finish").or(failed.then_some("error")).map(str::to_owned);
            assistant.error = read(event.data.get("error"));
            // A failed step may not have been billed.
            let cost = event.f64("cost");
            let tokens = read(event.data.get("tokens"));
            if !failed || (cost.is_some() && tokens.is_some()) {
                assistant.cost = cost;
                assistant.tokens = tokens;
            }
            let end = event.str("snapshot").map(str::to_owned);
            let files: Option<Vec<String>> = read(event.data.get("files"));
            if end.is_some() || files.is_some() {
                let snapshot = assistant.snapshot.get_or_insert_default();
                snapshot.end = end;
                snapshot.files = files.unwrap_or_default();
            }
        }
        _ => {}
    }
}

fn writes(part: &Part, reasoning: bool) -> bool {
    match part {
        Part::Text { .. } => !reasoning,
        Part::Reasoning { .. } => reasoning,
        _ => false,
    }
}

/// Whether the part this event starts is there already.
fn holds(assistant: &Assistant, kind: &str, event: &Event) -> bool {
    if kind == "tool.input.started" {
        // Some models repeat a call id in a later attempt, so the time has to match as well.
        return assistant.content.iter().any(|part| match part {
            Part::Tool(tool) => event.str("id") == Some(&tool.id) && tool.time.created == event.created,
            _ => false,
        });
    }
    let parts = assistant.content.iter().filter(|part| writes(part, kind == "reasoning.started")).count();
    event.f64("ordinal").is_some_and(|ordinal| (ordinal as usize) < parts)
}

/// The text or reasoning part an event's `ordinal` names. Each kind is counted on its own.
fn written(parts: &mut [Part], reasoning: bool, mut ordinal: usize) -> Option<&mut Part> {
    for part in parts {
        let same = if reasoning { matches!(part, Part::Reasoning { .. }) } else { matches!(part, Part::Text { .. }) };
        if same && ordinal == 0 {
            return Some(part);
        }
        ordinal -= usize::from(same);
    }
    None
}

fn push_part(transcript: &mut Transcript, message: &str, part: Part) {
    if let Some(assistant) = transcript.assistant(message) {
        assistant.content.push(part);
    }
}

fn created(event: &Event) -> MessageTime {
    MessageTime { created: event.created, ..Default::default() }
}

/// Decodes one payload of an event without copying it first, treating a missing or unexpected shape as absent.
fn read<'a, T: Deserialize<'a>>(value: Option<&'a Value>) -> Option<T> {
    T::deserialize(value.filter(|value| !value.is_null())?).inspect_err(skipped).ok()
}

fn skipped(error: &serde_json::Error) {
    tracing::debug!(%error, "skipped a payload with an unexpected shape");
}

/// Decodes one payload, treating a missing or unexpected shape as absent.
pub(crate) fn decode<T: DeserializeOwned>(value: Value) -> Option<T> {
    if value.is_null() {
        return None;
    }
    serde_json::from_value(value).inspect_err(skipped).ok()
}
