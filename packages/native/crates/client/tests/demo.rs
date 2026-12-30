use std::collections::HashSet;

use banyan_client::demo::{self, Beat, Seed};
use banyan_client::plan::PlanState;
use banyan_client::{FileDiff, MessageBody, Outcome, Part, Store, ToolState};

const NOW: f64 = 1_767_225_600_000.0;

fn seeded_store(seed: &Seed) -> Store {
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

fn snapshot(store: &Store) -> String {
    let sessions: Vec<_> = store.sessions.values().map(|session| (session.info.clone(), session.run)).collect();
    let mut transcripts: Vec<_> = store
        .transcripts
        .iter()
        .map(|(session, transcript)| (session.to_string(), transcript.messages.clone()))
        .collect();
    transcripts.sort_by(|a, b| a.0.cmp(&b.0));
    let mut inbox: Vec<_> = store.inbox.iter().map(|(session, items)| (session.to_string(), items.clone())).collect();
    inbox.sort_by(|a, b| a.0.cmp(&b.0));
    format!("{sessions:?}|{transcripts:?}|{:?}|{:?}|{inbox:?}", store.permissions, store.forms)
}

fn assert_ended_text(store: &Store, beat: &Beat) {
    let session = beat.event.str("sessionID").expect("sessionID");
    let message_id = beat.event.str("assistantMessageID").expect("assistantMessageID");
    let message =
        store.transcript(session).and_then(|transcript| transcript.get(message_id)).expect("assistant message");
    let MessageBody::Assistant(assistant) = &message.body else {
        panic!("expected an assistant message");
    };
    if beat.event.kind == "session.text.ended" {
        let text = beat.event.str("text").expect("text");
        assert!(
            assistant.content.iter().any(|part| matches!(part, Part::Text { text: part_text } if part_text == text)),
            "text.ended does not match the streamed text"
        );
        return;
    }
    let tool_id = beat.event.str("id").expect("tool id");
    let text = beat.event.str("text").expect("tool input text");
    assert!(
        assistant.content.iter().any(|part| matches!(part, Part::Tool(tool) if tool.id == tool_id
            && matches!(&tool.state, ToolState::Streaming { input } if input == text))),
        "tool.input.ended does not match the streamed input"
    );
}

fn apply_beats(store: &mut Store, beats: &[Beat], label: &str) -> u64 {
    let mut total = 0_u64;
    let mut last_created = 0.0_f64;
    for beat in beats {
        total += beat.after;
        assert!(beat.event.created >= last_created, "{label}: events out of order at {}", beat.event.id);
        last_created = beat.event.created;
        let before = snapshot(store);
        let changes = store.apply(&beat.event);
        assert!(!changes.is_empty(), "{label}: store ignored {} ({})", beat.event.kind, beat.event.id);
        // Plans are kept beside the store, by the window that shows them.
        if beat.event.kind == "rpc.banyancode.plan.changed" {
            let state = PlanState::parse(beat.event.data.get("state").expect("plan state"));
            assert!(state.plan.is_some_and(|plan| !plan.sections.is_empty()), "{label}: {} has no plan", beat.event.id);
            continue;
        }
        if snapshot(store) == before {
            // The store replaces the accumulated text with the same full text
            // on these two ended events, so the state is equal by design.
            assert!(
                matches!(beat.event.kind.as_str(), "session.text.ended" | "session.tool.input.ended"),
                "{label}: {} ({}) changed nothing",
                beat.event.kind,
                beat.event.id
            );
            assert_ended_text(store, beat);
        }
    }
    total
}

fn transcript_text(store: &Store, session: &str) -> String {
    let mut text = String::new();
    if let Some(transcript) = store.transcript(session) {
        for message in &transcript.messages {
            if let MessageBody::Assistant(assistant) = &message.body {
                for part in &assistant.content {
                    if let Part::Text { text: part_text } = part {
                        text.push_str(part_text);
                        text.push('\n');
                    }
                }
            }
        }
    }
    text
}

fn assert_message_ids_unique<'a>(transcripts: impl Iterator<Item = &'a [banyan_client::Message]>) {
    let mut seen = HashSet::new();
    for messages in transcripts {
        for message in messages {
            assert!(seen.insert(message.id.to_string()), "duplicate message id {}", message.id);
        }
    }
}

