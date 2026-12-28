//! What the agents did, step by step, in a form that claims can be held against.

use rustc_hash::FxHashSet;
use serde_json::Value;

use super::words;
use crate::insight::case::{Case, Touch, failure, field, touches};
use crate::model::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Check {
    Tests,
    Types,
    Lint,
    Build,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ran {
    Passed,
    Failed,
    /// It ran, but nothing says how it ended.
    Unclear,
}

/// One finished tool call, or a command the user ran in the chat.
#[derive(Clone, Debug)]
pub struct Deed {
    /// Index of the agent in the case.
    pub record: usize,
    pub start: Millis,
    pub end: Millis,
    pub kind: ToolKind,
    /// "Ran bun test", in one line.
    pub what: String,
    /// The command, search pattern or title.
    pub target: String,
    pub output: String,
    pub ran: Ran,
    pub checks: Vec<Check>,
    /// Checks a passing run proves on the way: `cargo test` cannot pass without a build.
    pub implied: Vec<Check>,
    /// Paths a check was limited to.
    pub scope: Vec<String>,
    pub touches: Vec<Touch>,
    /// Meaningful words of its target, paths and changed lines.
    pub words: FxHashSet<String>,
    /// Run by the user, not by an agent.
    pub by_user: bool,
}

impl Deed {
    pub fn is_edit(&self) -> bool {
        self.kind == ToolKind::Edit && self.ran != Ran::Failed
    }

    /// The most telling lines of a failed run, or the first lines of any other.
    pub fn lines(&self, limit: usize) -> Vec<String> {
        let telling = |line: &&str| {
            let line = line.to_lowercase();
            ["fail", "error", "expected", "received", "not ", "panicked", "cannot", "timed out"]
                .iter()
                .any(|sign| line.contains(sign))
                && !["0 fail", "0 error", "no error"].iter().any(|sign| line.trim_start().starts_with(sign))
        };
        let lines = || self.output.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with("$ "));
        let mut picked: Vec<&str> =
            if self.ran == Ran::Failed { lines().filter(telling).collect() } else { Vec::new() };
        if picked.is_empty() {
            picked = lines().collect();
        }
        picked.into_iter().take(limit).map(|line| cut(line, 160)).collect()
    }
}

/// The start of a text, cut between characters.
pub fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    text.chars().take(limit).chain("...".chars()).collect()
}

/// Every finished step of every agent, by the time it ended.
pub fn deeds(case: &Case) -> Vec<Deed> {
    let mut deeds = Vec::new();
    for (record, entry) in case.records.iter().enumerate() {
        let directory = &entry.info.location.directory;
        for message in &entry.messages {
            match &message.body {
                MessageBody::Assistant(assistant) => {
                    deeds.extend(assistant.content.iter().filter_map(|part| match part {
                        Part::Tool(tool) => deed(record, tool, directory),
                        _ => None,
                    }));
                }
                MessageBody::Shell { command, exit: Some(exit), output, .. } => {
                    let output = output.as_ref().map(|output| output.output.clone()).unwrap_or_default();
                    let end = message.time.completed.unwrap_or(message.time.created);
                    let mut step = command_step(record, command, output, Some(*exit as i64));
                    (step.start, step.end, step.by_user) = (message.time.created, end, true);
                    deeds.push(step);
                }
                MessageBody::Synthetic { text, .. } => {
                    if let Some(mut step) = background(record, text) {
                        step.end = message.time.created;
                        let call = |deed: &&Deed| deed.record == record && deed.target == step.target;
                        step.start = deeds.iter().rfind(call).map_or(step.end, |call| call.start);
                        deeds.push(step);
                    }
                }
                _ => {}
            }
        }
    }
    deeds.sort_by(|a, b| a.end.total_cmp(&b.end));
    deeds
}

/// A command left running in the background reports its end as a note to the agent:
/// `<shell id="..." state="completed" command="bun test">`, the output, `</shell>`.
fn background(record: usize, text: &str) -> Option<Deed> {
    let (head, rest) = text.strip_prefix("<shell ")?.split_once('\n')?;
    let command = head.split_once("command=\"")?.1.trim_end().strip_suffix("\">")?;
    let output = rest.rsplit_once("</shell>").map_or(rest, |(output, _)| output).trim();
    let cut_short = !head.contains("state=\"completed\"")
        || ["Timed out before", "Killed by"].iter().any(|sign| output.lines().any(|line| line.starts_with(sign)));
    let failed = output.lines().any(|line| line.starts_with("Exited with code"));
    let mut step = command_step(record, command, output.to_owned(), None);
    step.ran = if cut_short { Ran::Unclear } else { result(Some(!failed), &step.output) };
    Some(step)
}

