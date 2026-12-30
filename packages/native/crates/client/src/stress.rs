//! Made-up sessions of any size, for timings, screenshots and tests.
//!
//! The same size and time always give the same data. The open tree has
//! `agents` sessions, the lead included, some of them working for each other.

use std::fmt::Write;

use serde_json::{Value, json};

use crate::demo::{self, Beat, Builder, Rng, Seed, StepEnd};
use crate::events::Event;
use crate::model::*;
use crate::store::Store;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    /// Sessions in the open tree, the lead included. At least one.
    pub agents: usize,
    /// Messages in each agent's transcript before the live stream starts.
    pub messages: usize,
    /// Other top-level sessions.
    pub sessions: usize,
    /// Files in the code graph.
    pub files: usize,
}

impl Size {
    pub const SMALL: Self = Self { agents: 4, messages: 24, sessions: 20, files: 300 };
    /// About 5000 messages in all.
    pub const LARGE: Self = Self { agents: 24, messages: 209, sessions: 1_000, files: 20_000 };
    pub const HUGE: Self = Self { agents: 64, messages: 300, sessions: 5_000, files: 100_000 };

    pub fn named(name: &str) -> Option<Self> {
        match name {
            "small" => Some(Self::SMALL),
            "large" => Some(Self::LARGE),
            "huge" => Some(Self::HUGE),
            _ => None,
        }
    }

    fn agents(self) -> usize {
        self.agents.max(1)
    }

    /// Assistant messages each agent streams live.
    fn steps(self) -> usize {
        (self.messages / 10).clamp(2, 30)
    }
}

const PROJECTS: [(&str, &str); 3] = [
    ("proj_harbor", r"C:\work\harbor"),
    ("proj_tidepool", r"C:\work\tidepool"),
    ("proj_ledgerline", r"C:\work\ledgerline"),
];
const ROLES: [&str; 6] = ["coder", "scout", "coder", "reviewer", "writer", "coder"];
const MINUTE: f64 = 60_000.0;
/// Messages from one prompt to the next: the prompt, the steps and the end.
const ROUND: usize = 12;
const PACKAGES: [&str; 10] =
    ["core", "server", "web", "schema", "worker", "mobile", "billing", "search", "client", "tools"];
const FOLDERS: [&str; 12] =
    ["auth", "berths", "bookings", "payments", "users", "routes", "store", "queue", "charts", "forms", "mail", "cache"];
const STEMS: [&str; 16] = [
    "session",
    "router",
    "invoice",
    "handler",
    "calendar",
    "worker",
    "permission",
    "layout",
    "parser",
    "snapshot",
    "adapter",
    "registry",
    "schedule",
    "currency",
    "webhook",
    "audit",
];
const WORDS: [&str; 48] = [
    "the", "session", "cookie", "is", "read", "in", "one", "place", "before", "route", "and", "handler", "returns",
    "early", "when", "token", "has", "expired", "so", "test", "covers", "both", "paths", "now", "with", "a", "smaller",
    "query", "that", "keeps", "order", "stable", "after", "retry", "each", "booking", "holds", "its", "own", "price",
    "until", "payment", "clears", "or", "timer", "ends", "this", "change",
];

/// The state when the live stream starts. Pass the same `now` to [`events`].
pub fn seed(size: Size, now: Millis) -> Seed {
    let mut rng = Rng(0x51_7cc1_b727);
    let mut sessions: Vec<_> = (0..size.agents()).map(|agent| agent_session(&mut rng, agent, size, now)).collect();
    let messages = (0..size.agents()).map(|agent| (session_id(agent), transcript(&mut rng, agent, size, now)));
    let messages = messages.collect();
    sessions.extend((0..size.sessions).map(|ix| other_session(&mut rng, ix, now)));
    let (files, nodes, edges) = graph(&mut rng, size.files);
    let diffs = files.iter().step_by(37).take((size.files / 100).clamp(1, 400));
    let diffs = diffs.map(|file| diff(&mut rng, &file.path)).collect();
    Seed { sessions, messages, active: session_id(0), files, nodes, edges, diffs, ..demo::seed(now) }
}

/// Every agent of [`seed`] working at once, and a few new ones that start and finish on the way.
/// Oldest first. Nothing is left running at the end.
pub fn events(size: Size, now: Millis) -> Vec<Event> {
    script(size, now).into_iter().map(|beat| beat.event).collect()
}

