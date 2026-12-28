//! What the tool calls of a session show: checks that ran, files that changed, places looked at.

use serde_json::Value;

use crate::model::*;
use crate::store::Transcript;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Tests,
    Build,
    Types,
    Lint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    /// It ran, but its result cannot be read from the output.
    Unclear,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub passed: u32,
    pub failed: u32,
    pub skipped: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// None when a script such as `check` or `ci` may run anything.
    pub check: Option<Check>,
    /// What a pass proves besides `check`: a Rust test run also builds.
    pub proves: &'static [Check],
    pub command: String,
    /// Only some files or some tests were asked for.
    pub narrow: bool,
    pub outcome: Outcome,
    pub counts: Option<Counts>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    Same,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub sign: Sign,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileChange {
    Created,
    Changed,
    Removed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub path: String,
    pub change: FileChange,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Run(Run),
    Edit(Edit),
    /// An edit the tool refused.
    EditFailed(String),
    Read(String),
    Search {
        pattern: String,
        found: String,
    },
    Shell {
        command: String,
        done: bool,
    },
    /// The values a failing test run says it wanted.
    Expected(Vec<String>),
    /// Something ran whose effect the transcript does not show.
    Hidden,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub session: Id,
    pub message: Id,
    pub call: String,
    pub at: Millis,
    pub action: Action,
}

/// Text the assistant said, with the number of own steps that came before it.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub message: Id,
    pub part: usize,
    pub at: Millis,
    pub text: String,
    pub done: bool,
    pub before: usize,
}

/// Everything a transcript shows up to a moment, in order.
pub fn collect(session: &Id, transcript: &Transcript, until: Option<Millis>) -> (Vec<Step>, Vec<Said>) {
    let past = |at: Millis| until.is_none_or(|until| at <= until);
    let (mut steps, mut said): (Vec<Step>, Vec<Said>) = (Vec::new(), Vec::new());
    let mut clock: Millis = 0.0;
    for message in transcript.messages.iter().filter(|message| past(message.time.created)) {
        let mut push = |clock: Millis, call: &str, actions: Vec<Action>| {
            steps.extend(actions.into_iter().map(|action| Step {
                session: session.clone(),
                message: message.id.clone(),
                call: call.to_owned(),
                at: clock,
                action,
            }));
            steps.len()
        };
        clock = clock.max(message.time.created);
        match &message.body {
            MessageBody::Shell { command, exit, output, .. } if exit.is_some() => {
                clock = clock.max(message.time.completed.unwrap_or(clock));
                let output = output.as_ref().map(|known| known.output.as_str()).unwrap_or_default();
                push(clock, "", shell(command, output, exit.map(|code| code as i64)));
            }
            MessageBody::Synthetic { text, .. } => {
                if let Some((command, output, exit)) = background(text) {
                    push(clock, "", shell(&command, &output, exit));
                }
            }
            MessageBody::Assistant(assistant) => {
                let last = assistant.content.len().saturating_sub(1);
                let mut before = push(clock, "", Vec::new());
                for (ix, part) in assistant.content.iter().enumerate() {
                    match part {
                        Part::Text { text } => {
                            let ended = message.time.completed.or(message.time.streamed);
                            let at = if ix == last { clock.max(ended.unwrap_or(clock)) } else { clock };
                            if past(at) {
                                let done = ix < last || ended.is_some();
                                let text = text.clone();
                                said.push(Said { message: message.id.clone(), part: ix, at, text, done, before });
                            }
                        }
                        Part::Tool(tool) => {
                            let at = tool.time.completed.unwrap_or(tool.time.created);
                            if tool.state.is_live() || !past(at) {
                                continue;
                            }
                            clock = clock.max(at);
                            before = push(clock, &tool.id, actions(tool));
                        }
                        Part::Reasoning { .. } | Part::Unknown => {}
                    }
                }
            }
            _ => {}
        }
    }
    (steps, said)
}

fn field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| value.get(key)?.as_str())
}

