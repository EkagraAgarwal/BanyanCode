//! The user's past prompts: gathered, folded, searched and kept on disk.

use banyan_client::model::*;
use banyan_client::prompts::history::{
    CAP, Entry, Files, Group, How, Match, Record, Scope, ago, entries, excerpt, fold, search,
};
use banyan_client::store::{RunState, Store};
use banyan_client::{demo, prompts};

const NOW: f64 = 1_800_000_000_000.0;

fn seeded() -> Store {
    let seed = demo::seed(NOW);
    let mut store = Store::default();
    store.set_sessions(seed.sessions);
    for (id, messages) in seed.messages {
        store.set_messages(&id, messages, None);
    }
    store
}

fn all(store: &Store) -> Vec<Entry> {
    store.transcripts.iter().flat_map(|(id, known)| entries(store, id, &known.messages, None)).collect()
}

fn sent(text: &str, at: f64) -> Entry {
    Entry { message: Some(format!("msg_{at}").as_str().into()), how: How::Finished, ..handed(text, at) }
}

fn handed(text: &str, at: f64) -> Entry {
    Record { at, text: text.into(), directory: "/work".into(), ..Default::default() }.entry(&Store::default())
}

fn texts(groups: &[Group], query: &str, how: Match) -> Vec<String> {
    search(groups, query, how).into_iter().map(|hit| groups[hit.group].text.to_string()).collect()
}

#[test]
fn finds_only_what_the_user_wrote() {
    let store = seeded();
    let found = all(&store);
    let written: usize = store
        .transcripts
        .values()
        .flat_map(|known| &known.messages)
        .filter(|message| matches!(message.body, MessageBody::User { .. }))
        .count();
    assert_eq!(found.len(), written);
    assert!(found.len() > 5);
    // The tasks the lead gave its subagents are not the user's prompts.
    assert!(found.iter().all(|entry| entry.root == entry.session));
    let lead = found.iter().find(|entry| entry.text.starts_with("Add passkey sign-in")).unwrap();
    assert_eq!(lead.title, "Add passkey sign-in");
    // The seed has no end for it, and nothing says it still runs before the script starts.
    assert_eq!(lead.how, How::Unknown);
    assert!(lead.files.is_some());
    assert!(found.iter().any(|entry| entry.how == How::Finished));
}

#[test]
fn a_running_session_says_so_and_the_past_does_not() {
    let mut store = seeded();
    let id = demo::seed(NOW).active;
    store.sessions.get_mut(&id).unwrap().run = RunState::Working;
    let messages = store.transcript(&id).unwrap().messages.clone();
    assert_eq!(entries(&store, &id, &messages, None)[0].how, How::Running);
    assert_eq!(entries(&store, &id, &messages, Some(NOW)).len(), 1);
    assert_eq!(entries(&store, &id, &messages, Some(0.0)), []);
}

#[test]
fn how_it_went_comes_from_the_next_end() {
    let store = Store::default();
    let message = |id: &str, at: f64, body: MessageBody| Message {
        id: id.into(),
        time: MessageTime { created: at, ..Default::default() },
        body,
    };
    let user = |text: &str| MessageBody::User { text: text.into(), files: Vec::new() };
    let edit = Part::Tool(ToolPart {
        id: "call".into(),
        name: "edit".into(),
        state: ToolState::Completed {
            input: serde_json::json!({"path": r"src\a.rs"}),
            content: Vec::new(),
            metadata: serde_json::Value::Null,
        },
        time: PartTime::default(),
    });
    let answer = Assistant {
        content: vec![edit.clone()],
        snapshot: Some(Snapshots { files: vec!["src/a.rs".into(), "src/b.rs".into()], ..Default::default() }),
        ..Default::default()
    };
    let child = Part::Tool(ToolPart {
        id: "task".into(),
        name: "subagent".into(),
        state: ToolState::Running {
            input: serde_json::Value::Null,
            metadata: serde_json::json!({"sessionID": "helper"}),
        },
        time: PartTime::default(),
    });
    let mut store = store;
    let helped = Assistant { content: vec![edit.clone()], ..Default::default() };
    store.set_messages(&"helper".into(), vec![message("h", 6.5, MessageBody::Assistant(helped))], None);
    let messages = [
        message("1", 1.0, user("first")),
        message("2", 2.0, MessageBody::Assistant(answer)),
        message("3", 3.0, user("steer")),
        message("4", 4.0, MessageBody::Idle { outcome: Some(Outcome::Failed), error: None }),
        message("5", 5.0, user("  \n")),
        message("6", 6.0, user("last")),
        message("7", 7.0, MessageBody::Assistant(Assistant { content: vec![child], ..Default::default() })),
    ];
    let found = entries(&store, &"ses".into(), &messages, None);
    let short: Vec<_> = found.iter().map(|entry| (&*entry.text, entry.how, entry.files)).collect();
    // Both messages belong to the run that failed.
    assert_eq!(short, [("first", How::Failed, Some(2)), ("steer", How::Failed, None), ("last", How::Unknown, Some(1))]);
}

#[test]
fn folds_the_same_prompt_and_keeps_pins_on_top() {
    let list = vec![sent("Run the tests", 10.0), sent("fix it", 20.0), sent("Run  the\ntests ", 30.0)];
    let groups = fold(list.clone(), vec![handed("fix it", 1.0), handed("kept from long ago", 2.0)]);
    let short: Vec<_> = groups.iter().map(|group| (&*group.text, group.entries.len(), group.pinned)).collect();
    assert_eq!(short, [("fix it", 1, true), ("kept from long ago", 1, true), ("Run  the\ntests ", 2, false)]);
    assert_eq!(groups[2].latest().unwrap().at, 30.0);
}