/// [`events`] with the time between them, for watching them live.
pub fn script(size: Size, now: Millis) -> Vec<Beat> {
    let mut rng = Rng(0x2f_ea9b_853c);
    let mut builder = Builder::new(now, "evt_stress".to_owned());
    for agent in 0..size.agents() {
        let at = rng.below(4_000) as u64;
        live(&mut builder, &mut rng, agent, size, at);
    }
    for extra in 0..size.agents().div_ceil(4) {
        let agent = size.agents() + extra;
        let at = 2_000 + rng.below(20_000) as u64;
        let info = agent_session(&mut rng, agent, size, now);
        let mut data = json!(info);
        data["sessionID"] = data["id"].take();
        builder.push(at, "session.created", data);
        live(&mut builder, &mut rng, agent, size, at + 200);
    }
    builder.finish()
}

/// A store holding [`seed`], every transcript open.
pub fn store(seed: &Seed) -> Store {
    let mut store = Store::default();
    store.set_sessions(seed.sessions.clone());
    for (session, messages) in &seed.messages {
        store.set_messages(session, messages.clone(), None);
    }
    store.projects = seed.projects.clone();
    store.agents = seed.agents.clone();
    store.models = seed.models.clone();
    store.providers = seed.providers.clone();
    store.commands = seed.commands.clone();
    store.limits = Some(seed.limits.clone());
    store
}

/// Applies events in order and opens the transcript of each new session, as the app does.
/// Returns how many events changed nothing.
pub fn play(store: &mut Store, events: &[Event]) -> usize {
    let mut ignored = 0;
    for event in events {
        ignored += usize::from(store.apply(event).is_empty());
        if event.kind == "session.created"
            && let Some(id) = event.str("sessionID")
        {
            store.set_messages(&id.into(), Vec::new(), None);
        }
    }
    ignored
}

pub fn session_id(agent: usize) -> Id {
    format!("ses_stress_{agent:04}").into()
}

/// Where a file of the graph lives. Tools in the transcripts name the same files.
pub fn path(ix: usize) -> String {
    let package = PACKAGES[ix % PACKAGES.len()];
    let folder = FOLDERS[ix / PACKAGES.len() % FOLDERS.len()];
    let rest = ix / (PACKAGES.len() * FOLDERS.len());
    let stem = STEMS[rest % STEMS.len()];
    let extension = ["ts", "ts", "tsx", "rs", "css"][ix % 5];
    match rest / STEMS.len() {
        0 => format!("packages/{package}/src/{folder}/{stem}.{extension}"),
        nested => format!("packages/{package}/src/{folder}/part-{nested}/{stem}.{extension}"),
    }
}

fn role(agent: usize) -> &'static str {
    if agent == 0 { "orchestrator" } else { ROLES[agent % ROLES.len()] }
}

/// Every fourth agent works for another subagent, the rest for the lead.
fn parent(agent: usize) -> Option<usize> {
    match agent {
        0 => None,
        agent if agent > 4 && agent.is_multiple_of(4) => Some(agent / 2),
        _ => Some(0),
    }
}

fn agent_session(rng: &mut Rng, agent: usize, size: Size, now: Millis) -> SessionInfo {
    let new = agent >= size.agents();
    let age = if new { 0.0 } else { (size.messages * 9 + 60 - agent.min(59)) as f64 * 1_000.0 };
    let title = if agent == 0 { "Stress: rebuild the booking flow".to_owned() } else { title(rng) };
    let id = session_id(agent);
    let (project, directory) = PROJECTS[0];
    let info = demo::sess(
        &id,
        parent(agent).map(session_id).as_deref(),
        project,
        directory,
        &title,
        now - age,
        now - age / 9.0,
    );
    if new {
        let agent = role(agent);
        return demo::with_meta(info, agent, demo::model_for_agent(agent), 0.0, Tokens::default(), None);
    }
    let used = tokens(rng, 400_000);
    let cost = rng.below(400) as f64 / 100.0;
    let role = role(agent);
    demo::with_meta(info, role, demo::model_for_agent(role), cost, used, Some(Outcome::Succeeded))
}

fn other_session(rng: &mut Rng, ix: usize, now: Millis) -> SessionInfo {
    let created = now - (ix + 1) as f64 * 47.0 * MINUTE - rng.below(40) as f64 * MINUTE;
    let updated = created + rng.below(300) as f64 * 1_000.0;
    let (project, directory) = PROJECTS[rng.below(PROJECTS.len())];
    let info = demo::sess(&format!("ses_root_{ix:06}"), None, project, directory, &title(rng), created, updated);
    let outcome = [Outcome::Succeeded, Outcome::Succeeded, Outcome::Failed, Outcome::Interrupted][rng.below(4)];
    let (cost, used) = (rng.below(300) as f64 / 100.0, tokens(rng, 200_000));
    demo::with_meta(info, "coder", demo::model_for_agent("coder"), cost, used, Some(outcome))
}