fn actions(tool: &ToolPart) -> Vec<Action> {
    let empty = Value::Null;
    let input = tool.state.input().unwrap_or(&empty);
    let metadata = tool.state.metadata().unwrap_or(&empty);
    let failed = matches!(tool.state, ToolState::Error { .. });
    let path = field(input, &["path", "filePath", "file_path", "file"]).map(str::to_owned);
    if let Some(check) = verifier(&tool.name) {
        return vec![verified(check, input, metadata, &tool.state.text(), failed)];
    }
    match ToolKind::of(&tool.name) {
        ToolKind::Edit if failed => path.map(Action::EditFailed).into_iter().collect(),
        ToolKind::Edit => edits(input, metadata).into_iter().map(Action::Edit).collect(),
        ToolKind::Shell if tool.name == "execute" => vec![Action::Hidden],
        ToolKind::Shell => {
            let Some(command) = field(input, &["command"]) else { return vec![Action::Hidden] };
            let exit = ["exit", "exitCode"].iter().find_map(|key| metadata.get(key)?.as_i64());
            shell(command, &tool.state.text(), exit)
        }
        ToolKind::Read if !failed => vec![path.map_or(Action::Hidden, Action::Read)],
        ToolKind::Search if !failed => {
            let pattern = field(input, &["pattern", "query", "symbol", "name"]).unwrap_or_default().to_owned();
            vec![Action::Search { pattern, found: tool.state.text() }]
        }
        ToolKind::Read | ToolKind::Search => Vec::new(),
        ToolKind::Verify | ToolKind::Web | ToolKind::Other | ToolKind::Agent => vec![Action::Hidden],
    }
}

/// The server's own check tools, with or without their `banyan_` prefix.
fn verifier(name: &str) -> Option<Option<Check>> {
    match name.strip_prefix("banyan_").unwrap_or(name) {
        "test" => Some(Some(Check::Tests)),
        "typecheck" => Some(Some(Check::Types)),
        "lint" => Some(Some(Check::Lint)),
        "compile" => Some(Some(Check::Build)),
        "verify" => Some(None),
        _ => None,
    }
}

fn verified(check: Option<Check>, input: &Value, metadata: &Value, text: &str, failed: bool) -> Action {
    let body = serde_json::from_str::<Value>(text).unwrap_or_default();
    let command = field(input, &["command"]).or_else(|| field(&body, &["command"]));
    let known = command.and_then(|command| recognise(command).into_iter().next());
    let status = field(metadata, &["status"]).or_else(|| field(&body, &["status"]));
    let outcome = match status {
        Some("passed") if !failed => Outcome::Passed,
        Some("failed") => Outcome::Failed,
        _ => Outcome::Unclear,
    };
    let number = |key: &str| {
        let summary = metadata.get("summary").or_else(|| body.get("summary"))?;
        summary.get(key)?.as_u64().map(|count| count as u32)
    };
    let counts = number("passed").map(|passed| Counts {
        passed,
        failed: number("failed").unwrap_or_default(),
        skipped: number("skipped").unwrap_or_default(),
    });
    let check = check.or_else(|| known.as_ref().and_then(|known| known.check));
    let target = field(input, &["path", "filePath"]);
    let name = match check {
        Some(Check::Tests) => "test",
        Some(Check::Types) => "typecheck",
        Some(Check::Lint) => "lint",
        Some(Check::Build) => "compile",
        None => "verify",
    };
    let command =
        command.map_or_else(|| format!("{name} {}", target.unwrap_or_default()).trim_end().to_owned(), str::to_owned);
    Action::Run(Run {
        check,
        proves: known.as_ref().map_or(&[], |known| known.proves),
        narrow: known.map_or(target.is_some_and(|path| !matches!(path, "." | "./" | "")), |known| known.narrow),
        command,
        outcome,
        counts: counts.or_else(|| count(text)),
    })
}