#[test]
fn a_handed_prompt_that_was_sent_counts_once() {
    let minute = 60_000.0;
    let list = vec![
        handed("a", minute),
        sent("a", 2.0 * minute),
        handed("a", 3.0 * minute),
        handed("a", 5.0 * minute),
        sent("a", 5.0 * minute - 1000.0),
    ];
    let groups = fold(list, Vec::new());
    // The hand-over in the third minute was sent in the fifth, so the last one still waits.
    assert_eq!(groups[0].entries.iter().filter(|entry| entry.message.is_some()).count(), 2);
    assert_eq!(groups[0].entries.len(), 3);
}

#[test]
fn searches_close_and_exact() {
    let list = vec![
        sent("Check the session cookie", 1.0),
        sent("Bake cookies for the crew", 2.0),
        sent("Über die Brücke, Straße", 3.0),
    ];
    let groups = fold(list, Vec::new());
    assert_eq!(texts(&groups, "cookie", Match::Close), ["Check the session cookie", "Bake cookies for the crew"]);
    assert_eq!(texts(&groups, "cokie sesion", Match::Close), ["Check the session cookie"]);
    assert_eq!(texts(&groups, "sessoin", Match::Close), ["Check the session cookie"]);
    assert_eq!(texts(&groups, "cat", Match::Close), Vec::<String>::new());
    assert_eq!(texts(&groups, "cokie", Match::Exact), Vec::<String>::new());
    assert_eq!(texts(&groups, "THE CREW", Match::Exact), ["Bake cookies for the crew"]);
    assert_eq!(texts(&groups, "brücke, straß", Match::Exact).len(), 1);
    assert_eq!(texts(&groups, " ", Match::Close).len(), 3);
    assert!(texts(&groups, "?!", Match::Close).is_empty());
    let hit = search(&groups, "BRÜCKE", Match::Exact).remove(0);
    assert_eq!(&groups[hit.group].text[hit.at.unwrap()], "Brücke");
}

#[test]
fn excerpts_show_the_place_found() {
    let text = format!("Start here.\r\n\r\n{} needle in the hay {}", "wörter ".repeat(40), "end ".repeat(100));
    let top = excerpt(&text, None, 30);
    assert!(top.text.starts_with("Start here. wörter") && top.text.ends_with('…') && top.cut);
    let at = text.find("needle").unwrap();
    let near = excerpt(&text, Some(&(at..at + 6)), 40);
    assert_eq!(&near.text[near.found.clone().unwrap()], "needle");
    assert!(near.text.starts_with("… wörter"), "{}", near.text);
    let short = excerpt("  one\n two", Some(&(7..10)), 40);
    assert_eq!((short.text.as_str(), short.found, short.cut), ("one two", Some(4..7), false));
    // A space that takes three bytes.
    let wide = "a\u{3000}".repeat(50) + "needle";
    let at = wide.find("needle").unwrap();
    assert!(excerpt(&wide, Some(&(at..at + 6)), 8).text.ends_with("needle"));
}

#[test]
fn scopes_compare_folders_loosely() {
    let mut entry = sent("a", 1.0);
    entry.directory = r"C:\Work\Harbor".into();
    entry.project = "proj_1".into();
    let project = |id: &str, directory: &str| Scope::Project { id: id.into(), directory: directory.into() };
    assert!(project("", "c:/work/harbor/").holds(&entry));
    assert!(project("proj_1", "/elsewhere").holds(&entry));
    assert!(!project("proj_2", "/elsewhere").holds(&entry));
    assert!(Scope::All.holds(&entry));
    assert!(!Scope::Session(None).holds(&entry));
}

#[test]
fn files_append_skip_nonsense_and_stay_small() {
    let root = tempfile::tempdir().unwrap();
    let files = Files::new(root.path());
    assert_eq!(files.records().unwrap(), []);
    let record = |text: &str, directory: &str| Record {
        at: 1.0,
        text: text.into(),
        directory: directory.into(),
        ..Default::default()
    };
    files.append(&record("one\ntwo", r"C:\work\a")).unwrap();
    files.append(&record("other", "/work/b")).unwrap();
    let logs = prompts::list(&root.path().join("history"), "jsonl").unwrap();
    assert_eq!(logs.len(), 2);
    let text = std::fs::read_to_string(&logs[0]).unwrap();
    std::fs::write(&logs[0], format!("not json\n{{\"text\": 4}}\n\n{text}")).unwrap();
    assert_eq!(files.records().unwrap().len(), 2);
    files.save_pinned(&[record("pin", "/work/b")]).unwrap();
    assert_eq!(files.pinned().unwrap()[0].text, "pin");
    assert_eq!(files.records().unwrap().len(), 2, "pins are kept apart");

    for round in 0..12 {
        files.append(&record(&format!("{round} {}", "é".repeat(60_000)), "/work/b")).unwrap();
    }
    let kept: u64 = prompts::list(&root.path().join("history"), "jsonl")
        .unwrap()
        .iter()
        .map(|path| std::fs::metadata(path).unwrap().len())
        .sum();
    assert!(kept <= CAP + 1000);
    let last = files.records().unwrap().into_iter().filter(|record| record.text.starts_with("11 ")).count();
    assert_eq!(last, 1, "the newest is never dropped");
}

#[test]
fn says_when_in_words() {
    assert_eq!(ago(NOW, NOW), "just now");
    assert_eq!(ago(NOW - 60_000.0, NOW), "1 minute ago");
    assert_eq!(ago(NOW - 7_300_000.0, NOW), "2 hours ago");
    assert_eq!(ago(NOW + 1.0, NOW), "just now");
}