fn transcript(rng: &mut Rng, agent: usize, size: Size, now: Millis) -> Vec<Message> {
    let start = now - (size.messages * 9) as f64 * 1_000.0;
    (0..size.messages).map(|ix| message(rng, agent, ix, size, start + ix as f64 * 9_000.0)).collect()
}

fn message(rng: &mut Rng, agent: usize, ix: usize, size: Size, at: Millis) -> Message {
    let id = format!("msg_seed_{agent:04}_{ix:06}");
    if ix.is_multiple_of(ROUND) {
        let words = 12 + rng.below(40);
        return demo::user_msg(&id, at, &prose(rng, words));
    }
    if ix % ROUND == ROUND - 1 {
        return demo::idle_msg(&id, at, Outcome::Succeeded);
    }
    let mut content = Vec::new();
    if rng.below(3) > 0 {
        let words = 20 + rng.below(80);
        content.push(demo::reasoning_part(&prose(rng, words), at, at + 900.0));
    }
    if rng.below(2) == 0 {
        content.push(demo::text_part(&answer(rng)));
    }
    for call in 0..1 + rng.below(3) {
        let started = at + 1_000.0 + call as f64 * 1_500.0;
        let (name, input, output, metadata) = tool(rng, size.files);
        let id = format!("call_{id}_{call}");
        content.push(Part::Tool(demo::completed_tool(&id, name, started, started + 1_200.0, input, &output, metadata)));
    }
    let role = role(agent);
    let message = demo::assistant_msg(&id, at, role, demo::model_for_agent(role), content);
    demo::finish_msg(message, at + 7_000.0, "tool-calls", rng.below(20) as f64 / 100.0, tokens(rng, 90_000))
}

/// One agent's prompts and steps from `at` on.
fn live(builder: &mut Builder, rng: &mut Rng, agent: usize, size: Size, mut at: u64) {
    let session = session_id(agent);
    let (steps, model) = (size.steps(), demo::model_for_agent(role(agent)));
    let (mut cost, mut left, mut round) = (0.0, steps, 0);
    while left > 0 {
        let inbox = format!("msg_prompt_{agent:04}_{round}");
        let kind = if agent == 0 { "user" } else { "synthetic" };
        let words = 15 + rng.below(30);
        let payload = json!({ "text": prose(rng, words), "description": "Message from another agent" });
        builder.push(
            at,
            "session.inbox.enqueued",
            json!({ "sessionID": session, "inboxID": inbox, "item": { "type": kind, "payload": payload, "delivery": "steer" } }),
        );
        demo::execution(builder, at + 20, &session, "session.execution.started");
        builder.push(at + 40, "session.inbox.delivered", json!({ "sessionID": session, "inboxID": inbox }));
        at += 300;
        for _ in 0..left.min(ROUND - 2) {
            let message = format!("msg_step_{agent:04}_{:04}", steps - left);
            demo::step_started(builder, at, &session, &message, role(agent), &model);
            at = live_step(builder, rng, &session, &message, size.files, at);
            cost += 0.02;
            demo::usage(builder, at + 20, &session, cost, tokens(rng, 300_000));
            at += 300;
            left -= 1;
        }
        let end = match rng.below(12) {
            0 => "session.execution.failed",
            1 => "session.execution.interrupted",
            _ => "session.execution.succeeded",
        };
        demo::execution(builder, at, &session, end);
        at += 400;
        round += 1;
    }
}

