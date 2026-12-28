//! What the agents of one session wrote and did, up to a moment.

use serde_json::Value;

use super::parse::Check;
use crate::model::*;
use crate::store::Store;

#[derive(Clone, Debug, PartialEq)]
pub struct Speaker {
    pub id: Id,
    /// "coder".
    pub agent: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    /// Index into `Log::speakers`.
    pub by: usize,
    pub at: Millis,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    /// It ended, but nothing says how.
    Unclear,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub by: usize,
    pub started: Millis,
    pub ended: Millis,
    pub command: String,
    pub checks: Vec<Check>,
    pub outcome: Outcome,
    /// How it ended, in words: "Exited with code 1".
    pub note: String,
    /// "21 pass" in its output.
    pub passed: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub by: usize,
    pub at: Millis,
    /// Relative to the project, with forward slashes.
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Log {
    pub speakers: Vec<Speaker>,
    pub said: Vec<Said>,
    /// By the time they ended.
    pub runs: Vec<Run>,
    pub edits: Vec<Edit>,
    /// Files a step changed in any way, with who took the step.
    pub touched: Vec<(usize, String)>,
    /// When the session began.
    pub start: Millis,
    /// Some messages are still on the server.
    pub partial: bool,
}

/// Output longer than this is read from its end, where the counts are.
const TAIL: usize = 8_000;

impl Log {
    /// Reads the sessions in `family`, the lead first. Nothing after `until` counts.
    pub fn read(store: &Store, family: &[Id], until: Millis) -> Log {
        let mut log = Log::default();
        for id in family {
            let Some(session) = store.session(id) else { continue };
            let info = &session.info;
            if log.speakers.is_empty() {
                log.start = info.time.created;
            }
            let by = log.speakers.len();
            log.speakers.push(Speaker {
                id: id.clone(),
                agent: info.agent.clone().unwrap_or_else(|| "agent".into()),
                title: info.title.clone().unwrap_or_default(),
            });
            let Some(transcript) = store.transcript(id) else { continue };
            log.partial |= transcript.older.is_some();
            let root = &info.location.directory;
            for message in transcript.messages.iter().filter(|message| message.time.created <= until) {
                log.message(by, message, root, until);
            }
        }
        log.said.sort_by(|a, b| a.at.total_cmp(&b.at));
        log.runs.sort_by(|a, b| a.ended.total_cmp(&b.ended));
        log.edits.sort_by(|a, b| a.at.total_cmp(&b.at));
        log
    }

    fn message(&mut self, by: usize, message: &Message, root: &str, until: Millis) {
        let ended = message.time.completed.or(message.time.streamed);
        let assistant = match &message.body {
            MessageBody::Assistant(assistant) => assistant,
            MessageBody::Shell { command, exit, output, .. } => {
                let output = output.as_ref().map_or("", |output| output.output.as_str());
                let Some(ended) = ended.filter(|at| *at <= until && exit.is_some()) else { return };
                let run = run(by, command, &[], exit.map(|code| code as i64), None, output);
                self.runs.push(Run { started: message.time.created, ended, ..run });
                return;
            }
            _ => return,
        };
        let begins = |part: &Part| match part {
            Part::Tool(tool) => Some(tool.time.created),
            Part::Reasoning { time, .. } => time.map(|time| time.created),
            _ => None,
        };
        let mut before = message.time.created;
        for (ix, part) in assistant.content.iter().enumerate() {
            match part {
                Part::Text { text } => {
                    let next = assistant.content[ix + 1..].iter().find_map(begins).filter(|at| *at > 0.0);
                    // Text that is still arriving may end in half a sentence.
                    let last = ix + 1 == assistant.content.len();
                    let at = if last { message.time.streamed.or(ended) } else { next.or(Some(before)) };
                    if let Some(at) = at.filter(|at| *at <= until) {
                        self.said.push(Said { by, at: at.max(before), text: text.clone() });
                    }
                }
                Part::Tool(tool) => {
                    let end = tool.time.completed.filter(|at| *at <= until);
                    if let Some(end) = end.filter(|_| !tool.state.is_live()) {
                        before = before.max(end);
                        self.tool(by, tool, end, root);
                    }
                }
                Part::Reasoning { time, .. } => {
                    let end = time.and_then(|time| time.completed).filter(|at| *at <= until);
                    before = before.max(end.unwrap_or(before));
                }
                Part::Unknown => {}
            }
        }
        if let Some(files) = assistant.snapshot.as_ref().map(|snapshot| &snapshot.files)
            && ended.is_some_and(|at| at <= until)
        {
            self.touched.extend(files.iter().map(|file| (by, relative(file, root))));
        }
    }

