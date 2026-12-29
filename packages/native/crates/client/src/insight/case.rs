//! One session with all its subagents, copied out of the store for a background thread.

use rustc_hash::FxHashMap;
use serde_json::Value;

use crate::model::*;
use crate::store::Store;

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub info: SessionInfo,
    /// Oldest first.
    pub messages: Vec<Message>,
    /// The server holds older messages that are not here yet.
    pub partial: bool,
}

impl Record {
    pub fn agent(&self) -> &str {
        self.info.agent.as_deref().filter(|agent| !agent.is_empty()).unwrap_or("agent")
    }

    pub fn title(&self) -> &str {
        self.info.title.as_deref().filter(|title| !title.is_empty()).unwrap_or("Untitled session")
    }

    pub fn assistants(&self) -> impl Iterator<Item = (&Message, &Assistant)> {
        self.messages.iter().filter_map(|message| match &message.body {
            MessageBody::Assistant(assistant) => Some((message, assistant)),
            _ => None,
        })
    }

    pub fn calls(&self) -> impl Iterator<Item = (&Message, &ToolPart)> {
        self.assistants().flat_map(|(message, assistant)| {
            assistant.content.iter().filter_map(move |part| match part {
                Part::Tool(tool) => Some((message, &**tool)),
                _ => None,
            })
        })
    }

    /// First and last time anything in the transcript happened.
    pub fn span(&self) -> Option<(Millis, Millis)> {
        let mut span: Option<(Millis, Millis)> = None;
        let mut grow = |at: Millis| {
            if at > 0.0 {
                span = Some(span.map_or((at, at), |(from, to)| (from.min(at), to.max(at))));
            }
        };
        for message in &self.messages {
            grow(message.time.created);
            message.time.completed.into_iter().for_each(&mut grow);
            if let MessageBody::Assistant(assistant) = &message.body {
                for part in &assistant.content {
                    if let Part::Tool(tool) = part {
                        grow(tool.time.created);
                        tool.time.completed.into_iter().for_each(&mut grow);
                    }
                }
            }
        }
        span
    }
}

/// A tool call and where it stands.
#[derive(Clone, Copy, Debug)]
pub struct Call<'a> {
    /// Index of the agent in [`Case::records`].
    pub record: usize,
    pub message: &'a Message,
    pub tool: &'a ToolPart,
}

/// The root session first, parents always before their children.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Case {
    pub records: Vec<Record>,
}

impl Case {
    /// Copies a session and everything below it. None when the store does not know the session.
    pub fn from_store(store: &Store, root: &str) -> Option<Self> {
        let mut records = vec![record(store, root)?];
        let mut ix = 0;
        while ix < records.len() {
            let id = records[ix].info.id.clone();
            for child in store.children(&id) {
                if records.iter().all(|known| known.info.id != child.info.id) {
                    records.extend(record(store, &child.info.id));
                }
            }
            ix += 1;
        }
        Some(Self { records })
    }

    pub fn root(&self) -> Option<&Record> {
        self.records.first()
    }

    pub fn position(&self, id: &str) -> Option<usize> {
        self.records.iter().position(|record| &*record.info.id == id)
    }

    /// Steps below the root: the lead is 0.
    pub fn depth(&self, ix: usize) -> usize {
        let mut depth = 0;
        let mut current = ix;
        while let Some(parent) = self.records.get(current).and_then(|record| record.info.parent.as_deref()) {
            let Some(next) = self.position(parent).filter(|_| depth < self.records.len()) else { break };
            depth += 1;
            current = next;
        }
        depth
    }

    pub fn is_partial(&self) -> bool {
        self.records.iter().any(|record| record.partial)
    }

    /// Every tool call of every agent, in the order they started.
    pub fn calls(&self) -> Vec<Call<'_>> {
        let mut calls: Vec<_> = self
            .records
            .iter()
            .enumerate()
            .flat_map(|(ix, record)| record.calls().map(move |(message, tool)| Call { record: ix, message, tool }))
            .collect();
        calls.sort_by(|a, b| a.tool.time.created.total_cmp(&b.tool.time.created));
        calls
    }

    pub fn span(&self) -> Option<(Millis, Millis)> {
        self.records.iter().filter_map(Record::span).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// What was known at `moment`: later messages are gone and unfinished work is running again.
    pub fn at(mut self, moment: Millis) -> Self {
        self.records.retain(|record| record.info.parent.is_none() || record.info.time.created <= moment);
        for record in &mut self.records {
            record.messages.retain(|message| message.time.created <= moment);
            for message in &mut record.messages {
                let open = message.time.completed.is_some_and(|at| at > moment);
                if open {
                    message.time.completed = None;
                }
                let MessageBody::Assistant(assistant) = &mut message.body else { continue };
                if open {
                    (assistant.cost, assistant.tokens, assistant.finish) = (None, None, None);
                }
                assistant.content.retain(|part| match part {
                    Part::Tool(tool) => tool.time.created <= moment,
                    Part::Reasoning { time: Some(time), .. } => time.created <= moment,
                    Part::Text { .. } => !open,
                    _ => true,
                });
                for part in &mut assistant.content {
                    if let Part::Tool(tool) = part
                        && tool.time.completed.is_some_and(|at| at > moment)
                    {
                        tool.time.completed = None;
                        let input = tool.state.input().cloned().unwrap_or_default();
                        tool.state = ToolState::Running { input, metadata: Value::Null };
                    }
                }
            }
        }
        self
    }
}

