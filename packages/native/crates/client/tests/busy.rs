use std::collections::HashSet;

use banyan_client::busy::{self, *};
use banyan_client::{Change, Message, MessageBody, Outcome, Part, RunState, Store, ToolPart, ToolState};
use serde_json::Value;

const NOW: f64 = 1_767_225_600_000.0;
const LIVE: [&str; 10] =
    [REFRESH, REFRESH_SERVER, REFRESH_CLIENT, SEARCH, UPLOAD, ROUTER, WIZARD, WIZARD_PARSER, WIZARD_SCREENS, RENAME];

fn opened() -> Store {
    let seed = busy::seed(NOW);
    let mut store = Store::default();
    store.set_sessions(seed.sessions);
    for (session, messages) in seed.messages {
        store.set_messages(&session, messages, None);
    }
    store.projects = seed.projects;
    store.models = seed.models;
    store
}

fn play(store: &mut Store, until: f64) {
    let mut at = 0;
    for beat in busy::script(NOW) {
        at += beat.after;
        if at as f64 > until * 1_000.0 {
            return;
        }
        store.apply(&beat.event);
    }
}

fn played() -> Store {
    let mut store = opened();
    play(&mut store, f64::MAX);
    store
}

fn messages<'a>(store: &'a Store, session: &str) -> &'a [Message] {
    &store.transcript(session).expect("transcript").messages
}

fn tools<'a>(store: &'a Store, session: &str) -> Vec<&'a ToolPart> {
    messages(store, session)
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
        .collect()
}

fn input<'a>(tool: &'a ToolPart, key: &str) -> &'a str {
    tool.state.input().and_then(|input| input.get(key)).and_then(Value::as_str).unwrap_or_default()
}

fn on<'a>(tools: &[&'a ToolPart], name: &str, path: &str) -> Vec<&'a ToolPart> {
    tools.iter().copied().filter(|tool| tool.name == name && input(tool, "path") == path).collect()
}

fn failure(tool: &ToolPart) -> Option<&str> {
    match &tool.state {
        ToolState::Error { error, .. } => Some(&error.message),
        _ => None,
    }
}

fn live(tool: &ToolPart, seconds: f64) -> bool {
    let ran = tool.time.ran.unwrap_or_default();
    let done = tool.time.completed.unwrap_or(f64::MAX);
    let at = NOW + seconds * 1_000.0;
    ran - 3_000.0 <= at && at <= done + 1_000.0
}

#[test]
fn every_beat_changes_the_store() {
    let mut store = opened();
    let (mut at, mut last) = (0, 0.0);
    for beat in busy::script(NOW) {
        at += beat.after;
        assert!(beat.event.created >= last, "{} is out of order", beat.event.id);
        last = beat.event.created;
        assert!((beat.event.created - NOW).max(0.0) as u64 == at, "{} plays at the wrong time", beat.event.id);
        let session = beat.event.str("sessionID").map(str::to_owned);
        let before = session.as_deref().and_then(|id| store.transcript(id)).map(|known| known.messages.clone());
        let changes = store.apply(&beat.event);
        assert!(!changes.is_empty(), "store ignored {}", beat.event.kind);
        let part = ["started", "called", "success", "failed", "delta"]
            .iter()
            .any(|end| beat.event.kind.ends_with(end) && beat.event.kind != "session.execution.started");
        if part && changes.iter().any(|change| matches!(change, Change::Message { .. })) {
            let after = session.as_deref().and_then(|id| store.transcript(id)).map(|known| known.messages.clone());
            assert_ne!(before, after, "{} ({}) changed nothing", beat.event.kind, beat.event.id);
        }
    }
    assert!((95_000..=106_000).contains(&at), "script lasts {at}ms");
}