/// The checks the service runs itself, by tool name.
fn own_check(name: &str) -> Option<(Check, &'static str)> {
    match name.strip_prefix("banyan_").unwrap_or(name) {
        "test" => Some((Check::Tests, "Ran the tests")),
        "typecheck" => Some((Check::Types, "Ran the type check")),
        "lint" => Some((Check::Lint, "Ran the linter")),
        "compile" => Some((Check::Build, "Compiled")),
        _ => None,
    }
}

fn command_step(record: usize, command: &str, output: String, exit: Option<i64>) -> Deed {
    let (checks, scope) = checks_of(command);
    let words = words::bag(command);
    let line = command.trim().lines().next().unwrap_or_default();
    Deed {
        record,
        start: 0.0,
        end: 0.0,
        kind: ToolKind::Shell,
        what: format!("Ran {}", cut(line, 120)),
        target: command.trim().to_owned(),
        ran: result(exit.map(|code| code == 0), &output),
        output,
        implied: implied(command),
        checks,
        scope,
        touches: Vec::new(),
        words,
        by_user: false,
    }
}

/// An exit code can come from the end of a pipe, so counted failures outweigh it.
fn result(passed: Option<bool>, output: &str) -> Ran {
    let (passes, fails) = counts(output);
    match passed {
        Some(false) => Ran::Failed,
        _ if fails.iter().any(|count| *count > 0) => Ran::Failed,
        Some(true) => Ran::Passed,
        None if passes.iter().any(|count| *count > 0) => Ran::Passed,
        None => Ran::Unclear,
    }
}

