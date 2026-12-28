//! Everything the agents wait on the user for, in one queue ordered by what the wait costs.

mod place;
pub mod reading;
mod words;

use std::collections::HashMap;

use indexmap::IndexMap;
use rustc_hash::FxHashSet;
use serde_json::Value;

use crate::model::*;
use crate::store::Store;
use reading::{Reading, Risk, Step, Undo};

const MINUTE: f64 = 60_000.0;
/// An older failure is history, not something that waits.
const RECENT: f64 = 24.0 * 60.0 * MINUTE;

#[derive(Clone, Debug, PartialEq)]
pub enum Need {
    Permission { action: String, subject: String, message: Option<String>, saves: Vec<String>, reading: Reading },
    Question(FormInfo),
    Failure { error: StructuredError, trouble: Trouble },
}

/// Who waits, and the request to answer. A failure has no request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asker {
    pub session: Id,
    pub request: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub key: String,
    pub need: Need,
    /// More than one when several agents ask the same thing.
    pub askers: Vec<Asker>,
    /// Every agent that cannot go on until this is settled, the askers first.
    pub held: Vec<Id>,
    /// When the oldest ask began. `None` when nothing in the session shows it.
    pub since: Option<Millis>,
    /// The tool call that is held back.
    pub call: Option<String>,
}

impl Item {
    pub fn session(&self) -> &Id {
        &self.askers[0].session
    }

    pub fn risk(&self) -> Risk {
        match &self.need {
            Need::Permission { reading, .. } => reading.risk(),
            _ => Risk::Safe,
        }
    }

    pub fn waited(&self, now: Millis) -> Millis {
        self.since.map_or(0.0, |since| (now - since).max(0.0))
    }

    /// Agent minutes lost so far and about to be lost, and a push for answers that need care.
    fn cost(&self, now: Millis) -> f64 {
        let minutes = (self.waited(now) / MINUTE).min(120.0);
        let care = match self.risk() {
            Risk::Risky => 1.5,
            Risk::Careful => 1.2,
            _ => 1.0,
        };
        // A stopped agent loses nothing more by waiting than its own turn.
        let kind = if matches!(self.need, Need::Failure { .. }) { 0.5 } else { 1.0 };
        self.held.len() as f64 * (minutes + 2.0) * care * kind
    }

    /// "Holds up 3 agents, waiting 4m".
    pub fn costs(&self, now: Millis) -> String {
        let count = self.held.len();
        let agents = if count == 1 { "1 agent".to_owned() } else { format!("{count} agents") };
        let time = self.since.map(|_| span(self.waited(now)));
        match (&self.need, time) {
            (Need::Failure { .. }, Some(time)) => format!("Stopped {agents} {time} ago"),
            (Need::Failure { .. }, None) => format!("Stopped {agents}"),
            (_, Some(time)) => format!("Holds up {agents}, waiting {time}"),
            (_, None) => format!("Holds up {agents}"),
        }
    }
}