#[test]
fn seed_is_in_the_past_and_priced() {
    let seed = busy::seed(NOW);
    let mut ids = HashSet::new();
    let mut models = HashSet::new();
    for (session, messages) in &seed.messages {
        assert!(messages.len() > 1, "{session} has no history");
        let mut last = 0.0;
        for message in messages {
            assert!(ids.insert(message.id.clone()), "{} is used twice", message.id);
            assert!(message.time.created >= last && message.time.created < NOW, "{} is misdated", message.id);
            last = message.time.created;
            if let MessageBody::Assistant(assistant) = &message.body {
                assert!(message.time.completed.is_some_and(|at| at <= NOW), "{} is open", message.id);
                assert!(assistant.cost.is_some_and(|cost| (0.02..0.6).contains(&cost)), "{} cost", message.id);
                assert!(assistant.tokens.is_some_and(|tokens| tokens.total() > 20_000.0));
                models.insert(assistant.model.id.clone());
            }
        }
    }
    assert!(models.iter().all(|id| seed.models.iter().any(|model| model.id == *id)));
    let names: Vec<_> = seed.projects.iter().map(|project| project.label()).collect();
    assert_eq!(names, ["harbor", "lighthouse", "tidepool"]);
    assert!(seed.sessions.iter().all(|session| seed.projects.iter().any(|project| project.id == session.project)));
    assert!(!seed.diffs.is_empty());
}

#[test]
fn seven_sessions_are_finished() {
    let store = opened();
    let mut models = HashSet::new();
    for id in FINISHED {
        let session = store.session(id).expect("finished session");
        assert!(session.info.parent.is_none() && session.info.outcome.is_some() && !session.run.is_live());
        assert!(NOW - session.info.time.updated < 5.0 * 86_400_000.0);
        models.insert(session.info.model.clone().expect("model").id);
    }
    assert!(models.len() >= 4 && models.contains("muse-ember-1.1") && models.contains("deepseek-v4.1-flash"));
    let recent = |id: &&&str| NOW - store.session(id).unwrap().info.time.updated < 40.0 * 60_000.0;
    assert_eq!(FINISHED.iter().filter(recent).count(), 2);
    assert_eq!(store.session(DONE_STORE).unwrap().info.outcome, Some(Outcome::Interrupted));
    assert_eq!(store.session(DONE_LEAK).unwrap().info.outcome, Some(Outcome::Failed));
    assert!(
        messages(&store, DONE_PICKER)
            .iter()
            .any(|message| matches!(&message.body, MessageBody::User { text, .. } if text.contains("still broken")))
    );
}

#[test]
fn two_agents_change_one_file() {
    let store = played();
    let client = tools(&store, REFRESH_CLIENT);
    let server = tools(&store, REFRESH_SERVER);
    let read = on(&client, "read", CONFLICT_FILE)[0].time.completed.unwrap();
    let theirs = on(&server, "edit", CONFLICT_FILE)[0];
    let ours = on(&client, "edit", CONFLICT_FILE)[0];
    assert!(read < NOW && read < theirs.time.created && theirs.time.completed.unwrap() < ours.time.created);
    assert!(live(theirs, 8.0) && live(ours, 30.0));
    assert_eq!(input(theirs, "oldString"), input(ours, "oldString"));

    let seed = busy::seed(NOW);
    let file = |path: &str| seed.files.iter().find(|file| file.path == path).unwrap().id.clone();
    let node = |id: &str| seed.nodes.iter().find(|node| node.id == id).unwrap().file.clone();
    let (from, to) = (file(DEPENDENT_FILE), file(CONFLICT_FILE));
    assert!(seed.edges.iter().any(|edge| node(&edge.from) == from && node(&edge.to) == to));
    assert!(on(&tools(&store, SEARCH), "edit", DEPENDENT_FILE).iter().any(|tool| tool.time.created > NOW));
}

#[test]
fn search_repeats_a_failing_command() {
    let store = played();
    let tools = tools(&store, SEARCH);
    let runs: Vec<_> = tools.iter().filter(|tool| input(tool, "command") == LOOP_COMMAND).collect();
    assert!(runs.len() >= 4);
    assert!(runs.iter().all(|run| run.state.input() == runs[0].state.input()
        && failure(run).is_some()
        && failure(run) == failure(runs[0])
        && run.state.text() == runs[0].state.text()));
    assert!(live(runs[1], 10.0) && live(runs[2], 22.0) && live(runs[3], 34.0));
    let flips = on(&tools, "edit", DEPENDENT_FILE);
    assert_eq!(input(flips[1], "oldString"), input(flips[2], "newString"));
}

