//! A session as a table of contents: each message of the user's, and in plain words what was done about it.

use rustc_hash::FxHashSet;
use serde_json::Value;

use crate::model::*;
use crate::store::Store;

/// How deep agents started by agents are followed.
const DEPTH: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// 0 for a message of the user's, 1 for the lead's work, 2 and more for work by its agents.
    pub depth: usize,
    pub session: Id,
    pub message: Id,
    /// The first part this line stands for, for [`crate::Place::call`].
    pub spot: Option<String>,
    pub at: Millis,
    pub text: String,
    /// Each thing done, when the line stands for several, or the whole text of a message.
    pub parts: Vec<String>,
    /// The tool that did it. None for messages, answers and errors.
    pub kind: Option<ToolKind>,
    pub failed: bool,
}

/// The outline of a session as it stood at `until`. `name` puts a tool call in plain words.
pub fn outline(store: &Store, root: &Id, until: Option<Millis>, name: &dyn Fn(&ToolPart) -> String) -> Vec<Line> {
    let mut builder = Builder { store, until, name, lines: Vec::new(), seen: FxHashSet::default() };
    builder.session(root, 1);
    builder.lines
}

/// "3 edits, 1 command, 2 agents", for the work under a message.
pub fn summary(work: &[Line]) -> String {
    let count =
        |kinds: &[ToolKind]| work.iter().filter(|line| line.kind.is_some_and(|kind| kinds.contains(&kind))).count();
    let failed = work.iter().filter(|line| line.failed).count();
    let told = |count: usize, one: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        many => Some(format!("{many} {one}s")),
    };
    [
        told(count(&[ToolKind::Edit]), "edit"),
        told(count(&[ToolKind::Shell, ToolKind::Verify]), "command"),
        told(count(&[ToolKind::Agent]), "agent"),
        (failed > 0).then(|| format!("{failed} failed")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

struct Builder<'a> {
    store: &'a Store,
    until: Option<Millis>,
    name: &'a dyn Fn(&ToolPart) -> String,
    lines: Vec<Line>,
    seen: FxHashSet<Id>,
}

/// Work of one kind in a row, told in one line.
struct Run<'a> {
    message: Id,
    at: Millis,
    calls: Vec<&'a ToolPart>,
}

