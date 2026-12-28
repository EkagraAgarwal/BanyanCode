//! What the agent did in a round, read from the transcript: its reply, its commands and its edits.

use serde_json::Value;

use super::Check;
use crate::{Id, Message, MessageBody, Millis, Part, Store, ToolKind, ToolPart, ToolState};

/// Output kept to show the agent and the user why a check failed.
const TAIL: usize = 1_200;

/// The answer to one prompt.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Round {
    pub reply: String,
    pub commands: Vec<Ran>,
    /// Files that differ from how they were when the step began, as far as the edit tools show.
    pub changed: Vec<String>,
    /// Any edit at all in this round.
    pub edited: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ran {
    pub command: String,
    /// None when the tool did not say, for example for a command sent to the background.
    pub passed: Option<bool>,
    pub output: String,
    /// Files edited after it ran, so its result is about older code.
    pub stale: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Fail,
    /// It could not be checked here, and the run goes on without it.
    Skipped,
    /// It could not be checked, and the user has to say what to do.
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub outcome: Outcome,
    pub text: String,
    /// Output that shows why, for the agent and for the panel.
    pub detail: String,
}

impl Verdict {
    pub fn new(outcome: Outcome, text: impl Into<String>) -> Self {
        Self { outcome, text: text.into(), detail: String::new() }
    }

    pub fn detail(mut self, detail: &str) -> Self {
        self.detail = tail(detail);
        self
    }
}

pub fn tail(text: &str) -> String {
    let text = text.trim();
    let count = text.chars().count();
    if count <= TAIL {
        return text.to_owned();
    }
    let cut: String = text.chars().skip(count - TAIL).collect();
    cut.split_once('\n').map_or(cut.clone(), |(_, rest)| rest.to_owned())
}

/// The session and every agent working for it.
pub fn family(store: &Store, session: &str) -> Vec<Id> {
    let mut family: Vec<Id> = store.session(session).map(|known| known.info.id.clone()).into_iter().collect();
    let mut ix = 0;
    while ix < family.len() {
        let children: Vec<Id> = store.children(&family[ix]).iter().map(|child| child.info.id.clone()).collect();
        family.extend(children.into_iter().filter(|child| !family.contains(child)).collect::<Vec<_>>());
        ix += 1;
    }
    family
}

fn tools(messages: &[Message]) -> impl Iterator<Item = &ToolPart> {
    messages
        .iter()
        .filter_map(|message| match &message.body {
            MessageBody::Assistant(assistant) => Some(&assistant.content),
            _ => None,
        })
        .flatten()
        .filter_map(|part| match part {
            Part::Tool(tool) => Some(tool),
            _ => None,
        })
}

fn after<'a>(messages: &'a [Message], prompt: Option<&str>) -> &'a [Message] {
    let at = prompt.and_then(|prompt| messages.iter().position(|message| *message.id == *prompt));
    &messages[at.map_or(0, |at| at + 1)..]
}

