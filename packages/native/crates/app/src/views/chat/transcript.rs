//! Turns a transcript into the rows the chat draws. Pure: no UI types beyond shared strings.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use banyan_client::{Assistant, Id, Message, MessageBody, Millis, Outcome, Part, ToolKind, ToolPart, ToolState};
use gpui_kit::{Image, SharedString};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use super::picture;
use crate::words;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Quiet,
    Warn,
    Error,
}

#[derive(Clone, Debug)]
pub struct Call {
    pub message: Id,
    /// The tool call id, which finds the part again for its input and output.
    pub id: String,
    pub kind: ToolKind,
    pub verb: SharedString,
    pub target: SharedString,
    pub stats: Option<(u32, u32)>,
    pub live: bool,
    pub failed: Option<SharedString>,
    /// The call wrote the plan or the to-do list, which have a view of their own.
    pub plans: bool,
}

#[derive(Clone, Debug)]
pub struct Delegation {
    pub call: Call,
    pub child: Option<Id>,
    pub agent: SharedString,
    pub task: SharedString,
}

#[derive(Debug)]
pub enum Item {
    User {
        message: Id,
        text: SharedString,
        files: Vec<SharedString>,
        pictures: Vec<(SharedString, Arc<Image>)>,
    },
    /// A message the app wrote for the agent, such as a subagent's task.
    Brief {
        title: SharedString,
        text: SharedString,
    },
    Text {
        message: Id,
        text: SharedString,
    },
    Thought {
        text: SharedString,
        seconds: Option<f64>,
        live: bool,
    },
    Tool(Call),
    Agent(Delegation),
    Note {
        text: SharedString,
        detail: Option<SharedString>,
        tone: Tone,
    },
}

#[derive(Debug)]
pub enum Kind {
    One(Rc<Item>),
    /// Consecutive reads and searches.
    Group(Vec<Rc<Item>>),
    End {
        text: SharedString,
        files: Vec<SharedString>,
        tone: Tone,
    },
}

#[derive(Debug)]
pub struct Row {
    /// Stable while the row exists, so the list keeps its place.
    pub key: SharedString,
    pub kind: Kind,
}

impl Row {
    /// Whether the row would draw the same: items are rebuilt, not edited, when they change.
    pub fn same(&self, other: &Row) -> bool {
        match (&self.kind, &other.kind) {
            (Kind::One(a), Kind::One(b)) => Rc::ptr_eq(a, b),
            (Kind::Group(a), Kind::Group(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Rc::ptr_eq(a, b)),
            (Kind::End { text: a, .. }, Kind::End { text: b, .. }) => a == b,
            _ => false,
        }
    }
}

struct Built {
    print: u64,
    items: Vec<(SharedString, Rc<Item>)>,
}

/// Keeps what was built per message, so a streamed word rebuilds one message.
#[derive(Default)]
pub struct Builder {
    cache: FxHashMap<Id, Built>,
}

impl Builder {
    pub fn clear(&mut self) {
        self.cache.clear();
    }

    /// `until` is the moment being looked at. `revert` hides that message and everything after.
    pub fn rows(
        &mut self,
        messages: &[Message],
        partial: bool,
        until: Option<Millis>,
        revert: Option<&str>,
    ) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::with_capacity(messages.len() * 2);
        let mut group: Vec<(SharedString, Rc<Item>)> = Vec::new();
        let mut turn = Turn { partial, ..Default::default() };
        for message in messages {
            if revert.is_some_and(|id| id == &*message.id) {
                break;
            }
            if until.is_some_and(|at| message.time.created > at) {
                break;
            }
            turn.see(message, until);
            if let MessageBody::Idle { outcome, error } = &message.body {
                flush(&mut group, &mut rows);
                rows.push(turn.end(message, *outcome, error.as_ref().map(|error| error.message.as_str())));
                continue;
            }
            let print = fingerprint(message, until);
            let built =
                self.cache.entry(message.id.clone()).or_insert_with(|| Built { print, items: build(message, until) });
            if built.print != print {
                *built = Built { print, items: build(message, until) };
            }
            for (key, item) in &built.items {
                if groupable(item) {
                    group.push((key.clone(), item.clone()));
                    continue;
                }
                flush(&mut group, &mut rows);
                rows.push(Row { key: key.clone(), kind: Kind::One(item.clone()) });
            }
        }
        flush(&mut group, &mut rows);
        rows
    }
}