impl<'a> Builder<'a> {
    fn session(&mut self, id: &Id, depth: usize) {
        let store = self.store;
        let Some(transcript) = store.transcript(id).filter(|_| self.seen.insert(id.clone())) else { return };
        let revert = store.session(id).and_then(|session| session.info.revert.as_ref());
        let revert = revert.map(|revert| revert.message.as_str());
        let line = |message: &Message, spot: Option<String>, text: String| Line {
            depth,
            session: id.clone(),
            message: message.id.clone(),
            spot,
            at: message.time.created,
            text,
            parts: Vec::new(),
            kind: None,
            failed: false,
        };
        let mut run = Run { message: id.clone(), at: 0.0, calls: Vec::new() };
        let mut answer: Option<Line> = None;
        for message in &transcript.messages {
            if revert == Some(&*message.id) || self.until.is_some_and(|at| message.time.created > at) {
                break;
            }
            match &message.body {
                // What an agent was asked repeats the line that started it.
                MessageBody::User { .. } if depth > 1 => {}
                MessageBody::User { text, .. } => {
                    self.end(id, depth, &mut run);
                    self.lines.extend(answer.take());
                    let parts = vec![text.trim().to_owned()];
                    let text = first_line(text);
                    let text = if text.is_empty() { "A message with files only".to_owned() } else { text };
                    self.lines.push(Line { depth: 0, parts, ..line(message, None, text) });
                }
                MessageBody::Shell { command, status, exit, .. } => {
                    self.end(id, depth, &mut run);
                    let failed = exit.is_some_and(|code| code != 0.0);
                    let verb = if status == "running" { "Running" } else { "Ran" };
                    let text = format!("{verb} {}{}", first_line(command), if failed { ", failed" } else { "" });
                    self.lines.push(Line { failed, kind: Some(ToolKind::Shell), ..line(message, None, text) });
                }
                MessageBody::Assistant(assistant) => {
                    for (ix, part) in assistant.content.iter().enumerate() {
                        if self.later(part) {
                            break;
                        }
                        match part {
                            Part::Text { text } if !text.trim().is_empty() => {
                                let told = format!("Answered: {}", plain(text));
                                let done =
                                    message.time.completed.filter(|done| self.until.is_none_or(|at| *done <= at));
                                answer = Some(Line {
                                    at: done.unwrap_or(message.time.created),
                                    parts: vec![text.trim().to_owned()],
                                    ..line(message, Some(ix.to_string()), told)
                                });
                            }
                            Part::Tool(call) => {
                                // Words before more work were not the answer yet.
                                answer = None;
                                if !run.calls.last().is_some_and(|last| self.together(last, call)) {
                                    self.end(id, depth, &mut run);
                                    (run.message, run.at) = (message.id.clone(), message.time.created);
                                }
                                run.calls.push(call);
                            }
                            _ => {}
                        }
                    }
                    let done = self.until.is_none_or(|at| message.time.completed.is_none_or(|done| done <= at));
                    let Some(error) = assistant.error.as_ref().filter(|_| done) else { continue };
                    self.end(id, depth, &mut run);
                    let stopped = matches!(error.kind.as_str(), "aborted" | "interrupted");
                    let text = if stopped { "Interrupted".to_owned() } else { first_line(&error.message) };
                    let spot = Some("error".to_owned());
                    self.lines.push(Line { failed: !stopped, ..line(message, spot, text) });
                }
                _ => {}
            }
        }
        self.end(id, depth, &mut run);
        self.lines.extend(answer);
    }

    fn later(&self, part: &Part) -> bool {
        let Some(at) = self.until else { return false };
        match part {
            Part::Reasoning { time, .. } => time.is_some_and(|time| time.created > at),
            Part::Tool(tool) => tool.time.created > at,
            _ => false,
        }
    }

    fn running(&self, tool: &ToolPart) -> bool {
        tool.state.is_live() || self.until.is_some_and(|at| tool.time.completed.is_some_and(|done| done > at))
    }

    fn failed(&self, tool: &ToolPart) -> bool {
        if self.running(tool) {
            return false;
        }
        match &tool.state {
            ToolState::Error { .. } => true,
            ToolState::Completed { metadata, .. } => {
                let code = metadata.get("exit").or_else(|| metadata.get("exitCode")).and_then(Value::as_i64);
                let status = metadata.get("status").and_then(Value::as_str);
                code.is_some_and(|code| code != 0) || matches!(status, Some("failed" | "errored"))
            }
            _ => false,
        }
    }

    /// Reads and searches are told together, and so are edits to one file.
    fn together(&self, last: &ToolPart, next: &ToolPart) -> bool {
        if self.failed(last) || self.failed(next) {
            return false;
        }
        let looks = |tool: &ToolPart| matches!(ToolKind::of(&tool.name), ToolKind::Read | ToolKind::Search);
        let edits = |tool: &ToolPart| ToolKind::of(&tool.name) == ToolKind::Edit && !path(tool).is_empty();
        looks(last) && looks(next) || edits(last) && edits(next) && path(last) == path(next)
    }

