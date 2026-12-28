//! Test runs that the session's own tool calls show.

use serde_json::Value;

use crate::model::{Message, MessageBody, Millis, Part, ToolKind, ToolPart, ToolState};

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub command: String,
    pub passed: Option<bool>,
    /// Passed and failed, as counted by the output.
    pub counts: Option<(u32, u32)>,
    pub at: Millis,
    /// The session changed files after this run began.
    pub stale: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Tested {
    /// No session is open, so there was nothing to look through.
    #[default]
    NoSession,
    /// `whole` is false when older messages of the session are not loaded.
    None {
        whole: bool,
    },
    Runs(Vec<Run>),
}

const RUNNERS: [&str; 24] = [
    "bun test",
    "bun run test",
    "npm test",
    "npm run test",
    "npm t",
    "pnpm test",
    "pnpm run test",
    "yarn test",
    "yarn run test",
    "npx vitest",
    "npx jest",
    "npx playwright test",
    "vitest",
    "jest",
    "deno test",
    "cargo test",
    "cargo nextest",
    "go test",
    "pytest",
    "python -m pytest",
    "uv run pytest",
    "dotnet test",
    "mvn test",
    "make test",
];

/// The part of a command line that runs tests, and what the exit code of the whole line says of it.
fn test_command(command: &str) -> Option<Found> {
    let line = command.replace("2>&1", "");
    line.split(['\n', ';', '|', '&']).find_map(|part| {
        // `CI=1 bun test > log` runs the same thing as `bun test`.
        let words = part.split_whitespace().skip_while(|word| word.contains('=') && !word.starts_with('-'));
        let bare = words.take_while(|word| !word.contains('>')).collect::<Vec<_>>().join(" ");
        let runs = |runner: &str| {
            bare.strip_prefix(runner).is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', ':']))
        };
        if !RUNNERS.iter().any(|runner| runs(runner)) {
            return None;
        }
        let start = part.as_ptr() as usize - line.as_ptr() as usize;
        let (before, after) = (line[..start].trim(), line[start + part.len()..].trim());
        Some(Found {
            command: bare,
            success_counts: !after.replace("&&", "").contains(['|', ';', '\n', '&']),
            failure_counts: before.is_empty() && after.is_empty(),
        })
    })
}

struct Found {
    command: String,
    /// `bun test | tail` succeeds when `tail` does, so its exit code says nothing about the tests.
    success_counts: bool,
    failure_counts: bool,
}

impl Found {
    fn passed(&self, exit: Option<bool>, counts: Option<&(u32, u32)>) -> Option<bool> {
        if counts.is_some_and(|(_, failed)| *failed > 0) {
            return Some(false);
        }
        match exit? {
            true => self.success_counts.then_some(true),
            false => (self.failure_counts || counts.is_some()).then_some(false),
        }
    }
}

/// How many tests passed and failed, from the usual ways to print it.
fn counts(output: &str) -> Option<(u32, u32)> {
    let (mut passed, mut failed): (Option<u32>, Option<u32>) = (None, None);
    for line in output.lines() {
        let words: Vec<&str> =
            line.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).collect();
        for pair in words.windows(2) {
            let Ok(number) = pair[0].parse::<u32>() else { continue };
            // `cargo test` prints one such line for each binary.
            match pair[1] {
                "pass" | "passed" | "passing" => passed = Some(passed.unwrap_or(0) + number),
                "fail" | "failed" | "failing" => failed = Some(failed.unwrap_or(0) + number),
                _ => {}
            }
        }
        // Vitest and Jest print files and tests; the tests line is the one that counts.
        if words.first() == Some(&"Tests") && passed.is_some() {
            let of = |wanted: &str| words.windows(2).find(|pair| pair[1] == wanted)?[0].parse::<u32>().ok();
            return Some((of("passed").unwrap_or(0), of("failed").unwrap_or(0)));
        }
    }
    Some((passed.or(failed.map(|_| 0))?, failed.unwrap_or(0)))
}