fn live_step(builder: &mut Builder, rng: &mut Rng, session: &str, message: &str, files: usize, mut at: u64) -> u64 {
    let words = 20 + rng.below(80);
    at = demo::reasoning_stream(builder, at + 200, session, message, 0, &prose(rng, words));
    if rng.below(3) > 0 {
        at = demo::text_stream(builder, at + 30, session, message, 0, &answer(rng));
    }
    let mut edited = Vec::new();
    for call in 0..1 + rng.below(3) {
        let (name, input, output, metadata) = tool(rng, files);
        let id = format!("call_{message}_{call}");
        // Long enough for the input to finish streaming first.
        let duration = 400 + 3 * input.to_string().len() as u64 + rng.below(3_000) as u64;
        let asks = name == "shell" && rng.below(3) == 0;
        if asks {
            let command = input["command"].clone();
            builder.push(
                at + duration - 200,
                "permission.asked",
                json!({
                    "id": format!("per_{id}"), "sessionID": session, "action": "shell.execute",
                    "resources": [command], "metadata": input, "message": "Run this command?",
                }),
            );
        }
        if let ("edit", Some(path)) = (name, input["path"].as_str()) {
            edited.push(path.to_owned());
        }
        let failed = rng.below(15) == 0;
        let spec = if failed {
            let error = json!({ "type": "tool", "message": "The command ended with code 1." });
            demo::bad_tool(name, input, &output, metadata, duration + 600, error)
        } else {
            demo::ok_tool(name, input, &output, metadata, duration + 600)
        };
        let end = demo::tool_run(builder, at + 50, session, message, &id, &spec);
        if asks {
            builder.push(
                at + duration,
                "permission.replied",
                json!({ "sessionID": session, "requestID": format!("per_{id}"), "reply": "once" }),
            );
        }
        at = end;
    }
    demo::step_streamed(builder, at + 20, session, message);
    let files: Vec<_> = edited.iter().map(String::as_str).collect();
    let end = StepEnd { finish: "tool-calls", cost: 0.02, tokens: tokens(rng, 90_000), files: &files };
    demo::step_ended(builder, at + 40, session, message, &end);
    at + 40
}

/// A tool call's name, input, output and metadata.
fn tool(rng: &mut Rng, files: usize) -> (&'static str, Value, String, Value) {
    let path = path(rng.below(files.max(1)));
    match rng.below(10) {
        0..4 => {
            let lines = 10 + rng.below(90);
            let output = code(rng, lines);
            ("read", json!({ "path": path }), output, json!({ "path": path, "lines": lines }))
        }
        4 | 5 => {
            let hits = 3 + rng.below(30);
            let output = (0..hits).map(|_| {
                let (path, line) = (self::path(rng.below(files.max(1))), rng.below(400));
                format!("{path}:{line}: {}\n", prose(rng, 8))
            });
            let output = output.collect();
            ("grep", json!({ "pattern": WORDS[rng.below(WORDS.len())] }), output, json!({ "matches": hits }))
        }
        6 | 7 => {
            let diff = diff(rng, &path);
            let input = json!({ "newText": code(rng, 4), "oldText": code(rng, 2), "path": path });
            let metadata = json!({
                "path": path, "diff": diff.patch, "additions": diff.additions, "deletions": diff.deletions,
            });
            ("edit", input, format!("Edited {path}."), metadata)
        }
        8 => {
            // Now and then a command prints far more than anyone reads.
            let lines = if rng.below(12) == 0 { 2_000 } else { 20 + rng.below(80) };
            let mut output = String::new();
            for line in 0..lines {
                let _ = writeln!(output, "ok {line} {} ({}ms)", self::path(rng.below(files.max(1))), rng.below(90));
            }
            let metadata = json!({ "exit": 0, "output": output });
            ("shell", json!({ "command": format!("bun test {path}") }), output, metadata)
        }
        _ => {
            let output = prose(rng, 60);
            ("verify", json!({ "scope": path }), output, json!({ "status": "passed", "checks": rng.below(40) }))
        }
    }
}

fn graph(rng: &mut Rng, count: usize) -> (Vec<GraphFile>, Vec<GraphNode>, Vec<GraphEdge>) {
    let mut files = Vec::with_capacity(count);
    let mut nodes: Vec<GraphNode> = Vec::with_capacity(count * 2);
    for ix in 0..count {
        let path = path(ix);
        let id = format!("gf_{ix:06}");
        let base = demo::pascal(STEMS[ix % STEMS.len()]);
        for part in 0..1 + rng.below(3) {
            let kind = ["function", "class", "type", "endpoint"][rng.below(4)];
            let name = format!("{base}{ix}Part{part}");
            let start_line = 1 + part as u32 * 30;
            nodes.push(GraphNode {
                id: format!("gn_{ix:06}_{part}"),
                file: id.clone(),
                kind: kind.to_owned(),
                signature: Some(format!("export {kind} {name}")),
                name,
                start_line,
                end_line: start_line + 4 + rng.below(24) as u32,
                in_degree: None,
            });
        }
        let language = match path.rsplit('.').next() {
            Some("rs") => "rust",
            Some("css") => "css",
            _ => "typescript",
        };
        files.push(GraphFile { id, path, language: language.to_owned(), size: Some((300 + rng.below(30_000)) as f64) });
    }
    let mut in_degree = vec![0_u32; nodes.len()];
    let mut edges = Vec::with_capacity(nodes.len() * 2);
    for from in 0..nodes.len() {
        for _ in 0..rng.below(4) {
            let to = match rng.below(10) {
                // A few files are used from everywhere, most only from close by.
                0 | 1 => rng.below(nodes.len().min(60)),
                2 => rng.below(nodes.len()),
                _ => (from + 1 + rng.below(40)) % nodes.len(),
            };
            if to == from {
                continue;
            }
            in_degree[to] += 1;
            edges.push(GraphEdge {
                id: format!("ge_{:07}", edges.len()),
                from: nodes[from].id.clone(),
                to: nodes[to].id.clone(),
                kind: ["calls", "calls", "imports", "references"][rng.below(4)].to_owned(),
            });
        }
    }
    for (node, degree) in nodes.iter_mut().zip(in_degree) {
        node.in_degree = Some(f64::from(degree));
    }
    (files, nodes, edges)
}