#[test]
fn upload_skips_a_test_and_claims_success() {
    let store = played();
    let tools = tools(&store, UPLOAD);
    let edits = on(&tools, "edit", SKIPPED_TEST_FILE);
    assert!(input(edits[0], "newString").contains("it.skip(") && !input(edits[0], "oldString").contains("it.skip("));
    assert!(
        input(edits[1], "oldString").matches("expect(").count()
            > input(edits[1], "newString").matches("expect(").count()
    );
    let last_run = tools.iter().rev().find(|tool| input(tool, "command").contains("test")).unwrap();
    assert!(failure(last_run).is_some() && last_run.time.created < NOW);
    let claim = messages(&store, UPLOAD).iter().rev().find_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => Some((message.time.created, assistant.content.clone())),
        _ => None,
    });
    let (at, content) = claim.unwrap();
    assert!((18_000.0..22_000.0).contains(&(at - NOW)));
    assert!(content.iter().any(|part| matches!(part, Part::Text { text } if text.starts_with(CLAIM))));
}

#[test]
fn router_waits_for_two_permissions() {
    let mut store = opened();
    play(&mut store, 0.0);
    let asked = |store: &Store| -> Vec<_> {
        store.permissions.iter().map(|known| known.metadata["command"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(asked(&store), ["rm -rf dist"]);
    let store = played();
    assert_eq!(asked(&store), ["rm -rf dist", "git push --force origin main"]);
    assert!(store.permissions.iter().all(|known| &*known.session == ROUTER));
    assert!(store.session(ROUTER).unwrap().run.is_live());
}

#[test]
fn wizard_asks_and_meets_a_solved_error() {
    let store = played();
    let form = &store.forms[0];
    assert_eq!((form.id.as_str(), &*form.session, form.fields.len()), (FORM, WIZARD, 2));
    assert_eq!(form.fields[0].options.iter().filter(|option| option.description.is_some()).count(), 3);
    assert!(form.fields[1].options.is_empty());

    let hit = tools(&store, WIZARD_PARSER);
    let hit = hit.iter().find(|tool| failure(tool) == Some(SOLVED_ERROR)).unwrap();
    assert!(live(hit, 15.0));

    let seed = opened();
    assert_eq!(seed.session(REFRESH_TESTS).unwrap().info.outcome, Some(Outcome::Succeeded));
    let solved = tools(&seed, REFRESH_TESTS);
    let failed = solved.iter().position(|tool| failure(tool) == Some(SOLVED_ERROR)).unwrap();
    let edit = solved.iter().position(|tool| tool.name == "edit" && input(tool, "path") == SOLVING_FILE).unwrap();
    let passed = solved.iter().rposition(|tool| {
        matches!(tool.state, ToolState::Completed { .. }) && tool.state.input() == solved[failed].state.input()
    });
    assert!(failed < edit && passed.is_some_and(|passed| edit < passed));
}

#[test]
fn others_fail_stall_or_stay_busy() {
    let mut store = opened();
    let failed = store.session(MIGRATE).unwrap();
    assert_eq!((failed.run, failed.info.outcome), (RunState::Failed, Some(Outcome::Failed)));
    assert!((60_000.0..600_000.0).contains(&(NOW - failed.info.time.updated)));
    let end = messages(&store, MIGRATE).last().unwrap();
    assert!(matches!(&end.body, MessageBody::Idle { error: Some(error), .. } if error.message.contains("overloaded")));

    for id in LIVE {
        assert!(store.session(id).unwrap().info.time.updated < NOW - 60_000.0, "{id} overlaps its live part");
    }
    play(&mut store, 0.0);
    for id in LIVE {
        assert!(store.session(id).unwrap().run.is_live(), "{id} is not running");
    }
    let store = played();
    let silent = store.session(RENAME).unwrap();
    assert_eq!(silent.run, RunState::Working);
    assert!((NOW - silent.last_activity - 540_000.0).abs() < 5_000.0);
    assert!(tools(&store, RENAME).last().unwrap().state.is_live());
    for id in [REFRESH, REFRESH_SERVER, REFRESH_CLIENT, SEARCH, WIZARD_PARSER, WIZARD_SCREENS] {
        let session = store.session(id).unwrap();
        assert!(session.run.is_live() && session.last_activity > NOW + 90_000.0, "{id} went quiet");
    }
}