fn of_tool(tool: &ToolPart) -> Option<Run> {
    if !matches!(ToolKind::of(&tool.name), ToolKind::Shell | ToolKind::Verify) || tool.state.is_live() {
        return None;
    }
    let command = tool.state.input()?.get("command").and_then(Value::as_str)?;
    let found = test_command(command)?;
    let metadata = tool.state.metadata();
    let get = |key: &str| metadata.and_then(|metadata| metadata.get(key));
    let exit = ["exitCode", "exit"].iter().find_map(|key| get(key)?.as_f64());
    let ended = match (&tool.state, exit, get("status").and_then(Value::as_str)) {
        (_, Some(exit), _) => Some(exit == 0.0),
        (_, _, Some("passed")) => Some(true),
        (ToolState::Error { .. }, ..) | (_, _, Some("failed")) => Some(false),
        _ => None,
    };
    let counts = counts(&tool.state.text());
    let at = tool.time.ran.unwrap_or(tool.time.created);
    Some(Run { passed: found.passed(ended, counts.as_ref()), command: found.command, counts, at, stale: false })
}

/// The last run of each test command up to a moment, oldest first.
pub fn tested<'a>(messages: impl Iterator<Item = &'a Message>, until: Millis, whole: bool) -> Tested {
    let mut runs: Vec<Run> = Vec::new();
    let mut edited: Millis = f64::NEG_INFINITY;
    for message in messages {
        match &message.body {
            MessageBody::Assistant(assistant) => {
                for part in &assistant.content {
                    let Part::Tool(tool) = part else { continue };
                    let done = tool.time.completed.unwrap_or(tool.time.created);
                    if done > until {
                        continue;
                    }
                    if ToolKind::of(&tool.name) == ToolKind::Edit && matches!(tool.state, ToolState::Completed { .. }) {
                        edited = edited.max(done);
                    }
                    runs.extend(of_tool(tool));
                }
            }
            MessageBody::Shell { command, exit, output, .. } if message.time.created <= until => {
                let Some(found) = test_command(command) else { continue };
                let counts = output.as_ref().and_then(|output| counts(&output.output));
                let at = message.time.created;
                let passed = found.passed(exit.map(|exit| exit == 0.0), counts.as_ref());
                runs.push(Run { command: found.command, passed, counts, at, stale: false });
            }
            _ => {}
        }
    }
    runs.sort_by(|a, b| a.at.total_cmp(&b.at));
    let last: Vec<Run> = runs
        .iter()
        .enumerate()
        .filter(|(ix, run)| !runs[ix + 1..].iter().any(|later| later.command == run.command))
        .map(|(_, run)| Run { stale: edited > run.at, ..run.clone() })
        .collect();
    if last.is_empty() { Tested::None { whole } } else { Tested::Runs(last) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_commands_that_run_tests_count() {
        let bare = |command: &str| test_command(command).map(|found| found.command);
        assert_eq!(bare("cd app && CI=1 bun test src/auth 2>&1 | tail").as_deref(), Some("bun test src/auth"));
        assert_eq!(bare("git commit -m \"cargo test\""), None);
        assert_eq!(bare("npm run test:unit > log.txt").as_deref(), Some("npm run test:unit"));
        assert_eq!(bare("jester"), None);
    }

    #[test]
    fn an_exit_code_only_counts_when_it_is_the_tests_own() {
        let passed = |command: &str, exit, counts| test_command(command).unwrap().passed(Some(exit), counts);
        assert_eq!(passed("cd a && cargo test", true, None), Some(true));
        assert_eq!(passed("cargo test | tail", true, None), None);
        assert_eq!(passed("cargo test | tail", true, Some(&(3, 1))), Some(false));
        assert_eq!(passed("cargo build && cargo test", false, None), None);
        assert_eq!(passed("cargo test", false, None), Some(false));
    }

    #[test]
    fn counts_the_usual_outputs() {
        assert_eq!(counts("21 pass\n0 fail\nRan 21 tests"), Some((21, 0)));
        assert_eq!(
            counts("test result: ok. 3 passed; 0 failed; 1 ignored\ntest result: FAILED. 4 passed; 2 failed;"),
            Some((7, 2))
        );
        assert_eq!(counts(" Test Files  2 passed (2)\n      Tests  9 passed (9)\n"), Some((9, 0)));
        assert_eq!(counts("nothing here"), None);
    }

    #[test]
    fn reads_the_demo_session() {
        let seed = crate::demo::seed(1_780_000_000_000.0);
        let messages = || seed.messages.iter().flat_map(|(_, messages)| messages);
        let Tested::Runs(runs) = tested(messages(), f64::MAX, true) else { panic!("no runs") };
        let first = runs.iter().find(|run| run.command == "bun test src/auth/session.test.ts").unwrap();
        assert_eq!((first.passed, first.counts), (Some(true), Some((4, 0))));
        assert_eq!(tested(messages(), 0.0, false), Tested::None { whole: false });
    }
}