fn hunk_count(part: &str) -> i64 {
    part[1..].split(',').nth(1).and_then(|count| count.parse().ok()).unwrap_or(1)
}

fn assert_patch(diff: &FileDiff) {
    let mut additions = 0_u32;
    let mut deletions = 0_u32;
    let mut old_left = 0_i64;
    let mut new_left = 0_i64;
    let mut in_hunk = false;
    for line in diff.patch.lines() {
        if let Some(rest) = line.strip_prefix("@@ ") {
            assert!(old_left == 0 && new_left == 0, "{}: hunk header inside an unfinished hunk", diff.file);
            let parts: Vec<&str> = rest.split_whitespace().collect();
            assert!(parts.len() >= 2, "{}: malformed hunk header {line}", diff.file);
            old_left = hunk_count(parts[0]);
            new_left = hunk_count(parts[1]);
            in_hunk = true;
            continue;
        }
        if line.starts_with("--- ") || line.starts_with("+++ ") {
            assert!(!in_hunk, "{}: file header inside a hunk", diff.file);
            continue;
        }
        if !in_hunk {
            continue;
        }
        if let Some(rest) = line.strip_prefix('+') {
            let _ = rest;
            additions += 1;
            assert!(new_left > 0, "{}: more new lines than the hunk header allows", diff.file);
            new_left -= 1;
        } else if line.starts_with('-') {
            deletions += 1;
            assert!(old_left > 0, "{}: more old lines than the hunk header allows", diff.file);
            old_left -= 1;
        } else {
            assert!(line.starts_with(' ') || line.is_empty(), "{}: unexpected hunk line {line:?}", diff.file);
            assert!(old_left > 0 && new_left > 0, "{}: context line outside hunk counts", diff.file);
            old_left -= 1;
            new_left -= 1;
        }
    }
    assert!(old_left == 0 && new_left == 0, "{}: hunk ended with lines unaccounted for", diff.file);
    assert_eq!(additions, diff.additions, "{}: addition count", diff.file);
    assert_eq!(deletions, diff.deletions, "{}: deletion count", diff.file);
}

fn created_of(beats: &[Beat], kind: &str) -> f64 {
    beats
        .iter()
        .find(|beat| beat.event.kind == kind)
        .map(|beat| beat.event.created)
        .unwrap_or_else(|| panic!("no {kind} beat"))
}