/// Reads the round that `prompt` began. `step` is the first prompt of the same step.
pub fn round(store: &Store, session: &str, prompt: &str, step: &str, folder: &str) -> Round {
    let Some(transcript) = store.transcript(session) else { return Round::default() };
    let all = &transcript.messages;
    let mine = after(all, Some(prompt));
    let begun = |id: &str| transcript.get(id).map_or(f64::MAX, |message| message.time.created);
    let children: Vec<&Message> = family(store, session)
        .iter()
        .skip(1)
        .filter_map(|id| store.transcript(id))
        .flat_map(|child| &child.messages)
        .filter(|message| message.time.created >= begun(step))
        .collect();
    let mut calls: Vec<(&ToolPart, bool)> = tools(after(all, Some(step))).map(|tool| (tool, false)).collect();
    let round_start = begun(prompt);
    calls.extend(children.iter().flat_map(|message| tools(std::slice::from_ref(message))).map(|tool| (tool, true)));
    calls.sort_by(|a, b| at(a.0).total_cmp(&at(b.0)));
    let own: Vec<&str> = tools(mine).map(|tool| tool.id.as_str()).collect();

    let mut edits: Vec<Edit> = Vec::new();
    let mut round = Round::default();
    for (tool, child) in calls {
        let recent = if child { at(tool) >= round_start } else { own.contains(&tool.id.as_str()) };
        let made = changes(tool, folder);
        if !made.is_empty() {
            for edit in &made {
                if recent {
                    round.edited = true;
                }
                for ran in round.commands.iter_mut().filter(|ran| !ran.stale.contains(&edit.path)) {
                    ran.stale.push(edit.path.clone());
                }
            }
            edits.extend(made);
        }
        if recent && let Some(ran) = command(tool) {
            round.commands.push(ran);
        }
    }
    round.changed = net(&edits);
    round.reply = mine
        .iter()
        .filter_map(|message| match &message.body {
            MessageBody::Assistant(assistant) => Some(&assistant.content),
            _ => None,
        })
        .flatten()
        .filter_map(|part| match part {
            Part::Text { text } => Some(text.trim()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    round
}

fn at(tool: &ToolPart) -> Millis {
    tool.time.ran.unwrap_or(tool.time.created)
}

fn command(tool: &ToolPart) -> Option<Ran> {
    if ToolKind::of(&tool.name) != ToolKind::Shell {
        return None;
    }
    let command = tool.state.input()?.get("command")?.as_str()?.to_owned();
    let metadata = tool.state.metadata();
    let field = |key: &str| metadata.and_then(|metadata| metadata.get(key));
    let exit = field("exit").or_else(|| field("exitCode")).and_then(Value::as_f64);
    let broken = field("timeout").and_then(Value::as_bool).unwrap_or(false) || field("signal").is_some();
    let passed = match (&tool.state, exit) {
        _ if broken => Some(false),
        (ToolState::Error { .. }, _) => Some(false),
        (ToolState::Completed { .. }, Some(exit)) => Some(exit == 0.0),
        _ => None,
    };
    let mut output = tool.state.text();
    if output.trim().is_empty()
        && let ToolState::Error { error, .. } = &tool.state
    {
        output = error.message.clone();
    }
    Some(Ran { command, passed, output: tail(&output), stale: Vec::new() })
}

struct Edit {
    path: String,
    /// The text before and after, when the tool says both.
    swap: Option<(String, String)>,
}

fn changes(tool: &ToolPart, folder: &str) -> Vec<Edit> {
    let done = matches!(tool.state, ToolState::Completed { .. });
    let Some(input) = tool.state.input().filter(|_| done && ToolKind::of(&tool.name) == ToolKind::Edit) else {
        return Vec::new();
    };
    let text = |keys: &[&str]| keys.iter().find_map(|key| input.get(key)).and_then(Value::as_str);
    if let Some(patch) = text(&["patchText", "patch"]) {
        return patch
            .lines()
            .filter_map(|line| {
                ["*** Update File: ", "*** Add File: ", "*** Delete File: ", "*** Move to: "]
                    .iter()
                    .find_map(|mark| line.strip_prefix(mark))
            })
            .map(|path| Edit { path: tidy(path, folder), swap: None })
            .collect();
    }
    let Some(path) = text(&["path", "filePath", "file_path"]) else { return Vec::new() };
    let swap = text(&["oldString", "oldText"]).zip(text(&["newString", "newText"]));
    vec![Edit { path: tidy(path, folder), swap: swap.map(|(old, new)| (old.to_owned(), new.to_owned())) }]
}

/// Files whose edits do not undo each other.
fn net(edits: &[Edit]) -> Vec<String> {
    let mut files: Vec<(&str, Vec<Option<&(String, String)>>)> = Vec::new();
    for edit in edits {
        let ix = files.iter().position(|(path, _)| *path == edit.path).unwrap_or_else(|| {
            files.push((&edit.path, Vec::new()));
            files.len() - 1
        });
        let stack = &mut files[ix].1;
        let undoes = matches!((stack.last(), &edit.swap),
            (Some(Some((old, new))), Some((from, to))) if old == to && new == from);
        if undoes {
            stack.pop();
        } else {
            stack.push(edit.swap.as_ref());
        }
    }
    files.into_iter().filter(|(_, stack)| !stack.is_empty()).map(|(path, _)| path.to_owned()).collect()
}

/// A path with forward slashes, relative to the project folder when it is inside.
pub fn tidy(path: &str, folder: &str) -> String {
    let path = path.trim().trim_matches(['`', '"']).replace('\\', "/");
    let folder = folder.replace('\\', "/");
    let folder = folder.trim_end_matches('/');
    let inside = path
        .get(..folder.len())
        .filter(|start| !folder.is_empty() && start.eq_ignore_ascii_case(folder))
        .and_then(|_| path[folder.len()..].strip_prefix('/'));
    inside.unwrap_or(&path).trim_start_matches("./").trim_end_matches('/').to_owned()
}

fn within(path: &str, folder: &str) -> bool {
    folder.is_empty()
        || folder == "."
        || path == folder
        || path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

/// How a command the agent ran relates to the one asked for.
enum Match {
    No,
    Proof,
    /// Something behind it decides the exit code.
    Hidden,
}

fn matches(ran: &str, wanted: &str) -> Match {
    let squeeze = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let (ran, wanted) = (squeeze(ran), squeeze(wanted));
    let Some(at) = ran.find(&wanted).filter(|_| !wanted.is_empty()) else { return Match::No };
    let edge = |c: Option<char>| c.is_none_or(|c| c.is_whitespace() || ";&|()'\"".contains(c));
    let rest = &ran[at + wanted.len()..];
    if !edge(ran[..at].chars().next_back()) || !edge(rest.chars().next()) {
        return Match::No;
    }
    let hides = rest.contains('|') || rest.contains(';') || rest.contains('\n') || rest.trim_end().ends_with('&');
    if hides { Match::Hidden } else { Match::Proof }
}

/// Judges the checks the transcript can answer. None for those that need the service or the user.
pub fn judge(check: &Check, round: &Round, folder: &str) -> Option<Verdict> {
    let pass = |text: String| Verdict::new(Outcome::Pass, text);
    let fail = |text: String| Verdict::new(Outcome::Fail, text);
    let has = |text: &str| round.reply.to_lowercase().contains(&text.trim().to_lowercase());
    Some(match check {
        Check::ReplyHas { text } if has(text) => pass(format!("The reply contains \"{text}\".")),
        Check::ReplyHas { text } => fail(format!("The reply does not contain \"{text}\".")).detail(&round.reply),
        Check::ReplyLacks { text } if has(text) => fail(format!("The reply contains \"{text}\".")),
        Check::ReplyLacks { text } => pass(format!("The reply does not contain \"{text}\".")),
        Check::CommandPasses { command } => ran(command, round, true),
        Check::CommandFails { command } => ran(command, round, false),
        Check::OnlyUnder { folder: allowed } => {
            let area = tidy(allowed, folder);
            let outside: Vec<&str> =
                round.changed.iter().map(String::as_str).filter(|path| !within(path, &area)).collect();
            match outside.as_slice() {
                [] => pass(format!("No edits outside {area}.")),
                files => fail(format!("Edited outside {area}: {}. Put that back.", list(files))),
            }
        }
        Check::Untouched { path } => {
            let path = tidy(path, folder);
            if round.changed.iter().any(|changed| within(changed, &path)) {
                fail(format!(
                    "{path} was changed in this step. Put it back exactly as it was and fix the code instead."
                ))
            } else {
                pass(format!("{path} was not changed."))
            }
        }
        Check::Typecheck | Check::Tests { .. } | Check::Lint | Check::AskMe { .. } => return None,
    })
}

fn ran(command: &str, round: &Round, want: bool) -> Verdict {
    let known = round.commands.iter().rev().find_map(|ran| match matches(&ran.command, command) {
        Match::No => None,
        found => Some((ran, found)),
    });
    let fail = |text: String| Verdict::new(Outcome::Fail, text);
    let Some((last, how)) = known else {
        return fail(format!("The agent did not run `{command}` in this step."));
    };
    if matches!(how, Match::Hidden) {
        return fail(format!("`{}` hides the result of `{command}`. Run it on its own.", last.command));
    }
    match last.passed {
        None => fail(format!("`{command}` did not report a result. Run it on its own and wait for it.")),
        Some(true) if !want => fail(format!("`{command}` passed, and it should fail here.")).detail(&last.output),
        Some(false) if want => fail(format!("`{command}` failed.")).detail(&last.output),
        Some(_) if !last.stale.is_empty() => {
            let files: Vec<&str> = last.stale.iter().map(String::as_str).collect();
            fail(format!("`{command}` ran before the last edits to {}. Run it again.", list(&files)))
        }
        Some(true) => Verdict::new(Outcome::Pass, format!("{command} passed.")),
        Some(false) => Verdict::new(Outcome::Pass, format!("{command} failed, as it should.")).detail(&last.output),
    }
}

fn list(files: &[&str]) -> String {
    match files {
        [first, second, third, rest @ ..] if !rest.is_empty() => {
            format!("{first}, {second}, {third} and {} more", rest.len())
        }
        files => files.join(", "),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::busy;
    use crate::demo::HARBOR_DIR as HARBOR;

    fn tool(id: &str, name: &str, input: Value, exit: Option<i32>, at: f64) -> ToolPart {
        ToolPart {
            id: id.into(),
            name: name.into(),
            state: ToolState::Completed {
                input,
                content: Vec::new(),
                metadata: exit.map_or(Value::Null, |exit| json!({ "exit": exit })),
            },
            time: crate::PartTime { created: at, ran: Some(at), completed: Some(at) },
        }
    }

    fn message(id: &str, at: f64, body: MessageBody) -> Message {
        Message { id: id.into(), time: crate::MessageTime { created: at, ..Default::default() }, body }
    }

    fn user(id: &str, at: f64) -> Message {
        message(id, at, MessageBody::User { text: id.into(), files: Vec::new() })
    }

    fn work(id: &str, at: f64, content: Vec<ToolPart>) -> Message {
        let content = content.into_iter().map(Part::Tool).collect();
        message(id, at, MessageBody::Assistant(crate::Assistant { content, ..Default::default() }))
    }

    fn store(messages: Vec<Message>) -> Store {
        let mut store = Store::default();
        store.put_session(serde_json::from_value(json!({ "id": "s" })).unwrap());
        store.set_messages(&"s".into(), messages, None);
        store
    }

    fn passes(command: &str) -> Check {
        Check::CommandPasses { command: command.into() }
    }

    fn outcome(check: &Check, round: &Round) -> Outcome {
        judge(check, round, "/work").unwrap().outcome
    }

    #[test]
    fn a_result_older_than_the_last_edit_is_no_proof() {
        let edit = || json!({ "path": "/work/src/a.ts", "oldString": "a", "newString": "b" });
        let run = || json!({ "command": "cd /work && bun test" });
        let stale = store(vec![
            user("u", 1.0),
            work("a", 2.0, vec![tool("1", "shell", run(), Some(0), 2.0), tool("2", "edit", edit(), None, 3.0)]),
        ]);
        let round = super::round(&stale, "s", "u", "u", "/work");
        assert_eq!(round.changed, ["src/a.ts"]);
        let verdict = judge(&passes("bun test"), &round, "/work").unwrap();
        assert_eq!(verdict.text, "`bun test` ran before the last edits to src/a.ts. Run it again.");
        let fresh = store(vec![
            user("u", 1.0),
            work("a", 2.0, vec![tool("2", "edit", edit(), None, 2.0), tool("1", "shell", run(), Some(0), 3.0)]),
        ]);
        assert_eq!(outcome(&passes("bun test"), &super::round(&fresh, "s", "u", "u", "/work")), Outcome::Pass);
    }

    #[test]
    fn a_hidden_or_different_command_is_no_proof() {
        for (ran, wanted) in [
            ("bun test | tail -5", Outcome::Fail),
            ("bun test || true", Outcome::Fail),
            ("bun test; echo done", Outcome::Fail),
            ("bun testing", Outcome::Fail),
            ("bun test 2>&1", Outcome::Pass),
            ("bun  test", Outcome::Pass),
        ] {
            let round = Round {
                commands: vec![Ran { command: ran.into(), passed: Some(true), output: String::new(), stale: vec![] }],
                ..Default::default()
            };
            assert_eq!(outcome(&passes("bun test"), &round), wanted, "{ran}");
        }
    }

    #[test]
    fn an_edit_that_was_put_back_is_no_change() {
        let edit = |old: &str, new: &str| json!({ "path": "test/a.test.ts", "oldText": old, "newText": new });
        let known = store(vec![
            user("u1", 1.0),
            work("a", 2.0, vec![tool("1", "edit", edit("1", "2"), None, 2.0)]),
            user("u2", 3.0),
            work("b", 4.0, vec![tool("2", "edit", edit("2", "1"), None, 4.0)]),
        ]);
        let check = Check::Untouched { path: "test/a.test.ts".into() };
        assert_eq!(outcome(&check, &super::round(&known, "s", "u1", "u1", "/work")), Outcome::Pass);
        let first = store(known.transcript("s").unwrap().messages[..2].to_vec());
        assert_eq!(outcome(&check, &super::round(&first, "s", "u1", "u1", "/work")), Outcome::Fail);
        let second = super::round(&known, "s", "u2", "u1", "/work");
        assert!(second.edited && second.changed.is_empty());
    }

    #[test]
    fn patches_and_whole_files_count_as_changes() {
        let known = store(vec![
            user("u", 1.0),
            work(
                "a",
                2.0,
                vec![
                    tool(
                        "1",
                        "patch",
                        json!({ "patchText": "*** Begin Patch\n*** Update File: src/a.ts\n@@\n*** End Patch" }),
                        None,
                        2.0,
                    ),
                    tool("2", "write", json!({ "path": "docs\\b.md", "content": "x" }), None, 3.0),
                ],
            ),
        ]);
        let round = super::round(&known, "s", "u", "u", "/work");
        assert_eq!(round.changed, ["src/a.ts", "docs/b.md"]);
        let verdict = judge(&Check::OnlyUnder { folder: "src".into() }, &round, "/work").unwrap();
        assert_eq!(verdict.text, "Edited outside src: docs/b.md. Put that back.");
        assert_eq!(outcome(&Check::OnlyUnder { folder: ".".into() }, &round), Outcome::Pass);
    }

    #[test]
    fn the_busy_loop_fails_its_check_and_the_reply_is_read() {
        let now = 1_767_225_600_000.0;
        let seed = busy::seed(now);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (session, messages) in seed.messages {
            store.set_messages(&session, messages, None);
        }
        for beat in busy::script(now) {
            store.apply(&beat.event);
        }
        let first = |session: &str| {
            let messages = &store.transcript(session).unwrap().messages;
            messages.iter().find(|m| matches!(m.body, MessageBody::User { .. })).unwrap().id.clone()
        };
        let prompt = first(busy::SEARCH);
        let round = super::round(&store, busy::SEARCH, &prompt, &prompt, HARBOR);
        assert!(!round.commands.is_empty() && !round.reply.is_empty());
        assert!(round.changed.iter().all(|path| !path.contains('\\') && !path.starts_with("C:")));
        let looped = store.sessions.keys().find_map(|id| {
            let round = super::round(&store, id, &first(id), &first(id), HARBOR);
            round.commands.iter().any(|ran| ran.command == busy::LOOP_COMMAND).then_some(round)
        });
        let verdict = judge(&passes(busy::LOOP_COMMAND), &looped.unwrap(), HARBOR).unwrap();
        assert_eq!(verdict.outcome, Outcome::Fail);
        assert!(!verdict.detail.is_empty());
    }
}
