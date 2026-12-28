//! Reads a transcript into what happened: files changed, commands run, how it ended, what was said.

use serde_json::Value;

use super::Told;
use super::commands::is_check;
use crate::model::{Message, MessageBody, Outcome, Part, ToolKind, ToolPart, ToolState};
use crate::store::RunState;

/// One edit of one file, or one command.
#[derive(Clone, Debug)]
pub struct Act {
    pub at: f64,
    /// The file, or the command.
    pub what: String,
    pub edit: bool,
    /// A test, a build or another check.
    pub check: bool,
    pub failed: bool,
    pub background: bool,
    pub output: String,
    pub patch: String,
    /// The subagent that did it.
    pub by: Option<String>,
}

/// What became of one file.
#[derive(Clone, Debug)]
pub struct Did {
    pub path: String,
    pub times: usize,
    /// None when a tool did not say.
    pub added: Option<u64>,
    pub removed: Option<u64>,
    pub deleted: bool,
}

/// Why the agent stopped before it was done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Stopped,
    Failed(String),
    /// Out of context.
    Full(String),
    /// The answer hit the output limit.
    Cut,
}

#[derive(Clone, Debug, Default)]
pub struct Work {
    /// The last thing the user asked for.
    pub asked: String,
    /// The agent's closing words.
    pub said: String,
    /// In the order they happened.
    pub acts: Vec<Act>,
    pub end: Option<End>,
    files: Vec<Did>,
    /// Background commands that reported their end.
    ended: Vec<String>,
}

impl Work {
    /// None when there is nothing to go by: no session, or a prompt without any answer.
    pub fn read(told: &[Told], directory: &str, run: RunState) -> Option<Self> {
        let main = told.first()?;
        let from = start(main.messages);
        let messages = &main.messages[from..];
        let since = messages.first()?.time.created;
        let mut work = Self::default();
        let mut finish = None;
        let mut error = None;
        for message in messages {
            match &message.body {
                MessageBody::User { text, .. } => {
                    text.trim().clone_into(&mut work.asked);
                    work.said.clear();
                }
                MessageBody::Assistant(assistant) => {
                    let texts: Vec<&str> = assistant
                        .content
                        .iter()
                        .filter_map(|part| match part {
                            Part::Text { text } if !text.trim().is_empty() => Some(text.trim()),
                            _ => None,
                        })
                        .collect();
                    if !texts.is_empty() {
                        work.said = texts.join("\n\n");
                    }
                    finish = assistant.finish.as_deref();
                    error = assistant.error.as_ref().map(|error| (error.kind.clone(), error.message.clone()));
                }
                MessageBody::Idle { error: Some(ended), .. } => {
                    error = Some((ended.kind.clone(), ended.message.clone()));
                }
                _ => {}
            }
        }
        for (ix, session) in told.iter().enumerate() {
            let by = (ix > 0).then(|| session.title.to_owned());
            let messages = if ix == 0 { messages } else { session.messages };
            for message in messages.iter().filter(|message| ix == 0 || message.time.created >= since) {
                work.take(message, by.as_ref(), directory);
            }
        }
        work.acts.sort_by(|a, b| a.at.total_cmp(&b.at));
        work.count(told, since, directory);
        let last = messages.iter().rev().find_map(|message| match &message.body {
            MessageBody::Idle { outcome, .. } => Some(*outcome),
            MessageBody::User { .. } => Some(None),
            _ => None,
        });
        let outcome = last.flatten().or(match run {
            RunState::Failed => Some(Outcome::Failed),
            RunState::Interrupted => Some(Outcome::Interrupted),
            _ => None,
        });
        work.end = match (outcome, error, finish) {
            (Some(Outcome::Interrupted), ..) => Some(End::Stopped),
            (Some(Outcome::Failed), error, _) => {
                let (kind, message) = error.unwrap_or_default();
                let message = if message.trim().is_empty() { "no reason was given".to_owned() } else { message };
                Some(if too_long(&kind, &message) { End::Full(message) } else { End::Failed(message) })
            }
            (_, _, Some("length")) => Some(End::Cut),
            _ => None,
        };
        (!work.said.is_empty() || !work.acts.is_empty() || work.end.is_some()).then_some(work)
    }