/// "under a minute", "4m", "1h 05m", "2 days".
pub fn span(ms: Millis) -> String {
    let minutes = (ms / MINUTE).max(0.0) as u64;
    match minutes {
        0 => "under a minute".into(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h {:02}m", minutes / 60, minutes % 60),
        1440..2880 => "1 day".into(),
        _ => format!("{} days", minutes / 1440),
    }
}

/// What the user put off, and which failures they put away.
#[derive(Clone, Debug, Default)]
pub struct Shelf {
    pub snoozed: HashMap<String, Millis>,
    pub away: FxHashSet<String>,
}

impl Shelf {
    fn hides(&self, key: &str, now: Millis) -> bool {
        self.away.contains(key) || self.snoozed.get(key).is_some_and(|&until| now < until)
    }

    /// When the next snoozed item comes back.
    pub fn next(&self) -> Option<Millis> {
        self.snoozed.values().copied().min_by(f64::total_cmp)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Queue {
    /// The most expensive wait first.
    pub items: Vec<Item>,
    pub snoozed: usize,
}

impl Queue {
    /// Agents held up by anything in the queue, each counted once.
    pub fn held(&self) -> usize {
        self.items.iter().flat_map(|item| &item.held).collect::<FxHashSet<_>>().len()
    }
}

pub fn queue(store: &Store, shelf: &Shelf, now: Millis) -> Queue {
    let mut all: Vec<Item> = Vec::new();
    let mut groups: IndexMap<(String, String, String), Item> = IndexMap::new();
    for request in &store.permissions {
        let item = permission(store, request);
        let project = store.session(&request.session).map_or_else(
            || request.session.to_string(),
            |known| {
                if known.info.project.is_empty() {
                    known.info.location.directory.clone()
                } else {
                    known.info.project.clone()
                }
            },
        );
        let Need::Permission { action, subject, .. } = &item.need else { continue };
        match groups.entry((project, action.clone(), subject.clone())) {
            indexmap::map::Entry::Occupied(mut known) => {
                let known = known.get_mut();
                known.since = [known.since, item.since].into_iter().flatten().min_by(f64::total_cmp);
                known.askers.extend(item.askers);
                known.held.extend(item.held);
            }
            indexmap::map::Entry::Vacant(place) => {
                place.insert(item);
            }
        }
    }
    all.extend(groups.into_values());
    all.extend(store.forms.iter().map(|form| {
        let call = held_call(store, &form.session, None);
        Item {
            key: form.id.clone(),
            since: call.as_ref().map(|(_, at)| *at).or_else(|| quiet_since(store, &form.session)),
            call: call.map(|(id, _)| id),
            askers: vec![Asker { session: form.session.clone(), request: form.id.clone() }],
            held: held(store, &form.session),
            need: Need::Question(form.clone()),
        }
    }));
    all.extend(failures(store, now));
    for item in &mut all {
        let mut seen = FxHashSet::default();
        item.held.retain(|id| seen.insert(id.clone()));
    }
    let before = all.len();
    all.retain(|item| !shelf.away.contains(&item.key));
    let away = before - all.len();
    all.retain(|item| !shelf.hides(&item.key, now));
    let snoozed = before - away - all.len();
    all.sort_by(|a, b| b.cost(now).total_cmp(&a.cost(now)).then_with(|| a.key.cmp(&b.key)));
    Queue { items: all, snoozed }
}

fn permission(store: &Store, request: &PermissionRequest) -> Item {
    let command = request.metadata.get("command").and_then(Value::as_str);
    let named = ["callID", "toolCallID"].iter().find_map(|key| request.metadata.get(*key)?.as_str());
    let call = held_call(store, &request.session, named);
    let action = request.action.split('.').next().unwrap_or_default().to_owned();
    let tool = call.as_ref().and_then(|(id, _)| tool(store, &request.session, id));
    let input = tool.and_then(|tool| tool.state.input());
    let is_shell = matches!(ToolKind::of(&action), ToolKind::Shell);
    // The service asks with the commands cut apart. The tool call still has the line in one piece.
    let line = command.or_else(|| input.filter(|_| is_shell)?.get("command")?.as_str());
    let subject = line.map_or_else(|| request.resources.join("\n"), str::to_owned);
    let session = store.session(&request.session);
    let project = session.map(|known| known.info.location.directory.as_str()).unwrap_or_default();
    let folder = ["cwd", "workdir"]
        .iter()
        .find_map(|key| request.metadata.get(*key)?.as_str())
        .or_else(|| input?.get("workdir")?.as_str());
    let reading = if is_shell {
        reading::read(&subject, project, folder)
    } else {
        Reading::one(plain(&action, request, project))
    };
    Item {
        key: request.id.clone(),
        since: call.as_ref().map(|(_, at)| *at).or_else(|| quiet_since(store, &request.session)),
        call: call.map(|(id, _)| id),
        askers: vec![Asker { session: request.session.clone(), request: request.id.clone() }],
        held: held(store, &request.session),
        need: Need::Permission {
            action,
            subject,
            message: request.message.clone().filter(|message| !message.is_empty()),
            saves: request.save.clone().unwrap_or_default(),
            reading,
        },
    }
}

/// What an ask that is not a command would do.
fn plain(action: &str, request: &PermissionRequest, project: &str) -> Step {
    let here = place::Here::new(project, None);
    let outside = request.resources.iter().any(|path| here.place(path, false) == place::Place::Outside);
    let count = request.resources.len();
    let what = |one: &str| if count == 1 { one.to_owned() } else { format!("{count} files") };
    let known = |text: String, risk, undo| Step { text, risk, undo, known: true, ..Default::default() };
    match ToolKind::of(action) {
        ToolKind::Edit => {
            let where_to = if outside { " outside the project folder" } else { " in the project folder" };
            let risk = if outside { Risk::Careful } else { Risk::Mild };
            Step {
                outside,
                ..known(
                    format!("Changes {}{where_to}.", what("a file")),
                    risk,
                    if outside { Undo::Hard } else { Undo::Easy },
                )
            }
        }
        ToolKind::Read | ToolKind::Search => Step {
            outside,
            ..known(
                format!("Reads {}. Changes nothing.", what("a file")),
                if outside { Risk::Careful } else { Risk::Safe },
                Undo::Nothing,
            )
        },
        ToolKind::Web => known(
            "Reads a page on the web. The address it asks for leaves this computer.".into(),
            Risk::Mild,
            Undo::Nothing,
        ),
        ToolKind::Agent => known(
            format!("Starts another agent: {}. It spends tokens of its own.", request.resources.join(", ")),
            Risk::Mild,
            Undo::Easy,
        ),
        _ if action == "external_directory" => Step {
            outside: true,
            ..known("Works in a folder outside the project.".into(), Risk::Careful, Undo::Nothing)
        },
        _ if action == "skill" => {
            known("Reads a skill, which gives the agent new instructions.".into(), Risk::Mild, Undo::Nothing)
        }
        _ => Step {
            text: format!("Uses the tool {}. I do not know what it does.", action.replace('_', " ")),
            risk: Risk::Careful,
            ..Default::default()
        },
    }
}

fn parts<'a>(store: &'a Store, session: &str) -> impl DoubleEndedIterator<Item = &'a Part> {
    let messages = store.transcript(session).map(|known| known.messages.as_slice()).unwrap_or_default();
    messages.iter().flat_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => assistant.content.as_slice(),
        _ => &[],
    })
}

