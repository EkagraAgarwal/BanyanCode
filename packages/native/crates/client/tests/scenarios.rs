//! Every demo session has to hold together: right order, right counts, nothing left open.

use std::collections::HashSet;

use banyan_client::demo::scenarios::{self, Scenario};
use banyan_client::demo::{Beat, Seed};
use banyan_client::{FileDiff, Message, MessageBody, Outcome, Part, Store, ToolKind, ToolPart, ToolState};
use serde_json::Value;

const NOW: f64 = 1_767_225_600_000.0;

fn seeded(seed: &Seed) -> Store {
    let mut store = Store::default();
    store.set_sessions(seed.sessions.clone());
    for (session, messages) in &seed.messages {
        store.set_messages(session, messages.clone(), None);
    }
    store
}

fn played(scenario: &Scenario) -> (Seed, Store) {
    let seed = (scenario.seed)(NOW);
    let mut store = seeded(&seed);
    for beat in (scenario.script)(NOW) {
        store.apply(&beat.event);
    }
    (seed, store)
}

/// What one session shows, so a beat that changes nothing stands out.
fn picture(store: &Store, session: &str) -> String {
    let known = store.session(session).map(|session| (&session.info, session.run));
    let messages = store.transcript(session).map(|known| &known.messages);
    format!("{known:?}|{messages:?}|{:?}|{:?}|{:?}", store.inbox.get(session), store.permissions, store.forms)
}

fn play(store: &mut Store, beats: &[Beat], label: &str) -> u64 {
    let mut total = 0;
    let mut last = 0.0;
    let mut ids = HashSet::new();
    for beat in beats {
        let event = &beat.event;
        total += beat.after;
        assert!(ids.insert(event.id.clone()), "{label}: event {} is there twice", event.id);
        assert!(event.created >= last, "{label}: {} is out of order", event.id);
        assert!((event.created - NOW - total as f64).abs() < 1.0, "{label}: {} is dated wrong", event.id);
        last = event.created;
        let session = event
            .str("sessionID")
            .or_else(|| event.data.get("form").and_then(|form| form.get("sessionID")).and_then(Value::as_str))
            .unwrap_or_default()
            .to_owned();
        let before = picture(store, &session);
        assert!(!store.apply(event).is_empty(), "{label}: the store ignored {} ({})", event.kind, event.id);
        // These two only confirm what already streamed in.
        let confirms = matches!(event.kind.as_str(), "session.text.ended" | "session.tool.input.ended");
        assert!(confirms || picture(store, &session) != before, "{label}: {} ({}) did nothing", event.kind, event.id);
    }
    total
}

fn messages(store: &Store) -> impl Iterator<Item = &Message> {
    store.transcripts.values().flat_map(|transcript| &transcript.messages)
}

fn tools(store: &Store) -> impl Iterator<Item = &ToolPart> {
    calls(messages(store))
}

fn calls<'a>(messages: impl IntoIterator<Item = &'a Message>) -> impl Iterator<Item = &'a ToolPart> {
    messages
        .into_iter()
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

fn check_patch(diff: &FileDiff, label: &str) {
    let (mut added, mut removed) = (0, 0);
    let mut left = (0_i64, 0_i64);
    let mut shift = 0_i64;
    let mut hunks = 0;
    for line in diff.patch.lines().skip(2) {
        if let Some(header) = line.strip_prefix("@@ -") {
            assert_eq!(left, (0, 0), "{label}: {} has a short hunk", diff.file);
            let numbers: Vec<i64> = header
                .split([' ', ',', '+', '@'])
                .filter(|part| !part.is_empty())
                .map(|part| part.parse().expect("a number in the hunk header"))
                .collect();
            let [from, old, to, new] = numbers[..] else { panic!("{label}: bad hunk header {line}") };
            if diff.status != "added" {
                assert_eq!(to, from + shift, "{label}: {} has a hunk at the wrong line", diff.file);
            }
            shift += new - old;
            left = (old, new);
            hunks += 1;
            continue;
        }
        match line.chars().next() {
            Some('+') => (added, left.1) = (added + 1, left.1 - 1),
            Some('-') => (removed, left.0) = (removed + 1, left.0 - 1),
            Some(' ') => left = (left.0 - 1, left.1 - 1),
            _ => panic!("{label}: {} has a line without a mark: {line:?}", diff.file),
        }
        assert!(left.0 >= 0 && left.1 >= 0, "{label}: {} has more lines than its header says", diff.file);
    }
    assert!(hunks > 0, "{label}: {} has no hunk", diff.file);
    assert_eq!(left, (0, 0), "{label}: {} ends early", diff.file);
    assert_eq!((added, removed), (diff.additions, diff.deletions), "{label}: line counts of {}", diff.file);
}