pub fn deed(record: usize, tool: &ToolPart, directory: &str) -> Option<Deed> {
    let end = tool.time.completed?;
    if tool.state.is_live() || refused(tool) {
        return None;
    }
    let own = own_check(&tool.name);
    let kind = if own.is_some() { ToolKind::Verify } else { ToolKind::of(&tool.name) };
    let input = tool.state.input();
    let metadata = tool.state.metadata();
    let mut output = tool.state.text();
    let broken = matches!(tool.state, ToolState::Error { .. });
    if let ToolState::Error { error, .. } = &tool.state
        && !output.contains(error.message.trim())
    {
        output = format!("{output}\n{}", error.message).trim().to_owned();
    }
    // The service's own checks answer with JSON around what the checker printed.
    let answer: Option<Value> = own.and_then(|_| serde_json::from_str(output.trim()).ok());
    let said = |key: &str| field(answer.as_ref(), &[key]).or_else(|| field(metadata, &[key]));
    let status = said("status").unwrap_or_default();
    let verdict = match status {
        "passed" | "pass" | "ok" | "success" => Some(true),
        "failed" | "fail" | "error" => Some(false),
        _ => None,
    };
    let number = |key: &str| answer.as_ref()?.get("summary")?.get(key)?.as_u64();
    if answer.is_some() {
        let counted = match (number("passed"), number("failed")) {
            (Some(passed), Some(failed)) => format!("{passed} pass, {failed} fail\n"),
            _ => String::new(),
        };
        output = format!("{counted}{}", said("rawOutput").unwrap_or_default());
    }
    let flagged = |key: &str| metadata.and_then(|metadata| metadata.get(key)?.as_bool());
    let exit = metadata.and_then(|metadata| metadata.get("exit").or_else(|| metadata.get("exitCode"))?.as_i64());
    let flag = flagged("passed").or_else(|| flagged("ok"));
    let passed = if failure(tool).is_some() { Some(false) } else { exit.map(|code| code == 0).or(verdict).or(flag) };
    let touched = touches(tool, directory);
    let path = || touched.first().map(|touch| touch.path.clone()).unwrap_or_default();
    let mut step = match kind {
        ToolKind::Shell | ToolKind::Verify => {
            let command = field(input, &["command", "code", "kind", "check", "path"]).unwrap_or_default();
            let mut step = command_step(record, command, output, None);
            // Left in the background, stopped by the clock, or unable to start: it has no result.
            let endless = ["running", "errored"].contains(&status) || flagged("timeout") == Some(true);
            step.ran = if endless { Ran::Unclear } else { result(passed, &step.output) };
            if kind == ToolKind::Verify {
                step.kind = kind;
                step.what =
                    if command.is_empty() { "Ran a check".into() } else { format!("Checked {}", cut(command, 120)) };
            }
            if let Some((check, name)) = own.filter(|_| step.checks.is_empty()) {
                let path = path();
                step.what = format!("{name} {path}").trim_end().to_owned();
                step.target = format!("{} {path}", tool.name).trim_end().to_owned();
                step.checks = vec![check];
                step.scope = Some(path).filter(|path| !path.is_empty() && path != ".").into_iter().collect();
            }
            if broken && exit.is_none() && kind == ToolKind::Verify {
                step.checks.clear();
            }
            step
        }
        _ => {
            let (what, target) = match kind {
                ToolKind::Read => (format!("Read {}", path()), path()),
                ToolKind::Edit if tool.name == "write" => (format!("Wrote {}", path()), path()),
                ToolKind::Edit => (format!("Edited {}", path()), path()),
                ToolKind::Search => {
                    let pattern = field(input, &["pattern", "query", "symbol", "name"]).unwrap_or_default();
                    (format!("Searched for {}", cut(pattern, 90)), pattern.to_owned())
                }
                ToolKind::Agent => {
                    let title = field(input, &["title", "description"]).unwrap_or("a task");
                    (format!("Delegated: {title}"), title.to_owned())
                }
                ToolKind::Web => {
                    let url = field(input, &["url", "query"]).unwrap_or("a page");
                    (format!("Looked up {url}"), url.to_owned())
                }
                _ => (format!("Used {}", tool.name.replace('_', " ")), tool.name.clone()),
            };
            let mut words = words::bag(&target);
            if kind == ToolKind::Edit {
                for touch in &touched {
                    words.extend(words::bag(&touch.path));
                    words.extend(words::bag(&changed_lines(touch)));
                }
            }
            Deed {
                record,
                start: 0.0,
                end: 0.0,
                kind,
                what: cut(&what, 160),
                target,
                ran: match passed {
                    Some(false) => Ran::Failed,
                    _ => Ran::Passed,
                },
                output,
                checks: Vec::new(),
                implied: Vec::new(),
                scope: Vec::new(),
                touches: touched,
                words,
                by_user: false,
            }
        }
    };
    (step.start, step.end) = (tool.time.created, end);
    Some(step)
}

/// A call the user or a rule turned down never ran.
fn refused(tool: &ToolPart) -> bool {
    let ToolState::Error { error, .. } = &tool.state else { return false };
    let text = format!("{} {}", error.kind, error.message).to_lowercase();
    ["permission", "rejected", "denied", "aborted", "cancelled"].iter().any(|word| text.contains(word))
        && tool.state.text().trim().is_empty()
}

/// Added and removed lines of a diff, without its headers.
pub fn changed_lines(touch: &Touch) -> String {
    let patch = touch.patch.as_deref().unwrap_or_default();
    patch
        .lines()
        .filter(|line| !line.starts_with("+++") && !line.starts_with("---"))
        .filter_map(|line| line.strip_prefix('+').or_else(|| line.strip_prefix('-')))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Numbers before "pass" and before "fail" in a test runner's output.
pub fn counts(output: &str) -> (Vec<u32>, Vec<u32>) {
    let (mut passes, mut fails) = (Vec::new(), Vec::new());
    let mut last: Option<u32> = None;
    for word in output.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '|')) {
        if word.is_empty() {
            continue;
        }
        let clean = word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
        if let Some(count) = last {
            match clean.as_str() {
                "pass" | "passed" | "passing" => passes.push(count),
                "fail" | "failed" | "failing" | "failures" => fails.push(count),
                "tests" | "test" => continue,
                _ => {}
            }
        }
        last = clean.parse().ok();
    }
    (passes, fails)
}