fn tool<'a>(store: &'a Store, session: &str, id: &str) -> Option<&'a ToolPart> {
    parts(store, session).rev().find_map(|part| match part {
        Part::Tool(tool) if tool.id == id => Some(tool),
        _ => None,
    })
}

/// The tool call an ask holds back, and when it began to wait.
fn held_call(store: &Store, session: &str, named: Option<&str>) -> Option<(String, Millis)> {
    let tool = parts(store, session).rev().find_map(|part| match part {
        Part::Tool(tool) if named.map_or_else(|| tool.state.is_live(), |id| tool.id == id) => Some(tool),
        _ => None,
    })?;
    Some((tool.id.clone(), tool.time.ran.unwrap_or(tool.time.created)))
}

fn quiet_since(store: &Store, session: &str) -> Option<Millis> {
    store.session(session).map(|known| known.last_activity).filter(|&at| at > 0.0)
}

/// The agent and every lead above it that waits for its result.
fn held(store: &Store, session: &Id) -> Vec<Id> {
    let mut held = vec![session.clone()];
    let mut current = session.clone();
    while let Some(parent) = store.session(&current).and_then(|known| known.info.parent.clone()) {
        if held.contains(&parent) || !waits_on(store, &parent, &current) {
            break;
        }
        held.push(parent.clone());
        current = parent;
    }
    held
}

/// A lead waits while its call to the subagent is open, or once its own turn ended and the result will wake it.
fn waits_on(store: &Store, parent: &str, child: &str) -> bool {
    let Some(lead) = store.session(parent) else { return false };
    if !lead.run.is_live() {
        return lead.info.outcome != Some(Outcome::Interrupted) && lead.info.outcome != Some(Outcome::Failed);
    }
    parts(store, parent).any(|part| {
        let Part::Tool(tool) = part else { return false };
        if !tool.state.is_live() || ToolKind::of(&tool.name) != ToolKind::Agent {
            return false;
        }
        let named = tool.state.metadata().and_then(|metadata| metadata.get("sessionID")?.as_str());
        named.is_none_or(|named| named == child)
    })
}