/// Scenarios of this suite's own kind. The passkey one has its own tests in `demo.rs`.
fn all() -> impl Iterator<Item = &'static Scenario> {
    scenarios::all().filter(|scenario| scenario.id != "passkey")
}

#[test]
fn ids_are_unique_and_found() {
    let mut ids = HashSet::new();
    for scenario in scenarios::all() {
        assert!(ids.insert(scenario.id), "{} is there twice", scenario.id);
        assert!(scenarios::find(scenario.id).is_some_and(|found| found.title == scenario.title));
        assert!(!scenario.title.is_empty() && !scenario.about.is_empty());
    }
}

#[test]
fn seeds_open_on_something() {
    for scenario in all() {
        let label = scenario.id;
        let seed = (scenario.seed)(NOW);
        let store = seeded(&seed);
        let active = store.session(&seed.active).unwrap_or_else(|| panic!("{label}: no active session"));
        assert!(active.info.parent.is_none(), "{label}: the open session has a parent");
        assert!(!store.children(&seed.active).is_empty(), "{label}: the tree opens without a limb");
        assert!(store.roots().len() >= 3, "{label}: too few older sessions");
        assert!(tools(&store).count() >= 6, "{label}: the tree opens bare");
        let prefix = format!("{}_", seed.active.rsplit_once('_').map(|(prefix, _)| prefix).unwrap_or_default());
        for session in store.sessions.values() {
            let id = &*session.info.id;
            assert!(id.starts_with(&prefix) || id.starts_with("ses_other_"), "{label}: stray session {id}");
            assert!(session.info.time.created <= session.info.time.updated && session.info.time.updated <= NOW);
        }
    }
}

#[test]
fn scripts_play_to_the_end() {
    for scenario in scenarios::all() {
        let label = scenario.id;
        let seed = (scenario.seed)(NOW);
        let mut store = seeded(&seed);
        let beats = (scenario.script)(NOW);
        let total = play(&mut store, &beats, label);
        println!("{label}: {} events in {:.1}s", beats.len(), total as f64 / 1000.0);
        assert!((30_000..=100_000).contains(&total), "{label} lasts {total} ms");

        assert!(store.permissions.is_empty() && store.forms.is_empty(), "{label}: a question stays open");
        for session in store.sessions.values() {
            assert!(!session.run.is_live(), "{label}: {} still runs", session.info.id);
            assert!(session.info.outcome.is_some(), "{label}: {} has no outcome", session.info.id);
        }
        let lead = store.session(&seed.active).and_then(|session| session.info.outcome);
        assert_eq!(lead, Some(Outcome::Succeeded), "{label}: how the lead ends");
        for tool in tools(&store) {
            assert!(!tool.state.is_live(), "{label}: {} still runs", tool.id);
            let time = tool.time;
            assert!(
                time.completed.is_some_and(|done| done > time.created),
                "{label}: {} ends before it starts",
                tool.id
            );
        }
        for message in messages(&store) {
            if let MessageBody::Assistant(assistant) = &message.body {
                assert!(message.time.completed.is_some(), "{label}: {} never ends", message.id);
                assert!(assistant.retry.is_none(), "{label}: {} still waits to retry", message.id);
            }
        }
        let mut ids = HashSet::new();
        for id in messages(&store).map(|message| &*message.id).chain(tools(&store).map(|tool| &*tool.id)) {
            assert!(ids.insert(id), "{label}: {id} is there twice");
        }
    }
}