/// `<shell state="completed" command="...">output</shell>`, how a background command reports back.
fn background(text: &str) -> Option<(String, String, Option<i64>)> {
    let from = text.find("<shell ")?;
    let (head, rest) = text[from..].split_once(">\n")?;
    let command = head.split_once("command=\"")?.1.strip_suffix('"')?;
    let output = rest.rsplit_once("\n</shell>")?.0;
    if !head.contains("state=\"completed\"") || output.ends_with("Timed out before completion") {
        return Some((command.to_owned(), output.to_owned(), None));
    }
    let code = output.rsplit_once("Exited with code ").and_then(|(_, code)| code.trim().parse().ok());
    Some((command.to_owned(), output.to_owned(), Some(code.unwrap_or(0))))
}

struct Known {
    check: Option<Check>,
    proves: &'static [Check],
    narrow: bool,
    /// Nothing after it can hide its exit code.
    last: bool,
    /// Cut short by `head` or `tail`, which only shortens the output.
    trimmed: bool,
}

fn shell(command: &str, output: &str, exit: Option<i64>) -> Vec<Action> {
    let mut actions = vec![Action::Shell { command: command.to_owned(), done: exit == Some(0) }];
    let known = recognise(command);
    let several = known.len() > 1;
    let counts = count(output);
    let quiet = matches!(output.trim(), "" | "(no output)");
    let complains = output.contains("error TS") || output.contains("error[E") || output.contains("\nFAIL");
    for run in known {
        let counts = counts.filter(|_| run.check == Some(Check::Tests));
        let outcome = match (counts, exit) {
            (Some(counts), _) if counts.failed > 0 => Outcome::Failed,
            (_, Some(0)) if run.last => Outcome::Passed,
            (Some(counts), Some(0)) if counts.passed > 0 => Outcome::Passed,
            (_, Some(0)) if run.trimmed && quiet && !several => Outcome::Passed,
            (_, Some(0)) if complains && !several => Outcome::Failed,
            (Some(counts), Some(_)) if several && counts.passed > 0 => Outcome::Passed,
            (_, Some(code)) if code != 0 && !several => Outcome::Failed,
            _ => Outcome::Unclear,
        };
        actions.push(Action::Run(Run {
            check: run.check,
            proves: run.proves,
            command: command.to_owned(),
            narrow: run.narrow,
            outcome,
            counts,
        }));
        let wanted = if outcome == Outcome::Failed { super::cuts::wanted(output) } else { Vec::new() };
        if !wanted.is_empty() {
            actions.push(Action::Expected(wanted));
        }
    }
    actions
}

/// Whether a command line does nothing but run checks.
pub fn is_check(command: &str) -> bool {
    segments(command)
        .iter()
        .all(|(words, _)| classify(words).is_some() || words.first().is_some_and(|word| word == "cd"))
}

/// The checks a command line runs, in order.
fn recognise(command: &str) -> Vec<Known> {
    let segments = segments(command);
    let mut found = Vec::new();
    for (ix, (words, end)) in segments.iter().enumerate() {
        let Some((checks, proves, narrow)) = classify(words) else { continue };
        let hidden = |end: &str| matches!(end, "|" | "||" | ";");
        let last = !hidden(end) && segments[ix + 1..].iter().all(|(_, end)| !hidden(end));
        let trimmed = end == "|"
            && segments[ix + 1..]
                .iter()
                .all(|(words, _)| matches!(words.first().map(String::as_str), Some("head" | "tail" | "cat")));
        if checks.is_empty() {
            found.push(Known { check: None, proves, narrow, last, trimmed });
        }
        found.extend(checks.into_iter().map(|check| Known { check: Some(check), proves, narrow, last, trimmed }));
    }
    found
}

/// Splits a command line at `&&`, `||`, `|`, `;` and newlines outside quotes, keeping what ended each part.
pub fn segments(command: &str) -> Vec<(Vec<String>, String)> {
    let mut parts: Vec<(Vec<String>, String)> = Vec::new();
    let (mut words, mut word): (Vec<String>, String) = (Vec::new(), String::new());
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(open) = quote {
            if c == open {
                quote = None
            } else {
                word.push(c)
            }
            continue;
        }
        let end = match c {
            '\'' | '"' => {
                quote = Some(c);
                continue;
            }
            '&' if chars.peek() == Some(&'&') => "&&",
            '|' if chars.peek() == Some(&'|') => "||",
            '|' => "|",
            ';' | '\n' => ";",
            c if c.is_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                continue;
            }
            c => {
                word.push(c);
                continue;
            }
        };
        if end.len() == 2 {
            chars.next();
        }
        if !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        if !words.is_empty() {
            parts.push((std::mem::take(&mut words), end.to_owned()));
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    if !words.is_empty() {
        parts.push((words, String::new()));
    }
    parts
}