/// What kind of failure it looks like, guessed from the error's own words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    Overloaded,
    Limit,
    Context,
    Account,
    Network,
    Tool,
    Unknown,
}

impl Trouble {
    pub fn of(error: &StructuredError) -> Self {
        let text = format!("{} {}", error.kind, error.message).to_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
        if has(&[
            "context_overflow",
            "context length",
            "context window",
            "no longer fits",
            "too many tokens",
            "prompt is too long",
        ]) {
            Self::Context
        } else if has(&["overloaded", "unavailable", "server_error", "internal server"])
            || matches!(error.status, Some(500 | 502 | 503 | 529))
        {
            Self::Overloaded
        } else if has(&["rate limit", "rate_limit", "quota", "usage limit", "too many requests", "billing", "credit"])
            || matches!(error.status, Some(402 | 429))
        {
            Self::Limit
        } else if has(&["api key", "unauthorized", "authentication", "forbidden", "credential"])
            || matches!(error.status, Some(401 | 403))
        {
            Self::Account
        } else if has(&["timeout", "timed out", "network", "econn", "socket", "connection", "dns"]) {
            Self::Network
        } else if has(&["tool"]) {
            Self::Tool
        } else {
            Self::Unknown
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Overloaded => "The provider was overloaded",
            Self::Limit => "A usage limit was reached",
            Self::Context => "The conversation got too long",
            Self::Account => "The provider refused the account",
            Self::Network => "The connection failed",
            Self::Tool => "A tool failed",
            Self::Unknown => "The agent stopped with an error",
        }
    }

    pub fn advice(self) -> &'static str {
        match self {
            Self::Overloaded => "This passes on its own. Trying again after a few minutes usually works.",
            Self::Limit => "Trying again only works once the limit resets, or with another model.",
            Self::Context => "Trying again will most likely fail the same way. Open the session and compact it first.",
            Self::Account => "Check the key or sign in to the provider before you try again.",
            Self::Network => "Check your connection, then try again.",
            Self::Tool => "The agent can often find another way when you ask it to go on.",
            Self::Unknown => "I cannot tell what kind of problem this is. The message below is all the service gave.",
        }
    }

    /// The message "Try again" sends.
    pub fn retry(self) -> &'static str {
        match self {
            Self::Overloaded | Self::Limit | Self::Account | Self::Network => {
                "You were cut off by a problem with the model provider. Check what is already done, then carry on from there."
            }
            Self::Context => {
                "The conversation got too long and you were cut off. Sum up what is done and what is left, then carry on."
            }
            Self::Tool | Self::Unknown => {
                "You stopped with an error. Look at what went wrong, check what is already done, then carry on. Try another way if the same step fails again."
            }
        }
    }
}

/// Sessions that ended in an error the user has not looked at since. A subagent's failure is its lead's to handle.
fn failures(store: &Store, now: Millis) -> Vec<Item> {
    let failed = store.sessions.values().filter(|session| {
        let time = &session.info.time;
        let ended = time.idle.unwrap_or(time.updated);
        session.info.parent.is_none()
            && session.run == crate::store::RunState::Failed
            && time.archived.is_none()
            && now - ended < RECENT
            && time.viewed.is_none_or(|viewed| viewed < ended)
    });
    failed
        .map(|session| {
            let id = session.info.id.clone();
            let ended = session.info.time.idle.unwrap_or(session.info.time.updated);
            let error = last_error(store, &id).unwrap_or_default();
            Item {
                key: format!("{id}@{ended:.0}"),
                need: Need::Failure { trouble: Trouble::of(&error), error },
                askers: vec![Asker { session: id.clone(), request: String::new() }],
                held: vec![id],
                since: Some(ended),
                call: None,
            }
        })
        .collect()
}

fn last_error(store: &Store, session: &str) -> Option<StructuredError> {
    store.transcript(session)?.messages.iter().rev().take(4).find_map(|message| match &message.body {
        MessageBody::Idle { error, .. } => error.clone(),
        MessageBody::Assistant(assistant) => assistant.error.clone(),
        _ => None,
    })
}