    fn tool(&mut self, by: usize, tool: &ToolPart, end: Millis, root: &str) {
        let input = tool.state.input().unwrap_or(&Value::Null);
        let metadata = tool.state.metadata().unwrap_or(&Value::Null);
        let error = match &tool.state {
            ToolState::Error { error, .. } => Some(error.message.as_str()),
            _ => None,
        };
        let kind = ToolKind::of(&tool.name);
        if kind == ToolKind::Edit && error.is_none() {
            let paths = edited(input, metadata);
            self.edits.extend(paths.iter().map(|path| Edit { by, at: end, path: relative(path, root) }));
        }
        if !matches!(kind, ToolKind::Shell | ToolKind::Verify) {
            return;
        }
        let field = |key: &str| input.get(key).and_then(Value::as_str);
        let command = ["command", "code", "kind", "check"].iter().find_map(|key| field(key)).unwrap_or(&tool.name);
        let code = metadata.get("exit").or_else(|| metadata.get("exitCode")).and_then(Value::as_f64);
        let status = metadata.get("status").and_then(Value::as_str).filter(|_| kind == ToolKind::Verify);
        let known = match (error, status) {
            (Some(_), _) | (_, Some("failed" | "errored")) => Some(false),
            (_, Some("passed")) => Some(true),
            _ => None,
        };
        let mut run = run(by, command, &checks_of(&tool.name), code.map(|code| code as i64), known, &tool.state.text());
        if let Some(error) = error.filter(|_| code.is_none()) {
            run.note = error.lines().next().unwrap_or_default().to_owned();
        }
        self.runs.push(Run { started: tool.time.ran.unwrap_or(tool.time.created), ended: end, ..run });
    }
}

fn run(by: usize, command: &str, more: &[Check], code: Option<i64>, known: Option<bool>, output: &str) -> Run {
    let mut from = output.len().saturating_sub(TAIL);
    while !output.is_char_boundary(from) {
        from += 1;
    }
    let output = &output[from..];
    let mut checks = checks_of(command);
    checks.extend(more.iter().filter(|check| !checks.contains(check)).copied().collect::<Vec<_>>());
    let failed = counted(output, &["fail", "failed", "failing", "failures"]).filter(|count| *count > 0);
    // The exit code of `test | tail` is that of `tail`.
    let hidden = command.contains(" | ") || command.contains("|| true") || command.contains("; ");
    let (outcome, note) = match (code, known, failed) {
        (Some(code), _, _) if code != 0 => (Outcome::Failed, format!("Exited with code {code}")),
        (_, Some(false), _) => (Outcome::Failed, "Failed".to_owned()),
        (Some(_) | None, _, Some(count)) if hidden || (code.is_none() && known.is_none()) => {
            (Outcome::Failed, format!("Its output counts {count} failed"))
        }
        (Some(_), _, _) | (_, Some(true), _) => (Outcome::Passed, "Passed".to_owned()),
        _ => (Outcome::Unclear, "Ended, but its result was not recorded".to_owned()),
    };
    let passed = counted(output, &["pass", "passed", "passing"]);
    let command = command.trim().to_owned();
    Run { by, started: 0.0, ended: 0.0, command, checks, outcome, note, passed }
}

/// The largest number in front of one of these words.
fn counted(output: &str, words: &[&str]) -> Option<u32> {
    let mut found = None;
    let mut last: Option<u32> = None;
    for word in output.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()) {
        if words.contains(&word.to_lowercase().as_str()) {
            found = found.max(last);
        }
        last = word.parse().ok();
    }
    found
}

/// The files an edit call changed: from what it reports, or else from what it was asked.
fn edited(input: &Value, metadata: &Value) -> Vec<String> {
    const KEYS: [&str; 5] = ["path", "filePath", "file_path", "file", "relativePath"];
    let named = |value: &Value| {
        value.as_str().or_else(|| KEYS.iter().find_map(|key| value.get(key)?.as_str())).map(str::to_owned)
    };
    let mut paths: Vec<String> =
        metadata.get("files").and_then(Value::as_array).into_iter().flatten().filter_map(named).collect();
    if paths.is_empty() {
        paths.extend(named(input).filter(|_| input.is_object()).or_else(|| named(metadata)));
    }
    if paths.is_empty()
        && let Some(patch) = ["patchText", "patch", "input"].iter().find_map(|key| input.get(key)?.as_str())
    {
        let heads = ["*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: "];
        paths.extend(
            patch.lines().filter_map(|line| heads.iter().find_map(|head| line.strip_prefix(head))).map(str::to_owned),
        );
    }
    paths
}