/// Programs that only look at or move files, whatever their arguments are called.
const PLAIN: &[&str] = &[
    "cat",
    "ls",
    "grep",
    "rg",
    "echo",
    "mkdir",
    "rm",
    "git",
    "cp",
    "mv",
    "touch",
    "find",
    "sed",
    "head",
    "tail",
    "which",
    "cd",
    "awk",
    "wc",
    "test",
    "[",
    "printf",
    "type",
    "dir",
    "get-content",
    "curl",
    "gh",
    "sleep",
    "open",
];

/// Which checks a command runs, and the paths it limits them to.
pub fn checks_of(command: &str) -> (Vec<Check>, Vec<String>) {
    let (mut checks, mut scope) = (Vec::new(), Vec::new());
    let command = command.replace("&&", "\n").replace("||", "\n");
    for part in command.split(['\n', ';', '|']) {
        let words: Vec<String> = part
            .split_whitespace()
            .map(|word| word.trim_matches(['"', '\'', '`', '(', ')']).to_lowercase())
            .skip_while(|word| word.contains('=') || ["env", "time", "sudo", "npx", "bunx"].contains(&word.as_str()))
            .collect();
        let Some(program) = words.first() else { continue };
        if PLAIN.contains(&program.as_str()) {
            continue;
        }
        let has = |names: &[&str]| words.iter().any(|word| names.contains(&word.as_str()));
        let starts = |name: &str| words.iter().any(|word| word.starts_with(name));
        let cargo = program == "cargo";
        let found = if has(&["typecheck", "type-check", "check-types", "tsc", "tsgo", "mypy", "pyright", "vue-tsc"])
            || (cargo && has(&["check"]))
        {
            Check::Types
        } else if has(&["lint", "eslint", "oxlint", "clippy", "ruff", "golangci-lint", "stylelint", "biome"])
            || starts("lint:")
            || (has(&["prettier", "fmt", "format"]) && has(&["--check"]))
        {
            Check::Lint
        } else if has(&[
            "test", "tests", "vitest", "jest", "pytest", "nextest", "mocha", "rspec", "phpunit", "ctest", "ava",
        ]) || starts("test:")
        {
            Check::Tests
        } else if has(&["build", "compile", "webpack", "assemble"]) || starts("build:") {
            Check::Build
        } else {
            continue;
        };
        if !checks.contains(&found) {
            checks.push(found);
        }
        scope.extend(
            part.split_whitespace()
                .skip(1)
                .map(|word| word.trim_matches(['"', '\'', '`']))
                .filter(|word| !word.starts_with('-') && !word.contains("..."))
                .filter(|word| word.contains('/') && !word.starts_with('@') && !word.contains(".."))
                .map(|word| word.trim_start_matches("./").trim_end_matches('/').to_owned()),
        );
    }
    (checks, scope)
}

fn implied(command: &str) -> Vec<Check> {
    let command = command.to_lowercase();
    let compiles = [
        "cargo test",
        "cargo nextest",
        "cargo clippy",
        "cargo check",
        "cargo build",
        "cargo run",
        "go test",
        "go build",
        "go vet",
        "dotnet test",
        "dotnet build",
        "swift test",
        "swift build",
    ];
    if compiles.iter().any(|run| command.contains(run)) { vec![Check::Types, Check::Build] } else { Vec::new() }
}

/// Files whose change cannot break a test, a type check or a build.
pub fn is_prose(path: &str) -> bool {
    let path = path.to_lowercase();
    [".md", ".mdx", ".txt", ".rst", ".adoc"].iter().any(|end| path.ends_with(end))
        || ["license", "changelog"]
            .iter()
            .any(|name| path.rsplit('/').next().is_some_and(|last| last.starts_with(name)))
}

pub fn is_test(path: &str) -> bool {
    let path = path.to_lowercase();
    path.split(['/', '.', '_', '-']).any(|part| ["test", "tests", "spec", "specs", "__tests__", "e2e"].contains(&part))
}

/// Whether a file named in a sentence is this path: the whole of it, or its last parts.
pub fn same_file(named: &str, path: &str) -> bool {
    let (named, path) = (named.to_lowercase(), path.to_lowercase());
    let ends =
        |long: &str, short: &str| long.strip_suffix(short).is_some_and(|rest| rest.is_empty() || rest.ends_with('/'));
    ends(&path, &named) || ends(&named, &path)
}