#[test]
fn seed_contents() {
    let seed = demo::seed(NOW);

    let active = seed.sessions.iter().find(|session| session.id == seed.active).expect("active session");
    assert_eq!(active.title.as_deref(), Some("Add passkey sign-in"));
    assert_eq!(active.project, "proj_harbor");
    assert_eq!(active.location.directory, r"C:\work\harbor");

    let children: Vec<_> =
        seed.sessions.iter().filter(|session| session.parent.as_deref() == Some(seed.active.as_ref())).collect();
    assert_eq!(children.len(), 4);
    let mut titles: Vec<&str> = children.iter().filter_map(|child| child.title.as_deref()).collect();
    titles.sort();
    assert_eq!(
        titles,
        [
            "Client: sign-in sheet with passkey prompt",
            "Find every place that reads the session cookie",
            "Review the passkey change",
            "Server: passkey registration and login routes",
        ]
    );

    let roots: Vec<_> = seed.sessions.iter().filter(|session| session.parent.is_none()).collect();
    let other_roots: Vec<_> = roots.iter().filter(|session| session.id != seed.active).collect();
    assert!((13..=16).contains(&other_roots.len()), "other roots: {}", other_roots.len());
    // The sessions other tools started carry the metadata that groups them.
    let tool_roots: Vec<_> = other_roots
        .iter()
        .filter(|session| {
            session.metadata.get("origin").and_then(|v| v.as_str()) == Some("banyan-mcp")
                || session.metadata.contains_key("banyan_task")
        })
        .collect();
    assert_eq!(tool_roots.len(), 4, "tool-started roots");
    for session in &tool_roots {
        assert_eq!(session.outcome, Some(Outcome::Succeeded), "{}", session.id);
    }
    let mut min_cost = f64::MAX;
    let mut max_cost = 0.0_f64;
    let mut outcomes = Vec::new();
    for session in &other_roots {
        // The demo's stuck agent is a live root with no outcome yet, by design.
        if session.id.as_ref() == "ses_demo_store" {
            assert_eq!(session.outcome, None, "{}", session.id);
            continue;
        }
        assert!((0.02..=3.40).contains(&session.cost), "{} cost {}", session.id, session.cost);
        min_cost = min_cost.min(session.cost);
        max_cost = max_cost.max(session.cost);
        outcomes.push(session.outcome.expect("other roots are finished"));
    }
    assert!(min_cost < 0.03 && max_cost > 3.39, "cost range {min_cost}..{max_cost}");
    assert!(outcomes.contains(&Outcome::Succeeded));
    assert!(outcomes.contains(&Outcome::Failed));
    assert!(outcomes.contains(&Outcome::Interrupted));

    let parents_with_children = roots
        .iter()
        .filter(|root| seed.sessions.iter().any(|session| session.parent.as_deref() == Some(root.id.as_ref())))
        .count();
    assert!(parents_with_children >= 3, "demo lead plus two parents with subagents");
    for child in seed
        .sessions
        .iter()
        .filter(|session| session.parent.is_some() && session.parent.as_deref() != Some(seed.active.as_ref()))
    {
        assert_eq!(child.outcome, Some(Outcome::Succeeded), "{}", child.id);
    }

    assert_eq!(seed.projects.len(), 3);
    assert!((6..=8).contains(&seed.agents.len()));
    assert_eq!(seed.providers.len(), 3);
    assert_eq!(seed.models.len(), 8);
    assert!(seed.models.iter().any(|model| model.id == "muse-ember-1.1" && model.provider == "opencode-go"));
    assert!(seed.models.iter().any(|model| model.id == "deepseek-v4.1-flash" && model.provider == "opencode-go"));
    assert!(
        seed.models
            .iter()
            .all(|model| model.limit.context > 0.0 && !model.cost.is_empty() && !model.variants.is_empty())
    );

    let lead = seed.messages.iter().find(|(session, _)| *session == seed.active).expect("lead transcript").1.clone();
    let mut tool_names = Vec::new();
    let mut lead_text = String::new();
    for message in &lead {
        if let MessageBody::Assistant(assistant) = &message.body {
            for part in &assistant.content {
                match part {
                    Part::Tool(tool) => tool_names.push(tool.name.clone()),
                    Part::Text { text } => lead_text.push_str(text),
                    _ => {}
                }
            }
        }
    }
    assert!((4..=6).contains(&tool_names.len()), "seed lead tools: {tool_names:?}");
    let distinct: HashSet<_> = tool_names.iter().collect();
    assert!(distinct.len() >= 4, "seed lead tool kinds: {tool_names:?}");
    assert!(lead_text.contains("## Plan: passkey sign-in"));
    assert!(lead_text.contains("| `src/auth/session.ts` |"));
    assert!(lead_text.contains("```typescript"));
    assert!(lead_text.contains("registrationOptions"));

    assert_message_ids_unique(seed.messages.iter().map(|(_, messages)| messages.as_slice()));

    assert!((140..=200).contains(&seed.files.len()), "graph files: {}", seed.files.len());
    let folders: HashSet<&str> =
        seed.files.iter().filter_map(|file| file.path.rsplit_once('/').map(|(folder, _)| folder)).collect();
    assert!(folders.len() >= 12, "graph folders: {}", folders.len());
    assert!((700..=1000).contains(&seed.nodes.len()), "graph nodes: {}", seed.nodes.len());
    assert!(seed.edges.len() >= 1_200, "graph edges: {}", seed.edges.len());
    let file_ids: HashSet<&str> = seed.files.iter().map(|file| file.id.as_str()).collect();
    assert!(seed.nodes.iter().all(|node| file_ids.contains(node.file.as_str())));
    let node_ids: HashSet<&str> = seed.nodes.iter().map(|node| node.id.as_str()).collect();
    assert!(seed.edges.iter().all(|edge| node_ids.contains(edge.from.as_str()) && node_ids.contains(edge.to.as_str())));

    assert!((6..=8).contains(&seed.diffs.len()));
    assert!(seed.diffs.iter().any(|diff| diff.status == "added"));
    assert!(seed.diffs.iter().any(|diff| diff.status == "deleted"));
    for diff in &seed.diffs {
        assert_patch(diff);
    }
}