    pub fn edits(&self) -> impl Iterator<Item = &Act> {
        self.acts.iter().filter(|act| act.edit)
    }

    pub fn commands(&self) -> impl Iterator<Item = &Act> {
        self.acts.iter().filter(|act| !act.edit && !act.background)
    }

    pub fn running(&self) -> impl Iterator<Item = &Act> {
        self.acts.iter().filter(|act| act.background && !self.ended.contains(&act.what))
    }

    pub fn files(&self) -> Vec<&Did> {
        self.files.iter().collect()
    }

    fn take(&mut self, message: &Message, by: Option<&String>, directory: &str) {
        match &message.body {
            MessageBody::Assistant(assistant) => {
                for part in &assistant.content {
                    if let Part::Tool(tool) = part {
                        self.tool(tool, message.time.created, by, directory);
                    }
                }
            }
            // The server tells the agent about a background command's end under the command's own name.
            MessageBody::Synthetic { description: Some(command), .. } => self.ended.push(command.clone()),
            _ => {}
        }
    }

    fn tool(&mut self, tool: &ToolPart, message: f64, by: Option<&String>, directory: &str) {
        let (input, metadata) = match &tool.state {
            ToolState::Completed { input, metadata, .. } | ToolState::Error { input, metadata, .. } => {
                (input, metadata)
            }
            _ => return,
        };
        let failed = matches!(tool.state, ToolState::Error { .. });
        let at = tool.time.completed.unwrap_or(if tool.time.created > 0. { tool.time.created } else { message });
        let act = Act {
            at,
            what: String::new(),
            edit: false,
            check: false,
            failed,
            background: false,
            output: String::new(),
            patch: String::new(),
            by: by.cloned(),
        };
        match ToolKind::of(&tool.name) {
            ToolKind::Edit if !failed => {
                for (path, patch) in touched(input, metadata) {
                    self.acts.push(Act { what: relative(&path, directory), edit: true, patch, ..act.clone() });
                }
            }
            ToolKind::Shell => {
                let Some(command) = text(input, &["command"]).filter(|command| !command.trim().is_empty()) else {
                    return;
                };
                let output = tool.state.text();
                let code = ["exit", "exitCode"].iter().find_map(|key| metadata.get(key).and_then(Value::as_i64));
                let late = metadata.get("timeout").and_then(Value::as_bool) == Some(true);
                let background = metadata.get("status").and_then(Value::as_str) == Some("running");
                let reason = match &tool.state {
                    ToolState::Error { error, .. } => error.message.clone(),
                    _ => String::new(),
                };
                self.acts.push(Act {
                    check: !background && is_check(command),
                    what: command.trim().to_owned(),
                    failed: failed || late || code.is_some_and(|code| code != 0),
                    background,
                    output: if output.trim().is_empty() { reason } else { output },
                    ..act
                });
            }
            ToolKind::Verify if tool.name != "debug" => {
                let output = tool.state.text();
                let status = metadata.get("status").and_then(Value::as_str).unwrap_or_default();
                let bad = matches!(status, "failed" | "errored") || output.contains("\"status\":\"failed\"");
                let what = text(input, &["command", "kind", "check"]).unwrap_or(&tool.name).to_owned();
                self.acts.push(Act { what, check: true, failed: failed || bad, output, ..act });
            }
            _ => {}
        }
    }

    /// Adds up the edits by file. Files that only a step's snapshot names were changed by a command.
    fn count(&mut self, told: &[Told], since: f64, directory: &str) {
        for act in self.acts.iter().filter(|act| act.edit) {
            let (added, removed) = sizes(&act.patch);
            let known = !act.patch.is_empty();
            let deleted = act.patch.contains("+++ /dev/null");
            match self.files.iter_mut().find(|did| did.path == act.what) {
                Some(did) => {
                    did.times += 1;
                    did.added = did.added.filter(|_| known).map(|sum| sum + added);
                    did.removed = did.removed.filter(|_| known).map(|sum| sum + removed);
                    did.deleted = deleted;
                }
                None => self.files.push(Did {
                    path: act.what.clone(),
                    times: 1,
                    added: known.then_some(added),
                    removed: known.then_some(removed),
                    deleted,
                }),
            }
        }
        let steps = told.iter().flat_map(|session| session.messages).filter(|message| message.time.created >= since);
        for message in steps {
            let MessageBody::Assistant(assistant) = &message.body else { continue };
            for path in assistant.snapshot.iter().flat_map(|snapshot| &snapshot.files) {
                let path = relative(path, directory);
                if !self.files.iter().any(|did| did.path == path) {
                    self.files.push(Did { path, times: 0, added: None, removed: None, deleted: false });
                }
            }
        }
    }
}