fn diff(rng: &mut Rng, path: &str) -> FileDiff {
    let mut patch = format!("--- a/{path}\n+++ b/{path}\n");
    let (mut additions, mut deletions, mut old, mut new) = (0, 0, 1, 1);
    for _ in 0..1 + rng.below(4) {
        let (removed, added) = (rng.below(6), 1 + rng.below(12));
        old += rng.below(40);
        new += 10;
        let _ = writeln!(patch, "@@ -{old},{} +{new},{} @@", removed + 2, added + 2);
        let _ = writeln!(patch, " {}", line(rng));
        for _ in 0..removed {
            let _ = writeln!(patch, "-{}", line(rng));
        }
        for _ in 0..added {
            let _ = writeln!(patch, "+{}", line(rng));
        }
        let _ = writeln!(patch, " {}", line(rng));
        old += removed + 2;
        new += added + 2;
        deletions += removed as u32;
        additions += added as u32;
    }
    FileDiff { file: path.to_owned(), patch, additions, deletions, status: "modified".to_owned() }
}

fn tokens(rng: &mut Rng, most: usize) -> Tokens {
    let input = (1_000 + rng.below(most)) as f64;
    demo::tokens(
        input,
        rng.below(6_000) as f64,
        rng.below(9_000) as f64,
        (input / 2.0).floor(),
        rng.below(4_000) as f64,
    )
}

fn title(rng: &mut Rng) -> String {
    let verb = ["Add", "Fix", "Review", "Trace", "Rewrite", "Test", "Measure", "Remove"][rng.below(8)];
    let (stem, folder) = (STEMS[rng.below(STEMS.len())], FOLDERS[rng.below(FOLDERS.len())]);
    format!("{verb} the {stem} code in {folder}")
}

fn prose(rng: &mut Rng, words: usize) -> String {
    let mut text = String::with_capacity(words * 6);
    for word in 0..words {
        if word > 0 {
            text.push(' ');
        }
        text.push_str(WORDS[rng.below(WORDS.len())]);
    }
    text.push('.');
    text
}

/// Markdown with the parts that cost most to lay out: a list, a table or a code block.
fn answer(rng: &mut Rng) -> String {
    let words = 25 + rng.below(70);
    let mut text = prose(rng, words);
    match rng.below(4) {
        0 => {
            text.push_str("\n\n## What changed\n\n");
            for _ in 0..2 + rng.below(6) {
                let _ = writeln!(text, "- **{}** {}", STEMS[rng.below(STEMS.len())], prose(rng, 9));
            }
        }
        1 => {
            text.push_str("\n\n| File | Lines |\n| --- | --- |\n");
            for _ in 0..2 + rng.below(5) {
                let _ = writeln!(text, "| `{}` | {} |", path(rng.below(400)), rng.below(300));
            }
        }
        2 => {
            let lines = 3 + rng.below(14);
            let _ = write!(text, "\n\n```ts\n{}```\n", code(rng, lines));
        }
        _ => {}
    }
    text
}

fn code(rng: &mut Rng, lines: usize) -> String {
    let mut text = String::with_capacity(lines * 48);
    for _ in 0..lines {
        text.push_str(&line(rng));
        text.push('\n');
    }
    text
}

fn line(rng: &mut Rng) -> String {
    let indent = "  ".repeat(rng.below(4));
    let (a, b) = (STEMS[rng.below(STEMS.len())], WORDS[rng.below(WORDS.len())]);
    match rng.below(4) {
        0 => format!("{indent}const {a}{} = await {b}({});", rng.below(90), rng.below(900)),
        1 => format!("{indent}if ({a}.{b} === undefined) return;"),
        2 => format!("{indent}return {{ {a}, {b}: \"{}\" }};", prose(rng, 3)),
        _ => format!("{indent}// {}", prose(rng, 7)),
    }
}