#[test]
fn script_plays_to_completion() {
    let seed = demo::seed(NOW);
    let mut store = seeded_store(&seed);
    assert!(store.transcript(&seed.active).is_some());

    let beats = demo::script(NOW);
    assert_eq!(created_of(&beats, "permission.replied") - created_of(&beats, "permission.asked"), 12_000.0);
    assert_eq!(created_of(&beats, "form.replied") - created_of(&beats, "form.created"), 15_000.0);

    let total = apply_beats(&mut store, &beats, "script");
    assert!((60_000..=90_000).contains(&total), "script lasts {total}ms");
    let last = beats.last().expect("script beats");
    assert_eq!(last.event.kind, "session.execution.succeeded");
    assert_eq!(last.event.str("sessionID"), Some(seed.active.as_ref()));

    assert!(store.permissions.is_empty());
    assert!(store.forms.is_empty());
    assert!(store.sessions.values().all(|session| !session.run.is_live()));

    let children = store.children(seed.active.as_ref());
    assert_eq!(children.len(), 4);
    for child in &children {
        assert_eq!(child.info.outcome, Some(Outcome::Succeeded), "{}", child.info.id);
        assert!(!child.run.is_live(), "{}", child.info.id);
    }
    let lead = store.session(seed.active.as_ref()).expect("lead session");
    assert_eq!(lead.info.outcome, Some(Outcome::Succeeded));

    let mut tool_names = HashSet::new();
    let mut saw_client_error = false;
    let mut recovered = false;
    for (session, transcript) in &store.transcripts {
        if session.as_ref() == "ses_demo_store" {
            continue;
        }
        for message in &transcript.messages {
            let MessageBody::Assistant(assistant) = &message.body else { continue };
            for part in &assistant.content {
                let Part::Tool(tool) = part else { continue };
                assert!(!tool.state.is_live(), "{} tool {} left running", session, tool.id);
                tool_names.insert(tool.name.clone());
                if session.to_string() == "ses_demo_client" {
                    if matches!(tool.state, ToolState::Error { .. }) {
                        saw_client_error = true;
                    }
                    if saw_client_error && tool.name == "shell" && matches!(tool.state, ToolState::Completed { .. }) {
                        recovered = true;
                    }
                }
            }
        }
    }
    for required in ["read", "grep", "edit", "shell", "webfetch", "verify", "task"] {
        assert!(tool_names.contains(required), "missing tool kind {required} in {tool_names:?}");
    }
    assert!(saw_client_error, "client tool failure missing");
    assert!(recovered, "client did not recover after the tool failure");

    assert_message_ids_unique(store.transcripts.values().map(|transcript| transcript.messages.as_slice()));

    let closing = transcript_text(&store, seed.active.as_ref());
    assert!(closing.contains("Passkey sign-in is in place."));
    assert!(closing.contains("21 tests pass"));
    let review = transcript_text(&store, "ses_demo_reviewer");
    assert!(review.contains("Review findings:"));
}