    /// Writes down the work gathered so far, and under a started agent, that agent's own work.
    fn end(&mut self, session: &Id, depth: usize, run: &mut Run<'a>) {
        let calls = std::mem::take(&mut run.calls);
        let Some(first) = calls.first() else { return };
        let kind = ToolKind::of(&first.name);
        let failed = self.failed(first);
        let parts: Vec<String> = calls.iter().map(|call| (self.name)(call)).collect();
        let text = match kind {
            ToolKind::Read | ToolKind::Search if calls.len() > 1 => looked(&calls),
            ToolKind::Edit => format!("{}{}", parts[0], changed(&calls)),
            ToolKind::Agent => started(first).unwrap_or_else(|| parts[0].clone()),
            _ => parts[0].clone(),
        };
        self.lines.push(Line {
            depth,
            session: session.clone(),
            message: run.message.clone(),
            spot: Some(first.id.clone()),
            at: if first.time.created > 0.0 { first.time.created } else { run.at },
            text: if failed { format!("{text}, failed") } else { text },
            parts: if calls.len() > 1 { parts } else { Vec::new() },
            kind: Some(kind),
            failed,
        });
        if kind == ToolKind::Agent
            && depth <= DEPTH
            && let Some(child) = child(first)
        {
            self.session(&child, depth + 1);
        }
    }
}

fn field<'a>(value: Option<&'a Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| value?.get(key)?.as_str()).filter(|text| !text.is_empty())
}

fn child(tool: &ToolPart) -> Option<Id> {
    let keys = &["sessionID", "sessionId"];
    field(tool.state.metadata(), keys).or_else(|| field(tool.state.input(), keys)).map(Id::from)
}

fn path(tool: &ToolPart) -> &str {
    field(tool.state.input(), &["path", "filePath", "file_path", "file"]).unwrap_or_default()
}

/// "Read 6 files, searched twice".
fn looked(calls: &[&ToolPart]) -> String {
    let searches = calls.iter().filter(|call| ToolKind::of(&call.name) == ToolKind::Search).count();
    let files: FxHashSet<&str> = calls
        .iter()
        .filter(|call| ToolKind::of(&call.name) == ToolKind::Read)
        .map(|call| if path(call).is_empty() { call.id.as_str() } else { path(call) })
        .collect();
    let read = match files.len() {
        0 => None,
        1 => Some("read 1 file".to_owned()),
        many => Some(format!("read {many} files")),
    };
    let searched = match searches {
        0 => None,
        1 => Some("searched once".to_owned()),
        2 => Some("searched twice".to_owned()),
        many => Some(format!("searched {many} times")),
    };
    let text = read.into_iter().chain(searched).collect::<Vec<_>>().join(", ");
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// ", +12 -3", as far as the edits reported it.
fn changed(calls: &[&ToolPart]) -> String {
    let count = |value: &Value, key: &str| value.get(key).and_then(Value::as_u64).unwrap_or_default();
    let (mut added, mut removed) = (0, 0);
    for data in calls.iter().filter_map(|call| call.state.metadata()) {
        let files = data
            .get("files")
            .and_then(Value::as_array)
            .filter(|files| files.iter().any(|file| file.get("additions").is_some()));
        for one in files.map_or_else(|| vec![data], |files| files.iter().collect()) {
            added += count(one, "additions");
            removed += count(one, "deletions");
        }
    }
    match (added, removed) {
        (0, 0) => String::new(),
        (added, 0) => format!(", +{added}"),
        (0, removed) => format!(", -{removed}"),
        (added, removed) => format!(", +{added} -{removed}"),
    }
}

/// "Started coder: Server passkey routes".
fn started(tool: &ToolPart) -> Option<String> {
    let input = tool.state.input();
    let task = field(input, &["title", "description", "prompt"]).map(first_line)?;
    Some(match field(input, &["agent", "subagent_type"]) {
        Some(agent) => format!("Started {agent}: {task}"),
        None => format!("Started an agent: {task}"),
    })
}

/// The first line without the marks that Markdown puts around it.
fn plain(text: &str) -> String {
    first_line(text).trim_start_matches(['#', '>', '*', '-', ' ']).replace(['`', '*'], "")
}

fn first_line(text: &str) -> String {
    text.trim().lines().next().unwrap_or_default().to_owned()
}