/// Where the last piece of work begins. A message sent while the agent worked does not begin a new one.
fn start(messages: &[Message]) -> usize {
    let is_user = |message: &Message| matches!(message.body, MessageBody::User { .. });
    let is_idle = |message: &Message| matches!(message.body, MessageBody::Idle { .. });
    let end = messages.iter().rposition(|message| !is_idle(message)).map_or(0, |ix| ix + 1);
    match messages[..end].iter().rposition(is_idle) {
        Some(idle) => messages[idle..end].iter().position(is_user).map_or(idle, |ix| idle + ix),
        None => messages[..end].iter().rposition(is_user).unwrap_or(0),
    }
}

fn text<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| value.get(key).and_then(Value::as_str))
}

/// The files an edit changed, each with its diff when the tool gave one.
fn touched(input: &Value, metadata: &Value) -> Vec<(String, String)> {
    let patch = |value: &Value| text(value, &["patch", "diff"]).unwrap_or_default().to_owned();
    if let Some(files) = metadata.get("files").and_then(Value::as_array).filter(|files| !files.is_empty()) {
        return files
            .iter()
            .filter_map(|file| {
                let path = file.as_str().or_else(|| text(file, &["file", "path"]))?;
                Some((path.to_owned(), patch(file)))
            })
            .collect();
    }
    let Some(path) = text(metadata, &["path"]).or_else(|| text(input, &["path", "filePath", "file"])) else {
        return Vec::new();
    };
    let mut diff = patch(metadata);
    if diff.is_empty() {
        let written = text(input, &["newString", "content"]).unwrap_or_default();
        let old = text(input, &["oldString"]).unwrap_or_default();
        diff = old.lines().map(|line| format!("-{line}\n")).collect();
        diff.extend(written.lines().map(|line| format!("+{line}\n")));
    }
    vec![(path.to_owned(), diff)]
}

/// A path as the project knows it, with forward slashes.
fn relative(path: &str, directory: &str) -> String {
    let (path, root) = (path.replace('\\', "/"), directory.replace('\\', "/"));
    let root = root.trim_end_matches('/');
    let inside = (!root.is_empty())
        .then(|| path.get(..root.len()).filter(|head| head.eq_ignore_ascii_case(root)))
        .flatten()
        .and_then(|_| path[root.len()..].strip_prefix('/'));
    inside.unwrap_or(path.trim_start_matches("./")).to_owned()
}

fn sizes(patch: &str) -> (u64, u64) {
    let count = |sign: char, head: &str| {
        patch.lines().filter(|line| line.starts_with(sign) && !line.starts_with(head)).count() as u64
    };
    (count('+', "+++ "), count('-', "--- "))
}

fn too_long(kind: &str, message: &str) -> bool {
    let all = format!("{kind} {message}").to_lowercase();
    all.contains("context")
        && ["length", "window", "overflow", "too long", "too large", "exceed", "limit"]
            .iter()
            .any(|word| all.contains(word))
        || all.contains("prompt is too long")
}

const CODE: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "py", "go", "java", "kt", "swift", "c", "h", "cc", "cpp",
    "hpp", "cs", "rb", "php", "scala", "lua", "ex", "exs", "erl", "vue", "svelte", "dart", "zig", "hs", "ml", "clj",
    "v", "sv", "vhd", "jl", "r", "m", "sh", "sql",
];

pub fn is_code(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, end)| CODE.contains(&end.to_lowercase().as_str()))
}