fn record(store: &Store, id: &str) -> Option<Record> {
    let info = store.session(id)?.info.clone();
    let transcript = store.transcript(id);
    Some(Record {
        info,
        messages: transcript.map(|transcript| transcript.messages.clone()).unwrap_or_default(),
        partial: transcript.is_some_and(|transcript| transcript.older.is_some()),
    })
}

/// Text under the first of `keys` that holds any.
pub fn field<'a>(value: Option<&'a Value>, keys: &[&str]) -> Option<&'a str> {
    let value = value?;
    keys.iter().find_map(|key| value.get(*key)?.as_str()).map(str::trim).filter(|text| !text.is_empty())
}

/// `path` with forward slashes, relative to `directory` when it is inside it.
pub fn relative(path: &str, directory: &str) -> String {
    let path = path.trim().replace('\\', "/");
    let directory = directory.replace('\\', "/");
    let directory = directory.trim_end_matches('/');
    let inside = (!directory.is_empty() && path.len() > directory.len() && path.is_char_boundary(directory.len()))
        .then(|| path.split_at(directory.len()))
        .filter(|(start, rest)| start.eq_ignore_ascii_case(directory) && rest.starts_with('/'));
    inside.map_or(path.as_str(), |(_, rest)| rest).trim_start_matches("./").trim_start_matches('/').to_owned()
}

/// One file an edit changed, with its unified diff when the server sent one.
#[derive(Clone, Debug, PartialEq)]
pub struct Touch {
    pub path: String,
    pub patch: Option<String>,
    pub additions: u32,
    pub deletions: u32,
}

/// The files a tool call names, relative to `directory`. Edits carry their diffs.
pub fn touches(tool: &ToolPart, directory: &str) -> Vec<Touch> {
    let metadata = tool.state.metadata();
    let patch = |value: &Value| field(Some(value), &["patch", "diff"]).map(|text| format!("{text}\n"));
    let count = |value: &Value, key: &str| value.get(key).and_then(Value::as_u64).unwrap_or_default() as u32;
    let read = |value: &Value, path: &str| Touch {
        path: relative(path, directory),
        patch: patch(value),
        additions: count(value, "additions"),
        deletions: count(value, "deletions"),
    };
    let listed: Vec<Touch> = metadata
        .and_then(|metadata| metadata.get("files")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(|file| match file {
            Value::String(path) => Some(read(&Value::Null, path)),
            file => Some(read(file, field(Some(file), &["file", "path", "filePath"])?)),
        })
        .collect();
    let edit = ToolKind::of(&tool.name) == ToolKind::Edit;
    if !listed.is_empty() && (edit || field(tool.state.input(), PATHS).is_none()) {
        return listed;
    }
    let Some(path) = field(tool.state.input(), PATHS).or_else(|| field(metadata, PATHS)) else { return Vec::new() };
    let mut touch = read(metadata.unwrap_or(&Value::Null), path);
    if edit && touch.patch.is_none() {
        touch.patch = written(tool.state.input());
    }
    vec![touch]
}

const PATHS: &[&str] = &["path", "filePath", "file_path", "file"];

/// A diff made from the text an edit replaced, when the server sent none.
fn written(input: Option<&Value>) -> Option<String> {
    let new = field(input, &["newString", "newText", "content"])?;
    let old = field(input, &["oldString", "oldText"]).unwrap_or_default();
    let lines = old.lines().map(|line| format!("-{line}\n")).chain(new.lines().map(|line| format!("+{line}\n")));
    Some(lines.collect())
}

/// Why a call failed, in one line. Commands that exit with an error count as failed.
pub fn failure(tool: &ToolPart) -> Option<String> {
    match &tool.state {
        ToolState::Error { error, .. } => Some(error.message.lines().next().unwrap_or("Failed").to_owned()),
        ToolState::Completed { metadata, .. } => {
            let code = metadata.get("exit").or_else(|| metadata.get("exitCode"))?.as_i64()?;
            (code != 0).then(|| format!("Exited with code {code}"))
        }
        _ => None,
    }
}

/// The session a call started, for `task` and `subagent`.
pub fn started(tool: &ToolPart) -> Option<&str> {
    if ToolKind::of(&tool.name) != ToolKind::Agent {
        return None;
    }
    field(tool.state.metadata(), &["sessionID", "sessionId"]).or_else(|| field(tool.state.input(), &["sessionID"]))
}

/// Rough token count of a text. Only good for comparing sizes, so say "about" next to it.
pub fn rough_tokens(text: &str) -> f64 {
    (text.chars().count() as f64 / 4.0).ceil()
}

/// Prices per million tokens for a model, from the catalogue.
pub fn price(models: &[ModelInfo], model: &ModelRef) -> Option<ModelCost> {
    let found = models.iter().find(|known| known.id == model.id && known.provider == model.provider)?;
    found.cost.first().cloned().filter(|cost| cost.input > 0.0 || cost.output > 0.0)
}

/// Titles by session id, for lenses that name agents.
pub fn titles(case: &Case) -> FxHashMap<Id, String> {
    case.records.iter().map(|record| (record.info.id.clone(), record.title().to_owned())).collect()
}