#[test]
fn diffs_match_the_edits() {
    for scenario in all() {
        let label = scenario.id;
        let (seed, store) = played(scenario);
        let known: HashSet<&str> = seed.files.iter().map(|file| file.path.as_str()).collect();
        let added: HashSet<&str> =
            seed.diffs.iter().filter(|diff| diff.status == "added").map(|diff| diff.file.as_str()).collect();
        let mut edited = HashSet::new();
        // Work in another folder, such as a worktree, is not part of the review.
        let mut elsewhere = HashSet::new();
        let home = store.session(&seed.active).map(|lead| lead.info.location.clone());
        let away: HashSet<&str> = store
            .sessions
            .values()
            .filter(|session| Some(&session.info.location) != home.as_ref())
            .flat_map(|session| store.transcript(&session.info.id))
            .flat_map(|known| calls(&known.messages))
            .map(|tool| tool.id.as_str())
            .collect();
        for tool in tools(&store) {
            let kind = ToolKind::of(&tool.name);
            if !matches!(kind, ToolKind::Read | ToolKind::Edit) {
                continue;
            }
            let path = tool.state.input().and_then(|input| input.get("path")).and_then(Value::as_str);
            let path = path.unwrap_or_else(|| panic!("{label}: {} names no file", tool.id)).to_owned();
            assert!(known.contains(&*path) || added.contains(&*path), "{label}: {path} is not in the project");
            if kind == ToolKind::Read {
                continue;
            }
            let ToolState::Completed { metadata, .. } = &tool.state else { panic!("{label}: {} failed", tool.id) };
            let files = metadata.get("files").cloned().unwrap_or_default();
            for diff in serde_json::from_value::<Vec<FileDiff>>(files).expect("the diffs of an edit") {
                assert_eq!(diff.file, path);
                check_patch(&diff, label);
            }
            if away.contains(&*tool.id) {
                elsewhere.insert(path.clone());
            } else {
                edited.insert(path);
            }
        }
        assert!(!seed.diffs.is_empty(), "{label}: nothing to review");
        let mut seen = HashSet::new();
        for diff in &seed.diffs {
            assert!(seen.insert(&diff.file), "{label}: {} is listed twice", diff.file);
            assert!(
                edited.contains(&diff.file) || elsewhere.contains(&diff.file),
                "{label}: nobody edits {}",
                diff.file
            );
            assert!(known.contains(&*diff.file) || diff.status == "added", "{label}: {} is unknown", diff.file);
            check_patch(diff, label);
        }
        for path in &edited {
            assert!(seed.diffs.iter().any(|diff| diff.file == *path), "{label}: {path} is missing from the review");
        }
    }
}

#[test]
fn costs_and_tokens_are_plausible() {
    for scenario in all() {
        let label = scenario.id;
        let (_, store) = played(scenario);
        for session in store.sessions.values() {
            let info = &session.info;
            assert!(info.cost > 0.0 && info.cost < 5.0, "{label}: {} costs {}", info.id, info.cost);
            let model = info.model.as_ref().and_then(|model| store_model(scenario, model));
            let limit = model.unwrap_or_else(|| panic!("{label}: {} uses an unknown model", info.id));
            for message in store.transcript(&info.id).map(|known| known.messages.as_slice()).unwrap_or_default() {
                let MessageBody::Assistant(assistant) = &message.body else { continue };
                let used = assistant.tokens.unwrap_or_default().total();
                assert!(
                    info.id.starts_with("ses_other_") || used <= limit,
                    "{label}: {} is over its limit",
                    message.id
                );
            }
        }
    }
}

fn store_model(scenario: &Scenario, model: &banyan_client::ModelRef) -> Option<f64> {
    let models = (scenario.seed)(NOW).models;
    models
        .iter()
        .find(|known| known.id == model.id && known.provider == model.provider)
        .map(|known| known.limit.context)
}

#[test]
fn text_is_plain() {
    for scenario in all() {
        let label = scenario.id;
        let (_, store) = played(scenario);
        let mut lines = vec![scenario.title.to_owned(), scenario.about.to_owned()];
        lines.extend(store.sessions.values().filter_map(|session| session.info.title.clone()));
        for message in messages(&store) {
            match &message.body {
                MessageBody::User { text, .. } | MessageBody::Synthetic { text, .. } => lines.push(text.clone()),
                MessageBody::Assistant(assistant) => {
                    lines.extend(assistant.content.iter().filter_map(|part| match part {
                        Part::Text { text } | Part::Reasoning { text, .. } => Some(text.clone()),
                        _ => None,
                    }));
                }
                _ => {}
            }
        }
        for line in lines {
            assert!(!line.contains(['\u{2014}', '\u{2013}', '!']), "{label}: {line}");
        }
    }
}

#[test]
fn replies_say_they_are_scripted() {
    for scenario in all() {
        let label = scenario.id;
        let (seed, mut store) = played(scenario);
        let sessions: Vec<_> = store.sessions.keys().cloned().collect();
        for session in sessions {
            let beats = (scenario.reply)(&session, "What did you change?", NOW + 200_000.0);
            for beat in &beats {
                assert!(!store.apply(&beat.event).is_empty(), "{label}: the store ignored {}", beat.event.kind);
            }
            let known = store.session(&session).expect("the session");
            assert!(!known.run.is_live(), "{label}: {session} still runs after a reply");
            assert!(store.inbox.get(&session).is_none_or(|items| items.is_empty()));
            let answer =
                store.transcript(&session).into_iter().flat_map(|known| &known.messages).rev().find_map(|message| {
                    match &message.body {
                        MessageBody::Assistant(assistant) => Some(assistant),
                        _ => None,
                    }
                });
            let answer = answer.expect("an answer");
            assert_eq!(known.info.agent.as_ref(), Some(&answer.agent), "{label}: who answers in {session}");
            assert!(answer.content.iter().any(|part| matches!(part, Part::Text { text } if text.contains("no model"))));
        }
        assert!(store.session(&seed.active).is_some());
    }
}