#[derive(Default)]
struct Turn {
    partial: bool,
    start: Option<Millis>,
    cost: f64,
    files: Vec<SharedString>,
    seen: FxHashSet<String>,
    /// The error its last reply already shows.
    shown: Option<String>,
}

impl Turn {
    fn see(&mut self, message: &Message, until: Option<Millis>) {
        match &message.body {
            MessageBody::User { .. } | MessageBody::Synthetic { .. } => {
                self.start.get_or_insert(message.time.created);
            }
            MessageBody::Assistant(assistant) => {
                self.start.get_or_insert(message.time.created);
                if message.time.completed.is_some_and(|done| until.is_some_and(|at| done > at)) {
                    return;
                }
                self.shown = assistant.error.as_ref().map(|error| error.message.clone());
                self.cost += assistant.cost.unwrap_or_default();
                for file in assistant.snapshot.iter().flat_map(|snapshot| &snapshot.files) {
                    if self.seen.insert(file.clone()) {
                        self.files.push(file.clone().into());
                    }
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, message: &Message, outcome: Option<Outcome>, error: Option<&str>) -> Row {
        let turn = std::mem::take(self);
        let error = error.filter(|error| turn.shown.as_deref() != Some(*error));
        let turn = if turn.partial { Turn::default() } else { turn };
        let seconds = turn.start.map(|start| (message.time.created - start) / 1000.0);
        let tone = match outcome {
            Some(Outcome::Failed) => Tone::Error,
            Some(Outcome::Interrupted) => Tone::Warn,
            _ => Tone::Quiet,
        };
        Row {
            key: format!("{}:end", message.id).into(),
            kind: Kind::End {
                text: summary(outcome, seconds, turn.cost, turn.files.len(), error).into(),
                files: turn.files,
                tone,
            },
        }
    }
}

/// The quiet line at the end of a turn.
pub fn summary(outcome: Option<Outcome>, seconds: Option<f64>, cost: f64, files: usize, error: Option<&str>) -> String {
    let head = match outcome {
        Some(Outcome::Failed) => match error {
            Some(error) if !error.is_empty() => format!("Failed: {error}"),
            _ => "Failed".to_owned(),
        },
        Some(Outcome::Interrupted) => "Stopped".to_owned(),
        _ => "Done".to_owned(),
    };
    let mut parts = vec![head];
    if let Some(seconds) = seconds {
        parts.push(duration(seconds));
    }
    if cost > 0.0 {
        parts.push(if cost < 0.01 { "under $0.01".to_owned() } else { format!("${cost:.2}") });
    }
    match files {
        0 => {}
        1 => parts.push("1 file changed".to_owned()),
        many => parts.push(format!("{many} files changed")),
    }
    parts.join(" · ")
}

pub fn duration(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    match total {
        0..60 => format!("{total}s"),
        60..3600 => format!("{}m {}s", total / 60, total % 60),
        _ => format!("{}h {}m", total / 3600, (total % 3600) / 60),
    }
}

fn groupable(item: &Item) -> bool {
    matches!(item, Item::Tool(call) if matches!(call.kind, ToolKind::Read | ToolKind::Search) && call.failed.is_none())
}

fn flush(group: &mut Vec<(SharedString, Rc<Item>)>, rows: &mut Vec<Row>) {
    let Some((key, _)) = group.first().cloned() else { return };
    let mut items: Vec<_> = group.drain(..).map(|(_, item)| item).collect();
    let kind = if items.len() == 1 { Kind::One(items.remove(0)) } else { Kind::Group(items) };
    rows.push(Row { key, kind });
}

/// "Read 6 files, searched 2 times".
pub fn group_label(items: &[Rc<Item>]) -> String {
    let calls = items.iter().filter_map(|item| match &**item {
        Item::Tool(call) => Some(call),
        _ => None,
    });
    let reads = calls.clone().filter(|call| call.kind == ToolKind::Read).count();
    let searches = calls.filter(|call| call.kind == ToolKind::Search).count();
    let read = match reads {
        0 => None,
        1 => Some("Read 1 file".to_owned()),
        many => Some(format!("Read {many} files")),
    };
    let search = match searches {
        0 => None,
        1 => Some("searched once".to_owned()),
        many => Some(format!("searched {many} times")),
    };
    match (read, search) {
        (Some(read), Some(search)) => format!("{read}, {search}"),
        (Some(read), None) => read,
        (None, Some(search)) => search.replacen('s', "S", 1),
        (None, None) => String::new(),
    }
}

/// Changes whenever something drawn from the message could have changed. Lengths, not bytes,
/// so checking 5,000 messages costs next to nothing.
fn fingerprint(message: &Message, until: Option<Millis>) -> u64 {
    let mut hash = DefaultHasher::new();
    ended(message, until).hash(&mut hash);
    match &message.body {
        MessageBody::Assistant(assistant) => {
            let shown = visible(assistant, until);
            shown.hash(&mut hash);
            for part in &assistant.content[..shown] {
                match part {
                    Part::Text { text } => text.len().hash(&mut hash),
                    Part::Reasoning { text, time } => {
                        text.len().hash(&mut hash);
                        time.and_then(|time| time.completed)
                            .is_some_and(|done| until.is_none_or(|at| done <= at))
                            .hash(&mut hash);
                    }
                    Part::Tool(tool) => {
                        std::mem::discriminant(&tool.state).hash(&mut hash);
                        ran_later(tool, until).hash(&mut hash);
                        match &tool.state {
                            ToolState::Streaming { input } => input.len().hash(&mut hash),
                            ToolState::Running { metadata, .. } => metadata.to_string().hash(&mut hash),
                            _ => {}
                        }
                    }
                    Part::Unknown => {}
                }
            }
            assistant.error.as_ref().map(|error| &error.message).hash(&mut hash);
            assistant.retry.as_ref().map(|retry| retry.attempt).hash(&mut hash);
        }
        MessageBody::Shell { status, output, .. } => {
            status.hash(&mut hash);
            output.as_ref().map(|output| output.output.len()).hash(&mut hash);
        }
        MessageBody::Compaction { status, summary, .. } => {
            status.hash(&mut hash);
            summary.len().hash(&mut hash);
        }
        MessageBody::User { text, files } => (text.len(), files.len()).hash(&mut hash),
        MessageBody::Synthetic { text, .. } | MessageBody::System { text, .. } => text.len().hash(&mut hash),
        _ => {}
    }
    hash.finish()
}

/// How many parts existed at `until`. Text carries no time, so it follows the part before it.
fn visible(assistant: &Assistant, until: Option<Millis>) -> usize {
    let Some(at) = until else { return assistant.content.len() };
    assistant
        .content
        .iter()
        .position(|part| match part {
            Part::Reasoning { time, .. } => time.is_some_and(|time| time.created > at),
            Part::Tool(tool) => tool.time.created > at,
            _ => false,
        })
        .unwrap_or(assistant.content.len())
}

fn ended(message: &Message, until: Option<Millis>) -> bool {
    message.time.completed.is_some_and(|done| until.is_none_or(|at| done <= at))
}

/// The call had not finished yet at the moment looked at.
pub fn ran_later(tool: &ToolPart, until: Option<Millis>) -> bool {
    until.is_some_and(|at| tool.time.completed.is_some_and(|done| done > at))
}

fn build(message: &Message, until: Option<Millis>) -> Vec<(SharedString, Rc<Item>)> {
    let key = |ix: usize| SharedString::from(format!("{}:{ix}", message.id));
    let one = |item: Item| vec![(key(0), Rc::new(item))];
    let note = |text: String, detail: Option<&str>, tone: Tone| {
        one(Item::Note {
            text: text.into(),
            detail: detail.filter(|detail| !detail.is_empty()).map(|detail| detail.to_owned().into()),
            tone,
        })
    };
    match &message.body {
        MessageBody::User { text, files } => {
            let (mut names, mut pictures) = (Vec::new(), Vec::new());
            for file in files {
                let name: SharedString = file.name.clone().unwrap_or_else(|| file.mime.clone()).into();
                match picture::decoded(&file.mime, &file.data) {
                    Some(image) => pictures.push((name, image)),
                    None => names.push(name),
                }
            }
            one(Item::User { message: message.id.clone(), text: text.clone().into(), files: names, pictures })
        }
        MessageBody::Synthetic { text, description } => match description {
            Some(title) => one(Item::Brief { title: title.clone().into(), text: text.clone().into() }),
            // Written for the model. Its first line is a bare tag.
            None if text.trim_start().starts_with("<system-reminder>") => {
                note("Instructions updated".to_owned(), Some(text), Tone::Quiet)
            }
            None => note(first_line(text), Some(text), Tone::Quiet),
        },
        MessageBody::System { text, description } => {
            note(description.clone().unwrap_or_else(|| "Instructions updated".to_owned()), Some(text), Tone::Quiet)
        }
        MessageBody::Skill { name } => note(format!("Loaded the {name} skill"), None, Tone::Quiet),
        MessageBody::Shell { command, status, exit, output, shell } => {
            let live = status == "running" || (message.time.completed.is_some() && !ended(message, until));
            let failed = !live && exit.is_some_and(|code| code != 0.0);
            one(Item::Tool(Call {
                message: message.id.clone(),
                id: shell.clone(),
                kind: ToolKind::Shell,
                verb: if live { "Running" } else { "Ran" }.into(),
                target: first_line(command).into(),
                stats: None,
                live,
                failed: failed.then(|| {
                    output
                        .as_ref()
                        .and_then(|output| output.output.lines().rfind(|line| !line.trim().is_empty()))
                        .unwrap_or("The command failed")
                        .to_owned()
                        .into()
                }),
                plans: false,
            }))
        }
        MessageBody::Compaction { status, summary, .. } => {
            let (text, tone) = match status.as_str() {
                "running" => ("Summarising the conversation to free up context", Tone::Quiet),
                "failed" => ("Could not summarise the conversation", Tone::Error),
                _ => ("Conversation summarised to free up context", Tone::Quiet),
            };
            note(text.to_owned(), Some(summary), tone)
        }
        MessageBody::AgentSwitched { agent } => note(format!("Switched to the {agent} agent"), None, Tone::Quiet),
        MessageBody::ModelSwitched { model } => note(format!("Model changed to {}", model.id), None, Tone::Quiet),
        MessageBody::Assistant(assistant) => build_assistant(message, assistant, until),
        MessageBody::Idle { .. } | MessageBody::Unknown => Vec::new(),
    }
}

fn build_assistant(message: &Message, assistant: &Assistant, until: Option<Millis>) -> Vec<(SharedString, Rc<Item>)> {
    let key = |ix: usize| SharedString::from(format!("{}:{ix}", message.id));
    let mut items: Vec<(SharedString, Rc<Item>)> = assistant.content[..visible(assistant, until)]
        .iter()
        .enumerate()
        .filter_map(|(ix, part)| {
            let item = match part {
                Part::Text { text } if !text.is_empty() => {
                    Item::Text { message: message.id.clone(), text: text.clone().into() }
                }
                Part::Reasoning { text, time } => {
                    let done = time.and_then(|time| time.completed).filter(|done| until.is_none_or(|at| *done <= at));
                    Item::Thought {
                        text: text.clone().into(),
                        seconds: time.zip(done).map(|(time, done)| (done - time.created) / 1000.0),
                        live: done.is_none() && !ended(message, until),
                    }
                }
                Part::Tool(tool) => tool_item(&message.id, tool, ran_later(tool, until)),
                _ => return None,
            };
            Some((key(ix), Rc::new(item)))
        })
        .collect();
    let finished = until.is_none_or(|at| message.time.completed.is_none_or(|done| done <= at));
    if let Some(retry) = &assistant.retry {
        items.push((
            format!("{}:retry", message.id).into(),
            Rc::new(Item::Note {
                text: format!("The provider failed, trying again (attempt {})", retry.attempt).into(),
                detail: Some(retry.error.message.clone().into()),
                tone: Tone::Warn,
            }),
        ));
    }
    if let Some(error) = assistant.error.as_ref().filter(|_| finished) {
        let interrupted = error.kind == "aborted" || error.kind == "interrupted";
        items.push((
            format!("{}:error", message.id).into(),
            Rc::new(Item::Note {
                text: if interrupted {
                    "Interrupted".into()
                } else {
                    format!("The model request failed: {}", error.message).into()
                },
                detail: None,
                tone: if interrupted { Tone::Warn } else { Tone::Error },
            }),
        ));
    }
    items
}

fn first_line(text: &str) -> String {
    text.trim().lines().next().unwrap_or_default().to_owned()
}

fn field<'a>(input: Option<&'a Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| input?.get(key)?.as_str()).filter(|text| !text.is_empty())
}

/// Lines added and removed, from whatever shape the tool reported them in.
fn changes(metadata: Option<&Value>) -> Option<(u32, u32)> {
    let metadata = metadata?;
    let count = |value: &Value, key: &str| value.get(key).and_then(Value::as_u64).unwrap_or_default() as u32;
    if let Some(files) = metadata.get("files").and_then(Value::as_array)
        && files.iter().any(|file| file.get("additions").is_some())
    {
        return Some(
            files.iter().fold((0, 0), |sum, file| (sum.0 + count(file, "additions"), sum.1 + count(file, "deletions"))),
        );
    }
    metadata.get("additions").map(|_| (count(metadata, "additions"), count(metadata, "deletions")))
}

/// The unified diff of an edit, or one made from the text it replaced.
pub fn diff_text(input: Option<&Value>, metadata: Option<&Value>) -> Option<String> {
    let patch = |value: &Value| {
        ["diff", "patch"].iter().find_map(|key| value.get(key).and_then(Value::as_str)).map(str::to_owned)
    };
    if let Some(metadata) = metadata {
        if let Some(found) = patch(metadata).or_else(|| metadata.get("filediff").and_then(patch)) {
            return Some(found);
        }
        if let Some(files) = metadata.get("files").and_then(Value::as_array) {
            let joined = files.iter().filter_map(patch).collect::<Vec<_>>().join("\n");
            if !joined.is_empty() {
                return Some(joined);
            }
        }
    }
    let new = field(input, &["newString", "newText", "content"])?;
    let old = field(input, &["oldString", "oldText"]).unwrap_or_default();
    Some(
        old.lines()
            .map(|line| format!("-{line}"))
            .chain(new.lines().map(|line| format!("+{line}")))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

pub fn diff_lines(diff: &str) -> Vec<&str> {
    let lines: Vec<&str> = diff.lines().collect();
    let header = |ix: usize| {
        let starts = |ix: usize, with: &str| lines.get(ix).is_some_and(|line| line.starts_with(with));
        starts(ix, "--- ") && starts(ix + 1, "+++ ") && lines.get(ix + 2).is_none_or(|line| line.starts_with("@@"))
    };
    let hidden =
        |ix: usize| header(ix) || (ix > 0 && header(ix - 1)) || (lines[ix].starts_with("=====") && header(ix + 1));
    (0..lines.len()).filter(|&ix| !hidden(ix)).map(|ix| lines[ix]).collect()
}

fn tool_item(message: &Id, tool: &ToolPart, running_then: bool) -> Item {
    let input = tool.state.input();
    let live = running_then || tool.state.is_live();
    let kind = ToolKind::of(&tool.name);
    let (verb, mut target) = words::describe(&tool.name, input, live);
    if target.is_empty() && kind == ToolKind::Edit && !running_then {
        target = words::changed(tool.state.metadata());
    }
    let failed = match &tool.state {
        ToolState::Error { error, .. } if !running_then => Some(first_line(&error.message)),
        // A command that exits with an error completes as a tool call but failed for the reader.
        ToolState::Completed { metadata, .. } if !running_then && kind == ToolKind::Shell => metadata
            .get("exit")
            .or_else(|| metadata.get("exitCode"))
            .and_then(Value::as_i64)
            .filter(|code| *code != 0)
            .map(|code| format!("Exited with code {code}")),
        _ => None,
    };
    let call = Call {
        message: message.clone(),
        id: tool.id.clone(),
        kind,
        verb: verb.into(),
        target: target.into(),
        stats: if live || kind != ToolKind::Edit { None } else { changes(tool.state.metadata()) },
        live,
        failed: failed.map(Into::into),
        plans: matches!(tool.name.as_str(), "plan_write" | "plan_edit" | "todowrite"),
    };
    if kind != ToolKind::Agent {
        return Item::Tool(call);
    }
    Item::Agent(Delegation {
        child: field(tool.state.metadata(), &["sessionID", "sessionId"])
            .or_else(|| field(input, &["sessionID"]))
            .map(Id::from),
        agent: field(input, &["agent", "subagent_type"]).unwrap_or("agent").to_owned().into(),
        task: field(input, &["title", "description", "prompt"]).map(first_line).unwrap_or_default().into(),
        call,
    })
}

#[cfg(test)]
mod tests {
    use banyan_client::{MessageTime, PartTime, Snapshots, StructuredError};
    use serde_json::json;

    use super::*;

    fn tool(id: &str, name: &str, at: Millis, input: Value) -> Part {
        Part::Tool(Box::new(ToolPart {
            id: id.into(),
            name: name.into(),
            state: ToolState::Completed { input, content: Vec::new(), metadata: Value::Null },
            time: PartTime { created: at, ran: None, completed: Some(at + 10.0) },
        }))
    }

    fn message(id: &str, at: Millis, body: MessageBody) -> Message {
        Message { id: id.into(), time: MessageTime { created: at, ..Default::default() }, body }
    }

    fn assistant(id: &str, at: Millis, content: Vec<Part>) -> Message {
        message(
            id,
            at,
            MessageBody::Assistant(Assistant {
                content,
                cost: Some(0.25),
                snapshot: Some(Snapshots { files: vec!["a.rs".into()], ..Default::default() }),
                ..Default::default()
            }),
        )
    }

    #[test]
    fn reads_and_searches_group_across_messages() {
        let messages = [
            assistant("m1", 1.0, vec![tool("1", "read", 1.0, json!({"path": "a"}))]),
            assistant(
                "m2",
                2.0,
                vec![
                    tool("2", "grep", 2.0, json!({"pattern": "x"})),
                    tool("3", "read", 3.0, json!({"path": "b"})),
                    tool("4", "shell", 4.0, json!({"command": "ls"})),
                ],
            ),
        ];
        let rows = Builder::default().rows(&messages, false, None, None);
        assert_eq!(rows.len(), 2);
        let Kind::Group(items) = &rows[0].kind else { panic!("expected a group") };
        assert_eq!(group_label(items), "Read 2 files, searched once");
        assert_eq!(&*rows[0].key, "m1:0");
    }

    #[test]
    fn a_moment_cuts_later_messages_and_parts() {
        let messages = [
            assistant(
                "m1",
                10.0,
                vec![
                    tool("1", "shell", 10.0, json!({"command": "a"})),
                    tool("2", "shell", 50.0, json!({"command": "b"})),
                ],
            ),
            assistant("m2", 90.0, vec![Part::Text { text: "later".into() }]),
        ];
        let mut builder = Builder::default();
        let rows = builder.rows(&messages, false, Some(15.0), None);
        assert_eq!(rows.len(), 1);
        let Kind::One(item) = &rows[0].kind else { panic!("expected one") };
        let Item::Tool(call) = &**item else { panic!("expected a tool") };
        assert!(call.live, "it had not finished at that moment");
        assert_eq!(builder.rows(&messages, false, None, None).len(), 3);
    }

    #[test]
    fn unchanged_messages_keep_their_rows() {
        let mut messages = vec![
            assistant("m1", 1.0, vec![Part::Text { text: "one".into() }]),
            assistant("m2", 2.0, vec![Part::Text { text: "two".into() }]),
        ];
        let mut builder = Builder::default();
        let before = builder.rows(&messages, false, None, None);
        messages[1] = assistant("m2", 2.0, vec![Part::Text { text: "two more".into() }]);
        let after = builder.rows(&messages, false, None, None);
        assert!(before[0].same(&after[0]));
        assert!(!before[1].same(&after[1]));
    }

    #[test]
    fn a_turn_ends_with_its_time_cost_and_files() {
        let messages = [
            message("u", 1_000.0, MessageBody::User { text: "go".into(), files: Vec::new() }),
            assistant("m1", 2_000.0, Vec::new()),
            assistant("m2", 3_000.0, Vec::new()),
            message("i", 135_000.0, MessageBody::Idle { outcome: Some(Outcome::Succeeded), error: None }),
        ];
        let rows = Builder::default().rows(&messages, false, None, None);
        let Some(Kind::End { text, files, .. }) = rows.last().map(|row| &row.kind) else { panic!("no end") };
        assert_eq!(&**text, "Done · 2m 14s · $0.50 · 1 file changed");
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn a_failure_is_told_once() {
        let error = |text: &str| Some(StructuredError { message: text.into(), ..Default::default() });
        let end = |shown: Option<StructuredError>| {
            let mut reply = assistant("m1", 2_000.0, Vec::new());
            let MessageBody::Assistant(body) = &mut reply.body else { panic!("not a reply") };
            body.error = shown;
            let idle = MessageBody::Idle { outcome: Some(Outcome::Failed), error: error("signed out") };
            let rows = Builder::default().rows(&[reply, message("i", 7_000.0, idle)], true, None, None);
            match rows.last().map(|row| &row.kind) {
                Some(Kind::End { text, .. }) => text.to_string(),
                _ => panic!("no end"),
            }
        };
        assert_eq!(end(error("signed out")), "Failed");
        assert_eq!(end(None), "Failed: signed out");
        assert_eq!(end(error("another")), "Failed: signed out");
    }

    #[test]
    fn a_turn_that_began_on_an_older_page_gives_no_totals() {
        let idle = message("i", 9_000.0, MessageBody::Idle { outcome: Some(Outcome::Succeeded), error: None });
        let messages = [assistant("m80", 3_000.0, Vec::new()), idle];
        let end = |rows: Vec<Row>| match &rows.last().map(|row| &row.kind) {
            Some(Kind::End { text, .. }) => text.to_string(),
            _ => panic!("no end"),
        };
        assert_eq!(end(Builder::default().rows(&messages, true, None, None)), "Done");
        assert_eq!(end(Builder::default().rows(&messages, false, None, None)), "Done · 6s · $0.25 · 1 file changed");
    }

    #[test]
    fn many_messages_stay_quick_to_rebuild() {
        let messages: Vec<_> = (0..5_000)
            .map(|ix| {
                assistant(
                    &format!("m{ix}"),
                    f64::from(ix),
                    vec![
                        Part::Text { text: "Some answer text ".repeat(40) },
                        tool("1", "shell", f64::from(ix), json!({"command": "bun test"})),
                    ],
                )
            })
            .collect();
        let mut builder = Builder::default();
        assert_eq!(builder.rows(&messages, false, None, None).len(), 10_000);
        let started = std::time::Instant::now();
        assert_eq!(builder.rows(&messages, false, None, None).len(), 10_000);
        assert!(started.elapsed().as_millis() < 100, "{:?}", started.elapsed());
    }

    #[test]
    fn diffs_come_from_the_patch_or_the_replaced_text() {
        let patch = json!({"diff": "@@\n-a\n+b"});
        assert_eq!(diff_text(None, Some(&patch)).as_deref(), Some("@@\n-a\n+b"));
        let input = json!({"oldString": "a", "newString": "b"});
        assert_eq!(diff_text(Some(&input), None).as_deref(), Some("-a\n+b"));
    }

    #[test]
    fn a_removed_comment_stays_in_the_diff() {
        let patch = "--- a.sql\n+++ a.sql\n@@ -1,2 +1,2 @@\n--- old note\n+++ new note\n select 1;";
        assert_eq!(diff_lines(patch), ["@@ -1,2 +1,2 @@", "--- old note", "+++ new note", " select 1;"]);
        assert_eq!(diff_lines("--- old note\n+select 1;"), ["--- old note", "+select 1;"]);
        let two = "--- a\n+++ a\n@@ -1 +1 @@\n-a\n+b\n--- c\n+++ c\n@@ -1 +1 @@\n-c\n+d";
        let named = "=====\n--- a\n+++ a\n@@ -1 +1 @@\n-a";
        assert_eq!(diff_lines(named), ["@@ -1 +1 @@", "-a"]);
        assert_eq!(diff_lines(two), ["@@ -1 +1 @@", "-a", "+b", "@@ -1 +1 @@", "-c", "+d"]);
    }

    #[test]
    fn a_failure_shows_once_the_moment_reaches_it() {
        let mut failed = assistant("m1", 10.0, vec![Part::Text { text: "one".into() }]);
        failed.time.completed = Some(50.0);
        let MessageBody::Assistant(body) = &mut failed.body else { unreachable!() };
        body.error = Some(banyan_client::StructuredError { message: "overloaded".into(), ..Default::default() });
        let messages = [failed];
        let mut builder = Builder::default();
        assert_eq!(builder.rows(&messages, false, Some(20.0), None).len(), 1);
        assert_eq!(builder.rows(&messages, false, Some(60.0), None).len(), 2);
        assert_eq!(builder.rows(&messages, false, None, None).len(), 2);
    }

    #[test]
    fn thinking_ends_with_its_step() {
        let thought =
            Part::Reasoning { text: "hm".into(), time: Some(PartTime { created: 10.0, ..Default::default() }) };
        let mut messages = [assistant("m1", 10.0, vec![thought])];
        let live = |rows: &[Row]| {
            let Kind::One(item) = &rows[0].kind else { panic!("expected one") };
            matches!(&**item, Item::Thought { live: true, .. })
        };
        let mut builder = Builder::default();
        assert!(live(&builder.rows(&messages, false, None, None)));
        messages[0].time.completed = Some(40.0);
        assert!(!live(&builder.rows(&messages, false, None, None)));
        assert!(live(&builder.rows(&messages, false, Some(20.0), None)));
        assert!(!live(&builder.rows(&messages, false, Some(45.0), None)));
    }

    #[test]
    fn a_command_of_the_user_is_still_running_in_the_past() {
        let mut shell = message(
            "s1",
            10.0,
            MessageBody::Shell {
                command: "bun test".into(),
                status: "exited".into(),
                exit: Some(1.0),
                output: None,
                shell: "1".into(),
            },
        );
        shell.time.completed = Some(50.0);
        let messages = [shell];
        let mut builder = Builder::default();
        let call = |rows: &[Row]| {
            let Kind::One(item) = &rows[0].kind else { panic!("expected one") };
            let Item::Tool(call) = &**item else { panic!("expected a tool") };
            (call.live, call.failed.is_some())
        };
        assert_eq!(call(&builder.rows(&messages, false, None, None)), (false, true));
        assert_eq!(call(&builder.rows(&messages, false, Some(20.0), None)), (true, false));
    }
}