const RUST: &[Check] = &[Check::Build, Check::Types];

type Classified = (Vec<Check>, &'static [Check], bool);

/// Which checks one simple command runs. No checks but `Some` means a script that may run any.
fn classify(words: &[String]) -> Option<Classified> {
    let mut words: Vec<&str> = words.iter().map(String::as_str).collect();
    if words.iter().any(|word| matches!(*word, "--help" | "--version" | "--watch" | "--list")) {
        return None;
    }
    words.retain(|word| !word.starts_with("2>") && !word.starts_with(">") && *word != "&");
    loop {
        let first = *words.first()?;
        let assigns =
            first.split_once('=').is_some_and(|(name, _)| name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        let skip = match first {
            _ if assigns => 1,
            "time" | "sudo" | "env" | "npx" | "bunx" | "exec" | "command" | "nice" | "xvfb-run" => 1,
            "timeout" => 2,
            "uv" | "poetry" | "pipenv" | "rye" if words.get(1) == Some(&"run") => 2,
            "python" | "python3" | "py" if words.get(1) == Some(&"-m") => 2,
            "pnpm" | "yarn" | "npm" | "bun" if matches!(words.get(1), Some(&("exec" | "dlx" | "x"))) => 2,
            _ => break,
        };
        words.drain(..skip.min(words.len()));
    }
    let tool = words[0].rsplit(['/', '\\']).next()?.trim_end_matches(".exe").trim_end_matches(".cmd").to_owned();
    let rest = &words[1..];
    let plain: Vec<&str> =
        rest.iter().copied().filter(|word| !word.starts_with('-') && !word.starts_with('+')).collect();
    let verb = plain.first().copied().unwrap_or_default();
    let aimed = |from: usize| {
        let filter =
            rest.iter().any(|word| matches!(*word, "-t" | "-k" | "-run" | "--grep" | "-g" | "--testNamePattern"));
        filter || plain.iter().skip(from).any(|word| !matches!(*word, "." | "./..." | "--"))
    };
    let one = |check: Check, narrow: bool| Some((vec![check], &[] as &'static [Check], narrow));
    match tool.as_str() {
        "cargo" => {
            let part = rest.iter().any(|word| matches!(*word, "-p" | "--package" | "--test")) || plain.len() > 1;
            match verb {
                "test" | "nextest" | "t" => Some((vec![Check::Tests], RUST, part)),
                "build" | "b" => Some((vec![Check::Build], RUST, part)),
                "check" | "c" => Some((vec![Check::Types], RUST, part)),
                "clippy" => Some((vec![Check::Lint], RUST, part)),
                _ => None,
            }
        }
        "go" => match verb {
            "test" => Some((vec![Check::Tests], RUST, aimed(1))),
            "build" => Some((vec![Check::Build], RUST, aimed(1))),
            "vet" => one(Check::Lint, aimed(1)),
            _ => None,
        },
        "bun" | "npm" | "pnpm" | "yarn" | "deno" => package_script(&tool, rest),
        "turbo" | "nx" | "lerna" => {
            let names = plain.iter().filter(|word| **word != "run").copied();
            let checks: Vec<Check> = names.filter_map(script).flatten().collect();
            (!checks.is_empty()).then_some((checks, &[], rest.iter().any(|word| word.starts_with("--filter"))))
        }
        "make" | "just" | "task" | "mise" => match verb {
            "" if tool == "make" => one(Check::Build, false),
            verb => script(verb).map(|check| (check.into_iter().collect(), &[] as &'static [Check], false)),
        },
        "vitest" | "jest" | "ava" | "mocha" | "pytest" | "py.test" | "rspec" | "phpunit" | "ctest" | "tox" | "nox"
        | "unittest" => one(Check::Tests, aimed(usize::from(matches!(verb, "run" | "discover")))),
        "playwright" | "cypress" if matches!(verb, "test" | "run") => one(Check::Tests, aimed(1)),
        "dotnet" | "mvn" | "gradle" | "gradlew" | "swift" | "mix" | "flutter" | "zig" | "sbt" => match verb {
            "test" | "verify" => one(Check::Tests, aimed(1)),
            "build" | "compile" | "package" | "assemble" => one(Check::Build, false),
            _ => None,
        },
        "tsc" | "vue-tsc" | "tsgo" | "mypy" | "pyright" | "svelte-check" => one(Check::Types, false),
        "eslint" | "oxlint" | "flake8" | "pylint" | "golangci-lint" | "stylelint" | "xo" => one(Check::Lint, false),
        "biome" if matches!(verb, "check" | "lint" | "ci") => one(Check::Lint, false),
        "ruff" if verb == "check" => one(Check::Lint, false),
        "vite" | "next" | "webpack" | "rollup" | "esbuild" | "tsup" | "astro" | "nuxt" | "ng"
            if verb == "build" || matches!(tool.as_str(), "webpack" | "rollup" | "esbuild" | "tsup") =>
        {
            one(Check::Build, false)
        }
        "pre-commit" | "lefthook" => Some((Vec::new(), &[], false)),
        _ => None,
    }
}

fn package_script(tool: &str, rest: &[&str]) -> Option<Classified> {
    let mut words = rest.iter().copied();
    let (mut name, mut filtered, mut ran) = ("", false, false);
    while let Some(word) = words.next() {
        match word {
            "--filter" | "-F" | "--cwd" | "-C" | "--prefix" | "--workspace" | "-w" => {
                filtered = true;
                words.next();
            }
            "workspace" => {
                filtered = true;
                words.next();
            }
            "run" | "run-script" => ran = true,
            word if word.starts_with('-') => filtered |= word.starts_with("--filter") || word.starts_with("--cwd"),
            word => {
                name = word;
                break;
            }
        }
    }
    if name.is_empty() || (!ran && matches!(name, "add" | "install" | "i" | "remove" | "why" | "publish" | "create")) {
        return None;
    }
    let more: Vec<&str> = words.collect();
    let aimed = filtered || more.iter().any(|word| !word.starts_with('-') || matches!(*word, "-t" | "--grep"));
    // Without `run`, bun and yarn also start local binaries such as `yarn eslint .`.
    if !ran && !matches!(name, "test" | "t" | "lint" | "build" | "check") && tool != "deno" {
        let direct: Vec<String> = std::iter::once(name).chain(more.iter().copied()).map(str::to_owned).collect();
        if !matches!(name, "bun" | "npm" | "pnpm" | "yarn")
            && let Some(found) = classify(&direct)
        {
            return Some(found);
        }
    }
    if name.ends_with(".ts") || name.ends_with(".js") {
        return None;
    }
    if tool == "deno" && name == "check" {
        return Some((vec![Check::Types], &[], aimed));
    }
    script(name).map(|check| (check.into_iter().collect(), &[] as &'static [Check], aimed))
}

/// What a script is for, judged by its name. `Some(None)` is a script that may run several checks.
fn script(name: &str) -> Option<Option<Check>> {
    let name = name.to_ascii_lowercase().replace("type-check", "typecheck").replace("check-types", "typecheck");
    let mut words = name.split([':', '-', '_', '.', '/']);
    words.find_map(|word| match word {
        "test" | "tests" | "t" | "spec" | "vitest" | "jest" => Some(Some(Check::Tests)),
        "typecheck" | "types" | "tsc" | "typescript" => Some(Some(Check::Types)),
        "lint" | "eslint" | "clippy" => Some(Some(Check::Lint)),
        "build" | "compile" | "bundle" => Some(Some(Check::Build)),
        "check" | "checks" | "ci" | "verify" | "validate" | "all" | "precommit" | "prepush" => Some(None),
        _ => None,
    })
}

fn plain(line: &str) -> String {
    let (mut out, mut escaped) = (String::with_capacity(line.len()), false);
    for c in line.chars() {
        match c {
            '\u{1b}' => escaped = true,
            c if escaped => escaped = !c.is_ascii_alphabetic(),
            c => out.push(c),
        }
    }
    out
}

/// Totals from the summary lines of bun, vitest, jest, cargo, pytest, mocha and playwright.
fn count(output: &str) -> Option<Counts> {
    let (mut total, mut seen) = (Counts::default(), false);
    for line in output.lines() {
        let line = plain(line);
        let line = line.trim().trim_matches('=').trim();
        let summary = line.starts_with("Tests ") || line.starts_with("Tests:") || line.starts_with("test result:");
        if !summary && !line.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let words: Vec<&str> = line
            .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '|' | '(' | ')'))
            .filter(|word| !word.is_empty())
            .collect();
        if !summary && words.get(1).is_none_or(|word| !is_count_word(word)) {
            continue;
        }
        for pair in words.windows(2) {
            let Ok(number) = pair[0].parse::<u32>() else { continue };
            match pair[1] {
                "pass" | "passed" | "passing" => total.passed += number,
                "fail" | "failed" | "failing" | "error" | "errors" => total.failed += number,
                "skip" | "skipped" | "ignored" | "todo" | "pending" => total.skipped += number,
                _ => continue,
            }
            seen = true;
        }
    }
    seen.then_some(total)
}

fn is_count_word(word: &str) -> bool {
    matches!(
        word,
        "pass"
            | "passed"
            | "passing"
            | "fail"
            | "failed"
            | "failing"
            | "error"
            | "errors"
            | "skip"
            | "skipped"
            | "todo"
            | "pending"
    )
}

fn edits(input: &Value, metadata: &Value) -> Vec<Edit> {
    if let Some(patch) = field(input, &["patchText", "patch"]) {
        return patched(patch);
    }
    let Some(path) = field(input, &["path", "filePath", "file_path", "file"]).map(str::to_owned) else {
        return Vec::new();
    };
    let old = |value: &Value| field(value, &["oldString", "oldText", "old_string"]).map(str::to_owned);
    let new = |value: &Value| field(value, &["newString", "newText", "new_string"]).map(str::to_owned);
    if let Some(list) = input.get("edits").and_then(Value::as_array) {
        let lines =
            list.iter().flat_map(|edit| diff(&old(edit).unwrap_or_default(), &new(edit).unwrap_or_default())).collect();
        return vec![Edit { path, change: FileChange::Changed, lines }];
    }
    if let Some(new) = new(input) {
        let old = old(input).unwrap_or_default();
        return vec![Edit { path, change: FileChange::Changed, lines: diff(&old, &new) }];
    }
    let content = field(input, &["content"]).unwrap_or_default();
    let known = field(metadata, &["diff", "patch"])
        .or_else(|| field(metadata.get("files")?.get(0)?, &["patch", "diff"]))
        .map(unified);
    let existed = metadata.get("existed").and_then(Value::as_bool).unwrap_or(known.is_some());
    let change = if existed { FileChange::Changed } else { FileChange::Created };
    vec![Edit { path, change, lines: known.unwrap_or_else(|| diff("", content)) }]
}

fn unified(patch: &str) -> Vec<Line> {
    patch
        .lines()
        .filter(|line| !["---", "+++", "@@", "diff ", "index "].iter().any(|head| line.starts_with(head)))
        .map(signed)
        .collect()
}

fn signed(line: &str) -> Line {
    let (sign, text) = match line.chars().next() {
        Some('+') => (Sign::Added, &line[1..]),
        Some('-') => (Sign::Removed, &line[1..]),
        Some(' ') => (Sign::Same, &line[1..]),
        _ => (Sign::Same, line),
    };
    Line { sign, text: text.to_owned() }
}

/// The `*** Update File:` format of the patch tool.
fn patched(patch: &str) -> Vec<Edit> {
    let mut edits: Vec<Edit> = Vec::new();
    for line in patch.lines() {
        let head = [
            ("*** Add File: ", FileChange::Created),
            ("*** Update File: ", FileChange::Changed),
            ("*** Delete File: ", FileChange::Removed),
        ];
        if let Some((path, change)) = head.iter().find_map(|(head, change)| Some((line.strip_prefix(head)?, *change))) {
            edits.push(Edit { path: path.trim().to_owned(), change, lines: Vec::new() });
            continue;
        }
        if line.starts_with("***") || line.starts_with("@@") {
            continue;
        }
        if let Some(edit) = edits.last_mut() {
            edit.lines.push(signed(line));
        }
    }
    edits
}

/// A line diff. Large texts only lose their common start and end, which is enough to judge an edit.
pub fn diff(old: &str, new: &str) -> Vec<Line> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let head = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let room = a.len().min(b.len()) - head;
    let tail = a.iter().rev().zip(b.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
    let (x, y) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let line = |sign: Sign| move |text: &&str| Line { sign, text: (*text).to_owned() };
    let mut lines: Vec<Line> = a[..head].iter().map(line(Sign::Same)).collect();
    if x.len() * y.len() > 90_000 {
        lines.extend(x.iter().map(line(Sign::Removed)));
        lines.extend(y.iter().map(line(Sign::Added)));
    } else {
        let width = y.len() + 1;
        let mut common = vec![0_u32; (x.len() + 1) * width];
        for i in (0..x.len()).rev() {
            for j in (0..y.len()).rev() {
                common[i * width + j] = if x[i] == y[j] {
                    common[(i + 1) * width + j + 1] + 1
                } else {
                    common[(i + 1) * width + j].max(common[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < x.len() || j < y.len() {
            let (sign, text) = if i < x.len() && j < y.len() && x[i] == y[j] {
                (Sign::Same, x[i])
            } else if j == y.len() || (i < x.len() && common[(i + 1) * width + j] >= common[i * width + j + 1]) {
                (Sign::Removed, x[i])
            } else {
                (Sign::Added, y[j])
            };
            i += usize::from(sign != Sign::Added);
            j += usize::from(sign != Sign::Removed);
            lines.push(Line { sign, text: text.to_owned() });
        }
    }
    lines.extend(a[a.len() - tail..].iter().map(line(Sign::Same)));
    lines
}

/// Prose and pictures do not change what a check would say.
pub fn is_code(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_ascii_lowercase();
    !["md", "mdx", "txt", "rst", "adoc", "png", "jpg", "jpeg", "gif", "svg", "ico", "webp"]
        .iter()
        .any(|kind| name.rsplit_once('.').is_some_and(|(_, found)| found == *kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checks(command: &str) -> Vec<Option<Check>> {
        recognise(command).into_iter().map(|run| run.check).collect()
    }

    fn outcome(command: &str, output: &str, exit: i64) -> Vec<Outcome> {
        let runs = shell(command, output, Some(exit)).into_iter();
        runs.filter_map(|action| if let Action::Run(run) = action { Some(run.outcome) } else { None }).collect()
    }

    #[test]
    fn check_commands_are_known_across_tools() {
        use Check::*;
        for (command, check) in [
            ("bun test", Tests),
            ("bun run test:unit", Tests),
            ("npm t", Tests),
            ("npm run test -- --run", Tests),
            ("pnpm --filter web test", Tests),
            ("pnpm -r run typecheck", Types),
            ("yarn workspace app lint", Lint),
            ("yarn eslint .", Lint),
            ("npx vitest run src/a.test.ts", Tests),
            ("bunx tsc --noEmit", Types),
            ("CI=1 pnpm exec playwright test", Tests),
            ("cargo +nightly test -p core", Tests),
            ("cargo clippy --workspace -- -D warnings", Lint),
            ("cargo check", Types),
            ("python -m pytest -x tests", Tests),
            ("uv run pytest", Tests),
            ("go test ./...", Tests),
            ("go build ./...", Build),
            ("make", Build),
            ("make test", Tests),
            ("bunx biome check src", Lint),
            ("cd web && timeout 60 npm run build", Build),
            ("./gradlew test", Tests),
        ] {
            assert_eq!(checks(command), [Some(check)], "{command}");
        }
        assert_eq!(checks("bun run lint && bun test"), [Some(Lint), Some(Tests)]);
        assert_eq!(checks("turbo run build test"), [Some(Build), Some(Tests)]);
        assert_eq!(checks("bun run check"), [None]);
    }

    #[test]
    fn other_commands_are_not_checks() {
        for command in [
            "git commit -m 'make tests pass'",
            "cat test/a.test.ts",
            "echo cargo test",
            "bun add vitest",
            "npm install",
            "cargo run",
            "cargo test --help",
            "grep -rn test src",
            "bun scripts/test-data.ts",
            "vitest --watch",
            "docker build .",
        ] {
            assert!(checks(command).is_empty(), "{command}");
        }
    }

    #[test]
    fn results_come_from_counts_first_and_a_hidden_exit_code_proves_nothing() {
        assert_eq!(outcome("bun test", "9 pass\n0 fail", 0), [Outcome::Passed]);
        assert_eq!(outcome("bun test | tail -5", "7 pass\n1 fail", 0), [Outcome::Failed]);
        assert_eq!(outcome("bun test || true", "crashed", 0), [Outcome::Unclear]);
        assert_eq!(outcome("bun test; echo done", "done", 0), [Outcome::Unclear]);
        assert_eq!(outcome("tsc --noEmit | head -20", "", 0), [Outcome::Passed]);
        assert_eq!(outcome("tsc --noEmit | head -20", "a.ts(1,2): error TS2322: no", 0), [Outcome::Failed]);
        assert_eq!(outcome("tsc | grep src", "", 0), [Outcome::Unclear]);
        assert_eq!(outcome("bun run lint && bun test", "3 problems", 1), [Outcome::Unclear, Outcome::Unclear]);
        assert_eq!(outcome("bun run lint && bun test", "7 pass\n1 fail", 1), [Outcome::Unclear, Outcome::Failed]);
        assert_eq!(outcome("cargo build", "", 101), [Outcome::Failed]);
    }

    #[test]
    fn counts_are_read_from_every_runner() {
        let of = |text: &str| count(text).map(|counts| (counts.passed, counts.failed, counts.skipped));
        assert_eq!(of("9 pass\n0 fail\nRan 9 tests in 1.42s"), Some((9, 0, 0)));
        assert_eq!(of("\u{1b}[32m Tests \u{1b}[0m 2 failed | 34 passed (36)"), Some((34, 2, 0)));
        assert_eq!(of("Test Suites: 1 failed\nTests:       1 failed, 14 passed, 15 total"), Some((14, 1, 0)));
        assert_eq!(
            of(
                "test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured\ntest result: ok. 3 passed; 0 failed; 0 ignored"
            ),
            Some((15, 0, 1))
        );
        assert_eq!(of("===== 3 failed, 12 passed in 1.20s ====="), Some((12, 3, 0)));
        assert_eq!(of("  12 passing (40ms)\n  1 failing"), Some((12, 1, 0)));
        assert_eq!(of("the first 3 passed me by\nAll good"), None);
    }

    #[test]
    fn a_background_command_reports_back() {
        let text = "<shell id=\"x\" state=\"completed\" command=\"bun test\">\n1 fail\n\nExited with code 1\n</shell>";
        assert_eq!(background(text).map(|(command, _, exit)| (command, exit)), Some(("bun test".into(), Some(1))));
        assert_eq!(background("Run bun test"), None);
    }

    #[test]
    fn a_diff_keeps_what_did_not_change() {
        let signs: String = diff("a\nb\nc\nd", "a\nc\nx\nd")
            .iter()
            .map(|line| match line.sign {
                Sign::Same => ' ',
                Sign::Added => '+',
                Sign::Removed => '-',
            })
            .collect();
        assert_eq!(signs, " - + ");
    }
}