pub fn is_test(path: &str) -> bool {
    let path = path.to_lowercase();
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let folder =
        folders.split('/').any(|folder| matches!(folder, "test" | "tests" | "__tests__" | "spec" | "specs" | "e2e"));
    folder
        || name.starts_with("test_")
        || [".test.", ".spec.", "_test.", "_spec.", "-test.", "tests."].iter().any(|part| name.contains(part))
}

/// Lines the agent wrote into code that say it is not finished.
pub fn marks(work: &Work) -> Vec<(String, String)> {
    const MARKS: &[&str] =
        &["TODO", "FIXME", "XXX", "todo!(", "unimplemented!(", "NotImplementedError", "not implemented"];
    let mut found = Vec::new();
    for act in work.edits().filter(|act| is_code(&act.what)) {
        for line in act.patch.lines() {
            // A later edit that takes the line out again settles it.
            if let Some(gone) = line.strip_prefix('-').map(str::trim) {
                found.retain(|(file, kept): &(String, String)| *file != act.what || kept != gone);
            }
            let Some(new) = line.strip_prefix('+').filter(|_| !line.starts_with("+++ ")).map(str::trim) else {
                continue;
            };
            let entry = (act.what.clone(), new.to_owned());
            if MARKS.iter().any(|mark| new.contains(mark)) && !found.contains(&entry) {
                found.push(entry);
            }
        }
    }
    found.truncate(4);
    found
}

/// The name a line declares for other files to call.
fn declares(line: &str, path: &str) -> Option<String> {
    let end = path.rsplit('.').next().unwrap_or_default();
    let rest = match end {
        "rs" => {
            line.strip_prefix("pub ")?.trim_start_matches("async ").trim_start_matches("const ").strip_prefix("fn ")?
        }
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "mts" => {
            let rest = line.strip_prefix("export ")?.trim_start_matches("default ").trim_start_matches("async ");
            match rest.strip_prefix("function ") {
                Some(rest) => rest,
                None => {
                    rest.strip_prefix("const ").filter(|rest| rest.contains("=>") || rest.contains("= function"))?
                }
            }
        }
        "py" => line.trim_start_matches("async ").strip_prefix("def ").filter(|rest| !rest.starts_with('_'))?,
        "go" => line.strip_prefix("func ").filter(|rest| rest.starts_with(char::is_uppercase))?,
        _ => return None,
    };
    let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$')).collect();
    (!name.is_empty()).then_some(name)
}

/// New public functions with no comment above them, or below for Python.
pub fn bare_functions(work: &Work) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    for act in work.edits().filter(|act| !is_test(&act.what)) {
        let lines: Vec<&str> = act.patch.lines().filter(|line| !line.starts_with("+++ ")).collect();
        let shown = |ix: usize| lines.get(ix).map_or("", |line| line.get(1..).unwrap_or_default());
        for (ix, line) in lines.iter().enumerate() {
            let Some(new) = line.strip_prefix('+') else { continue };
            let new = if act.what.ends_with(".rs") { new.trim_start() } else { new };
            let Some(name) = declares(new, &act.what) else { continue };
            // An edit that rewrites a function shows its old line too.
            let old =
                lines.iter().any(|line| line.strip_prefix('-').is_some_and(|old| old.contains(&format!("{name}("))));
            let above = lines[..ix]
                .iter()
                .rposition(|line| {
                    !line.starts_with('-') && !line.get(1..).unwrap_or_default().trim_start().starts_with(['#', '@'])
                })
                .map_or("", &shown);
            let direct = if ix > 0 { shown(ix - 1).trim() } else { "" };
            let told = [above.trim(), direct].iter().any(|line| {
                ["//", "/*", "*", "\"\"\""].iter().any(|sign| line.starts_with(sign)) || line.ends_with("*/")
            }) || (act.what.ends_with(".py")
                && ((ix + 1)..(ix + 3)).any(|ix| shown(ix).trim_start().starts_with("\"\"\"")))
                || (act.what.ends_with(".py") && direct.starts_with('#'));
            let known = found.iter().any(|(had, file)| *had == name && *file == act.what);
            if !old && !told && !known {
                found.push((name, act.what.clone()));
            }
        }
    }
    found
}