#[test]
fn reply_ends_idle() {
    let seed = demo::seed(NOW);
    let mut store = seeded_store(&seed);
    let script_total = apply_beats(&mut store, &demo::script(NOW), "script");
    let prompt = "Can you summarise the passkey change for the release notes?";
    let beats = demo::reply(&seed.active, prompt, NOW + script_total as f64 + 5_000.0);
    apply_beats(&mut store, &beats, "reply");

    let lead = store.session(seed.active.as_ref()).expect("lead session");
    assert!(!lead.run.is_live());
    assert_eq!(lead.info.outcome, Some(Outcome::Succeeded));
    assert!(store.inbox.get(&seed.active).is_none_or(|items| items.is_empty()));

    let transcript = store.transcript(&seed.active).expect("lead transcript");
    let user_texts: Vec<&str> = transcript
        .messages
        .iter()
        .filter_map(|message| match &message.body {
            MessageBody::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(user_texts.contains(&prompt));

    let (mut replies, mut reply_tools) = (0, 0);
    for message in &transcript.messages {
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        let joined: String = assistant
            .content
            .iter()
            .filter_map(|part| match part {
                Part::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("");
        if joined.contains("This reply is scripted") {
            assert!(joined.contains("no model wrote it"));
            replies += 1;
        }
        for part in &assistant.content {
            if let Part::Tool(tool) = part
                && tool.id.starts_with("call_demo_reply_")
            {
                reply_tools += 1;
                assert_eq!(tool.name, "read");
                assert!(matches!(tool.state, ToolState::Completed { .. }));
            }
        }
    }
    assert_eq!((replies, reply_tools), (1, 1));
    assert_message_ids_unique(store.transcripts.values().map(|transcript| transcript.messages.as_slice()));
}

#[derive(Default)]
struct Run {
    live: bool,
    step: Option<String>,
    parts: HashSet<&'static str>,
    tools: Vec<(String, bool)>,
    finish: Option<String>,
}

/// Checks what a real run always holds to, and lists every event that breaks it.
fn impossible(seed: &Seed, beats: &[Beat]) -> Vec<String> {
    let mut runs: std::collections::HashMap<String, Run> = Default::default();
    for (session, messages) in &seed.messages {
        let info = seed.sessions.iter().find(|info| info.id == *session).unwrap();
        let mut run = Run { live: info.time.busy > info.time.idle, ..Default::default() };
        for message in messages {
            let MessageBody::Assistant(assistant) = &message.body else { continue };
            run.finish = assistant.finish.clone();
            if message.time.completed.is_some() {
                continue;
            }
            run.step = Some(message.id.to_string());
            for part in &assistant.content {
                if let Part::Tool(tool) = part {
                    run.tools.push((tool.id.clone(), !tool.state.is_live()));
                }
            }
        }
        runs.insert(session.to_string(), run);
    }
    let mut wrong = Vec::new();
    for beat in beats {
        let event = &beat.event;
        let Some(session) = event.str("sessionID") else { continue };
        let run = runs.entry(session.to_owned()).or_default();
        let kind = event.kind.as_str();
        let mut check = |ok: bool, why: &str| {
            if !ok {
                wrong.push(format!(
                    "{} {kind} {session} {:?}: {why}",
                    event.created - NOW,
                    event.str("assistantMessageID")
                ));
            }
        };
        if let Some(message) = event.str("assistantMessageID") {
            check(run.live, "no run");
            if kind == "session.step.started" {
                check(run.step.is_none(), "another step is open");
                check(run.finish.as_deref() != Some("stop"), "the run was over");
                *run = Run { live: run.live, step: Some(message.to_owned()), ..Default::default() };
                continue;
            }
            check(run.step.as_deref() == Some(message), "the step is not open");
        }
        let tool = event.str("id").unwrap_or_default();
        match kind {
            "session.execution.started" => {
                check(!run.live, "already runs");
                *run = Run { live: true, ..Default::default() };
            }
            "session.execution.succeeded" => {
                check(run.live && run.step.is_none(), "nothing to end");
                check(run.finish.as_deref() == Some("stop"), "the model wanted to go on");
                run.live = false;
            }
            "session.text.started" => check(run.parts.insert("text"), "text is open"),
            "session.reasoning.started" => check(run.parts.insert("reasoning"), "reasoning is open"),
            "session.text.ended" => check(run.parts.remove("text"), "no text is open"),
            "session.reasoning.ended" => check(run.parts.remove("reasoning"), "no reasoning is open"),
            "session.tool.input.started" => run.tools.push((tool.to_owned(), false)),
            "session.tool.success" | "session.tool.failed" => {
                let known = run.tools.iter_mut().find(|known| known.0 == tool);
                check(known.is_some_and(|known| !std::mem::replace(&mut known.1, true)), "no such tool runs");
            }
            "permission.asked" => check(run.tools.iter().any(|known| !known.1), "no tool runs"),
            "session.step.ended" => {
                check(run.parts.is_empty(), "a part is open");
                check(run.tools.iter().all(|known| known.1), "a tool runs");
                let finish = event.str("finish").unwrap();
                check((finish == "tool-calls") == !run.tools.is_empty(), "the finish does not match the tools");
                run.finish = Some(finish.to_owned());
                run.step = None;
            }
            _ => {}
        }
    }
    wrong
}

#[test]
fn the_script_sends_only_what_a_server_sends() {
    let seed = demo::seed(NOW);
    let mut beats = demo::script(NOW);
    beats.extend(demo::reply(&seed.active, "Go on", NOW + 90_000.0));
    let wrong = impossible(&seed, &beats);
    assert!(wrong.is_empty(), "{wrong:#?}");
}