/// One thing the agent did or said on the way to its ask.
#[derive(Clone, Debug, PartialEq)]
pub enum Lead {
    User(String),
    Said(String),
    Thought(String),
    Did { tool: Box<ToolPart>, failure: Option<String> },
}

/// The last things in a session before `call`, oldest first.
pub fn lead_up(store: &Store, session: &str, call: Option<&str>, count: usize) -> Vec<Lead> {
    let messages = store.transcript(session).map(|known| known.messages.as_slice()).unwrap_or_default();
    let mut lead = Vec::with_capacity(count);
    let line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut reached = call.is_none_or(|call| tool(store, session, call).is_none());
    for message in messages.iter().rev() {
        match &message.body {
            MessageBody::User { text, .. } if reached && !text.trim().is_empty() => lead.push(Lead::User(line(text))),
            MessageBody::Assistant(assistant) => {
                for part in assistant.content.iter().rev() {
                    if !reached {
                        reached = matches!(part, Part::Tool(tool) if call == Some(tool.id.as_str()));
                        continue;
                    }
                    match part {
                        Part::Text { text } if !text.trim().is_empty() => lead.push(Lead::Said(line(text))),
                        Part::Reasoning { text, .. } if !text.trim().is_empty() => lead.push(Lead::Thought(line(text))),
                        Part::Tool(tool) => {
                            let failure = match &tool.state {
                                ToolState::Error { error, .. } => Some(line(&error.message)),
                                _ => None,
                            };
                            lead.push(Lead::Did { tool: Box::new(tool.clone()), failure });
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if lead.len() >= count {
            break;
        }
    }
    lead.truncate(count);
    lead.reverse();
    lead
}

/// The options a number key can pick, in the order they show: field key, value.
pub fn picks(form: &FormInfo) -> Vec<(String, String)> {
    let shown = form.fields.iter().filter(|field| !field.hidden);
    shown.flat_map(|field| options(field).into_iter().map(|(value, ..)| (field.key.clone(), value))).collect()
}

/// Value, label and description of each choice of a field.
pub fn options(field: &FormField) -> Vec<(String, String, Option<String>)> {
    if field.kind == "boolean" {
        return vec![("true".into(), "Yes".into(), None), ("false".into(), "No".into(), None)];
    }
    field
        .options
        .iter()
        .map(|option| (option.value.clone(), option.label.clone(), option.description.clone()))
        .collect()
}

/// Whether a field has a line to write in.
pub fn writes(field: &FormField) -> bool {
    !field.hidden
        && !matches!(field.kind.as_str(), "external" | "boolean")
        && (field.options.is_empty() || field.custom)
}

pub fn label(field: &FormField) -> &str {
    field.title.as_deref().unwrap_or(&field.key)
}

pub type Chosen = HashMap<String, Vec<String>>;

/// What is picked in a field: the user's choice, or the default the agent set.
pub fn chosen(field: &FormField, picked: &Chosen) -> Vec<String> {
    picked.get(&field.key).cloned().unwrap_or_else(|| match &field.default {
        Some(Value::String(value)) => vec![value.clone()],
        Some(Value::Bool(value)) => vec![value.to_string()],
        Some(Value::Array(values)) => values.iter().filter_map(|value| value.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    })
}

/// Picks one option, or flips it in a field that takes several.
pub fn pick(form: &FormInfo, picked: &mut Chosen, key: &str, value: &str) {
    let Some(field) = form.fields.iter().find(|field| field.key == key) else { return };
    let mut now = chosen(field, picked);
    if field.kind != "multiselect" {
        now = vec![value.to_owned()];
    } else if let Some(at) = now.iter().position(|known| known == value) {
        now.remove(at);
    } else {
        now.push(value.to_owned());
    }
    picked.insert(key.to_owned(), now);
}

/// The answers as the service wants them, or a sentence about the first thing missing.
pub fn answers(
    form: &FormInfo,
    picked: &Chosen,
    typed: &HashMap<String, String>,
) -> Result<IndexMap<String, Value>, String> {
    let mut answers = IndexMap::new();
    for field in form.fields.iter().filter(|field| !field.hidden && field.kind != "external") {
        let own = typed.get(&field.key).map(|text| text.trim()).filter(|text| !text.is_empty());
        let chosen = chosen(field, picked);
        let number =
            |valid: Option<Value>| valid.map(Some).ok_or_else(|| format!("\"{}\" needs a number.", label(field)));
        let value = match (field.kind.as_str(), own) {
            ("multiselect", own) => {
                let all: Vec<String> = chosen.into_iter().chain(own.map(str::to_owned)).collect();
                (!all.is_empty()).then(|| Value::from(all))
            }
            ("boolean", _) => chosen.first().map(|value| Value::Bool(value == "true")),
            ("integer", Some(text)) => number(text.parse::<i64>().ok().map(Value::from))?,
            ("number", Some(text)) => {
                number(text.parse::<f64>().ok().filter(|value| value.is_finite()).map(Value::from))?
            }
            ("integer" | "number", None) => None,
            // What the user wrote beats what is picked.
            (_, own) => own.map(str::to_owned).or_else(|| chosen.into_iter().next()).map(Value::String),
        };
        match value {
            Some(value) => {
                answers.insert(field.key.clone(), value);
            }
            None if field.required => return Err(format!("Answer \"{}\" first.", label(field))),
            None => {}
        }
    }
    Ok(answers)
}

/// Puts one folder's asks in place of the ones known for it. Asks of other folders stay.
pub fn settle<T>(
    known: &mut Vec<T>,
    store: &IndexMap<Id, crate::store::Session>,
    folder: &str,
    fresh: Vec<T>,
    session: fn(&T) -> &Id,
) {
    let same = |a: &str, b: &str| {
        let clean = |path: &str| path.replace('\\', "/").trim_end_matches('/').to_lowercase();
        clean(a) == clean(b)
    };
    known.retain(|ask| store.get(session(ask)).is_some_and(|known| !same(&known.info.location.directory, folder)));
    known.extend(fresh);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::busy::{self, *};
    use crate::demo::id;
    use crate::events::Event;

    const NOW: f64 = 1_767_225_600_000.0;

    fn store(seconds: f64) -> Store {
        let seed = busy::seed(NOW);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (session, messages) in seed.messages {
            store.set_messages(&session, messages, None);
        }
        let mut at = 0;
        for beat in busy::script(NOW) {
            at += beat.after;
            if at as f64 > seconds * 1_000.0 {
                break;
            }
            store.apply(&beat.event);
        }
        store
    }

    fn event(kind: &str, data: Value) -> Event {
        Event {
            id: format!("evt_{kind}"),
            kind: kind.into(),
            created: NOW,
            data: std::sync::Arc::new(data),
            location: None,
        }
    }

    fn ask(store: &mut Store, id: &str, session: &str, command: &str) {
        store.apply(&event(
            "permission.asked",
            json!({"id": id, "sessionID": session, "action": "shell", "resources": [command], "save": [command]}),
        ));
    }

    fn keys(queue: &Queue) -> Vec<&str> {
        queue.items.iter().map(|item| item.key.as_str()).collect()
    }

    #[test]
    fn collects_every_kind_of_wait() {
        let queue = queue(&store(8.0), &Shelf::default(), NOW + 8_000.0);
        let mut found = keys(&queue);
        found.sort_unstable();
        assert_eq!(found.len(), 4, "{found:?}");
        assert!([FORM, PERMISSION_CLEAN, PERMISSION_PUSH].iter().all(|key| found.contains(key)));
        let failed = queue.items.iter().find(|item| &**item.session() == MIGRATE).unwrap();
        assert!(
            matches!(&failed.need, Need::Failure { trouble: Trouble::Overloaded, error } if error.status == Some(529))
        );
        assert!(failed.costs(NOW).starts_with("Stopped 1 agent "));
    }

    #[test]
    fn a_risky_ask_reads_in_full_and_ranks_above_a_mild_one_of_its_age() {
        let store = store(8.0);
        let queue = queue(&store, &Shelf::default(), NOW + 8_000.0);
        let push = queue.items.iter().find(|item| item.key == PERMISSION_PUSH).unwrap();
        let Need::Permission { reading, saves, .. } = &push.need else { panic!() };
        assert_eq!(reading.text(), "Overwrites the history of main on origin. Others may lose commits.");
        assert_eq!((reading.risk(), reading.undo(), reading.outside()), (Risk::Risky, Undo::Hard, false));
        assert_eq!(saves.as_slice(), ["git push --force origin main*"]);
        assert_eq!(push.waited(NOW + 8_000.0).round(), 4_300.0_f64.max(push.waited(NOW + 8_000.0)).round());
        let clean = queue.items.iter().find(|item| item.key == PERMISSION_CLEAN).unwrap();
        assert_eq!(clean.risk(), Risk::Mild);
        assert!((40_000.0..60_000.0).contains(&clean.waited(NOW + 8_000.0)));
    }

    #[test]
    fn counts_the_leads_that_wait_for_the_asker() {
        let mut store = store(8.0);
        ask(&mut store, "per_x", WIZARD_PARSER, "bun add papaparse");
        let find = |store: &Store| {
            queue(store, &Shelf::default(), NOW).items.into_iter().find(|item| item.key == "per_x").unwrap()
        };
        assert_eq!(find(&store).held, [id(WIZARD_PARSER)], "the lead works on while its subagent asks");
        store.apply(&event("session.execution.succeeded", json!({"sessionID": WIZARD})));
        let item = find(&store);
        assert_eq!(item.held, [id(WIZARD_PARSER), id(WIZARD)]);
        assert!(item.costs(NOW + 240_000.0).starts_with("Holds up 2 agents, waiting "));
    }

    #[test]
    fn more_agents_held_up_comes_first() {
        let mut store = store(8.0);
        for (key, session) in [("per_a", WIZARD_PARSER), ("per_b", WIZARD_SCREENS), ("per_c", REFRESH_SERVER)] {
            ask(&mut store, key, session, "bun add zod");
        }
        let queue = queue(&store, &Shelf::default(), NOW + 600_000.0);
        let group = &queue.items.iter().find(|item| item.key == "per_a").unwrap();
        assert_eq!(group.askers.len(), 2, "same command, same project");
        assert!(queue.items.iter().any(|item| item.key == "per_c"), "another project is asked apart");
        let at = |key: &str| queue.items.iter().position(|item| item.key == key).unwrap();
        assert!(at("per_a") < at("per_c"));
    }

    #[test]
    fn snoozed_items_come_back_and_failures_stay_away() {
        let store = store(8.0);
        let failed = queue(&store, &Shelf::default(), NOW)
            .items
            .iter()
            .find(|item| matches!(item.need, Need::Failure { .. }))
            .unwrap()
            .key
            .clone();
        let mut shelf = Shelf::default();
        shelf.snoozed.insert(FORM.into(), NOW + 1_000.0);
        shelf.away.insert(failed.clone());
        let early = queue(&store, &shelf, NOW);
        assert_eq!((early.items.len(), early.snoozed), (2, 1));
        let late = queue(&store, &shelf, NOW + 1_000.0);
        assert!(keys(&late).contains(&FORM) && !keys(&late).contains(&failed.as_str()));
        assert_eq!(late.snoozed, 0);
    }

    #[test]
    fn an_answered_ask_and_a_resumed_session_leave() {
        let mut store = store(8.0);
        store.apply(&event("permission.replied", json!({"sessionID": ROUTER, "requestID": PERMISSION_CLEAN})));
        store.apply(&event("form.replied", json!({"sessionID": WIZARD, "id": FORM})));
        store.apply(&event("session.execution.started", json!({"sessionID": MIGRATE})));
        assert_eq!(keys(&queue(&store, &Shelf::default(), NOW)), [PERMISSION_PUSH]);
    }

    #[test]
    fn a_real_ask_without_metadata_finds_its_line_in_the_tool_call() {
        let mut store = store(8.0);
        store.permissions.clear();
        ask(&mut store, "per_real", ROUTER, "git push");
        let item = queue(&store, &Shelf::default(), NOW).items.into_iter().find(|item| item.key == "per_real").unwrap();
        let Need::Permission { subject, .. } = &item.need else { panic!() };
        assert_eq!(subject, "git push --force origin main");
    }

    #[test]
    fn lead_up_ends_right_before_the_ask() {
        let store = store(8.0);
        let queue = queue(&store, &Shelf::default(), NOW + 8_000.0);
        let clean = queue.items.iter().find(|item| item.key == PERMISSION_CLEAN).unwrap();
        let lead = lead_up(&store, ROUTER, clean.call.as_deref(), 4);
        assert_eq!(lead.len(), 4);
        assert!(matches!(&lead[3], Lead::Thought(text) if text.contains("in the way")), "{lead:?}");
        assert!(matches!(&lead[2], Lead::Said(text) if text.contains("clear that folder")));
        assert!(matches!(&lead[1], Lead::Did { failure: Some(why), .. } if why.contains("ENOTEMPTY")));
    }

    #[test]
    fn answers_take_the_type_of_their_field() {
        let store = store(8.0);
        let mut form = store.forms[0].clone();
        assert_eq!(
            picks(&form).iter().map(|(_, value)| value.as_str()).collect::<Vec<_>>(),
            ["update", "skip", "copy"]
        );
        let mut picked = Chosen::new();
        let typed = HashMap::from([("columns".to_owned(), " name, email ".to_owned())]);
        assert_eq!(answers(&form, &picked, &HashMap::new()).unwrap()["duplicates"], json!("update"));
        pick(&form, &mut picked, "duplicates", "skip");
        let given = answers(&form, &picked, &typed).unwrap();
        assert_eq!((&given["duplicates"], &given["columns"]), (&json!("skip"), &json!("name, email")));
        form.fields[0].kind = "multiselect".into();
        pick(&form, &mut picked, "duplicates", "copy");
        pick(&form, &mut picked, "duplicates", "skip");
        assert_eq!(answers(&form, &picked, &typed).unwrap()["duplicates"], json!(["copy"]));
        form.fields[1].kind = "integer".into();
        assert!(answers(&form, &picked, &typed).is_err());
        form.fields[0].default = None;
        form.fields[0].required = true;
        assert_eq!(
            answers(&form, &Chosen::new(), &HashMap::new()).unwrap_err(),
            "Answer \"What should happen when a customer already exists?\" first."
        );
    }

    #[test]
    fn guesses_the_kind_of_failure() {
        let of = |kind: &str, message: &str, status| {
            Trouble::of(&StructuredError { kind: kind.into(), message: message.into(), status })
        };
        assert_eq!(of("context_overflow", "The conversation no longer fits", None), Trouble::Context);
        assert_eq!(of("api_error", "x", Some(429)), Trouble::Limit);
        assert_eq!(of("api_error", "Invalid API key", Some(401)), Trouble::Account);
        assert_eq!(of("tool_error", "exit code 1", None), Trouble::Tool);
        assert_eq!(of("", "fetch failed: ECONNRESET", None), Trouble::Network);
        assert_eq!(of("", "", None), Trouble::Unknown);
    }

    #[test]
    fn a_folder_refresh_leaves_the_other_folders_alone() {
        let mut store = store(8.0);
        let forms = store.forms.clone();
        settle(&mut store.forms, &store.sessions, LIGHTHOUSE_DIR, Vec::new(), |form| &form.session);
        assert_eq!(store.forms, forms);
        settle(&mut store.forms, &store.sessions, "c:/work/tidepool/", forms.clone(), |form| &form.session);
        assert_eq!(store.forms, forms, "replaced, not doubled");
        settle(&mut store.forms, &store.sessions, TIDEPOOL_DIR, Vec::new(), |form| &form.session);
        assert!(store.forms.is_empty());
    }

    #[test]
    fn times_read_as_words() {
        assert_eq!([0.0, 240_000.0, 3_900_000.0, 90_000_000.0].map(span), ["under a minute", "4m", "1h 05m", "1 day"]);
    }
}