/// A path without the project folder in front, with forward slashes.
pub fn relative(path: &str, root: &str) -> String {
    let path = path.trim().replace('\\', "/");
    let root = root.replace('\\', "/");
    let root = root.trim_end_matches('/');
    let inside = path.get(..root.len()).filter(|head| !root.is_empty() && head.eq_ignore_ascii_case(root));
    let rest = inside.and_then(|_| path[root.len()..].strip_prefix('/')).unwrap_or(&path);
    rest.strip_prefix("./").unwrap_or(rest).to_owned()
}

const MANAGERS: &[&str] = &[
    "bun",
    "bunx",
    "npm",
    "npx",
    "pnpm",
    "yarn",
    "deno",
    "node",
    "python",
    "python3",
    "uv",
    "uvx",
    "poetry",
    "make",
    "just",
    "task",
    "turbo",
    "nx",
    "moon",
    "mvn",
    "gradle",
    "./gradlew",
    "dotnet",
    "mix",
    "rake",
    "bundle",
    "composer",
    "php",
    "swift",
    "docker",
    "go",
    "hatch",
    "tox",
    "xcodebuild",
];

fn check_word(word: &str) -> Option<Check> {
    let name = word.rsplit('/').next().unwrap_or(word);
    let name = name.split(':').next().unwrap_or(name);
    Some(match name {
        "test" | "tests" | "vitest" | "jest" | "pytest" | "mocha" | "ctest" | "rspec" | "phpunit" | "playwright" => {
            Check::Tests
        }
        "typecheck" | "type-check" | "types" | "check-types" | "tsc" | "vue-tsc" | "tsgo" | "mypy" | "pyright"
        | "vet" => Check::Types,
        "lint" | "eslint" | "biome" | "oxlint" | "ruff" | "golangci-lint" | "stylelint" | "clippy" => Check::Lint,
        "build" => Check::Build,
        _ if name.starts_with("migrat") => Check::Migration,
        _ => return None,
    })
}

/// Which checks a command line runs.
pub fn checks_of(command: &str) -> Vec<Check> {
    let mut out: Vec<Check> = Vec::new();
    for step in command.split(['\n', ';', '|', '&']) {
        let mut words =
            step.split_whitespace().map(|word| word.trim_matches(['"', '\'', '(', ')'])).skip_while(|word| {
                word.contains('=')
                    || matches!(*word, "sudo" | "time" | "env" | "timeout")
                    || word.parse::<f32>().is_ok()
            });
        let Some(first) = words.next() else { continue };
        let mut found: Vec<Check> = match first {
            "cargo" => match words.find(|word| !word.starts_with(['-', '+'])).unwrap_or_default() {
                "test" | "t" | "nextest" => vec![Check::Tests, Check::Types, Check::Build],
                "build" | "b" => vec![Check::Build, Check::Types],
                "check" | "c" => vec![Check::Types],
                "clippy" => vec![Check::Lint, Check::Types],
                _ => Vec::new(),
            },
            // The shell's own `test`.
            "test" if words.clone().next().is_some() => Vec::new(),
            _ if MANAGERS.contains(&first) => {
                words.filter(|word| !word.starts_with('-')).take(4).find_map(check_word).into_iter().collect()
            }
            _ => check_word(first).into_iter().collect(),
        };
        if first == "go" && found == [Check::Tests] {
            found.push(Check::Build);
        }
        out.extend(found.into_iter().filter(|check| !out.contains(check)).collect::<Vec<_>>());
    }
    out
}

/// The files or folders a test command limits itself to.
pub fn limited_to(command: &str) -> Vec<&str> {
    let named =
        |word: &&str| !word.starts_with(['-', '/', '.', '$', '>']) && word.contains('/') && !word.contains(['=', ':']);
    command.split_whitespace().skip_while(|word| check_word(word).is_none()).skip(1).filter(named).collect()
}
