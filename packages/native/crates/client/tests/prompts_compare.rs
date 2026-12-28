//! What each prompt led to, added up from transcripts, and which prompts are alike.

use banyan_client::demo;
use banyan_client::model::*;
use banyan_client::prompts::compare::{End, Sent, closest, count, likeness, money, nearest, run, sample, sent};
use banyan_client::store::{RunState, Store};
use serde_json::json;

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

fn prompt(text: &str) -> Sent {
    Sent { session: "s".into(), message: text.into(), title: String::new(), text: text.into(), at: 0.0 }
}

fn message(id: &str, at: f64, body: MessageBody) -> Message {
    Message { id: id.into(), time: MessageTime { created: at, completed: Some(at + 5.0), ..Default::default() }, body }
}

fn user(text: &str) -> MessageBody {
    MessageBody::User { text: text.into(), files: Vec::new() }
}

fn step(text: &str, cost: f64, tools: &[(&str, serde_json::Value)]) -> MessageBody {
    let tools = tools.iter().map(|(name, input)| {
        Part::Tool(ToolPart {
            id: "call".into(),
            name: (*name).into(),
            state: ToolState::Completed { input: input.clone(), content: Vec::new(), metadata: json!(null) },
            time: PartTime::default(),
        })
    });
    MessageBody::Assistant(Assistant {
        content: std::iter::once(Part::Text { text: text.into() }).chain(tools).collect(),
        cost: Some(cost),
        tokens: Some(Tokens { input: 10.0, output: 1.0, ..Default::default() }),
        model: ModelRef { id: "m".into(), ..Default::default() },
        ..Default::default()
    })
}

fn info(id: &str, parent: Option<&str>, created: f64) -> SessionInfo {
    serde_json::from_value(json!({"id": id, "parentID": parent, "time": {"created": created}})).unwrap()
}

fn end(outcome: Outcome) -> MessageBody {
    MessageBody::Idle { outcome: Some(outcome), error: None }
}

#[test]
fn lists_what_the_user_sent_newest_first() {
    let store = seeded();
    let list = sent(&store, None);
    assert!(list.len() > 5);
    assert!(list.windows(2).all(|pair| pair[0].at >= pair[1].at));
    assert!(list.iter().all(|sent| store.session(&sent.session).unwrap().info.parent.is_none()));
    assert!(sent(&store, Some(0.0)).is_empty());
    assert!(prompt(&"word ".repeat(100)).label().chars().count() <= 72);
    assert_eq!(prompt(" a\r\n b ").label(), "a b");
}

#[test]
fn demo_runs_add_up() {
    let store = seeded();
    let list = sent(&store, None);
    for sent in &list {
        let found = run(&store, sent, None).unwrap();
        assert!(found.is_known(), "{}", sent.label());
        assert_eq!(found.unread, 0);
        if found.end == Some(End::Finished) {
            assert!(found.took.unwrap() > 0.0 && found.cost.is_some() && found.answer.is_some());
        }
    }
    let lead = list.iter().find(|sent| sent.text.starts_with("Add passkey sign-in")).unwrap();
    let mut live = seeded();
    live.sessions.get_mut(&lead.session).unwrap().run = RunState::Working;
    let found = run(&live, lead, None).unwrap();
    assert_eq!((found.end, found.took), (Some(End::Running), None));
    // The server coder, the client coder, the scout and the reviewer all started after the prompt.
    assert_eq!(found.agents, 4);
    assert!(found.steps > 1 && found.models.len() > 1);
    assert!(found.answer.unwrap().starts_with("## Plan: passkey sign-in"));
}

#[test]
fn a_run_ends_at_the_next_prompt_and_counts_its_subagents() {
    let mut store = Store::default();
    store.set_sessions(vec![
        info("lead", None, 0.0),
        info("one", Some("lead"), 15.0),
        info("deep", Some("one"), 16.0),
        info("two", Some("lead"), 45.0),
        info("far", Some("lead"), 18.0),
    ]);
    let id = Id::from("lead");
    let edit = |path: &str| ("edit", json!({"filePath": path}));
    store.set_messages(
        &id,
        vec![
            message("u1", 10.0, user("first")),
            message("a1", 11.0, step("Looking", 0.5, &[("read", json!({})), edit(r"src\a.rs")])),
            message("a2", 20.0, step("Done one", 0.25, &[("read", json!({}))])),
            message("i1", 30.0, end(Outcome::Failed)),
            message("u2", 40.0, user("second")),
            message("a3", 41.0, step("", 1.0, &[])),
            message("u3", 50.0, user("third")),
        ],
        None,
    );
    store.set_messages(
        &"one".into(),
        vec![
            message("t1", 15.0, user("a task from the lead")),
            message("b1", 17.0, step("sub", 0.125, &[edit("src/a.rs"), edit("src/b.rs")])),
            message("b2", 42.0, step("later", 2.0, &[])),
        ],
        None,
    );
    store.set_messages(&"deep".into(), vec![message("c1", 19.0, step("deep", 0.125, &[]))], None);
    store.set_messages(&"two".into(), Vec::new(), None);

    let list = sent(&store, None);
    assert_eq!(list.iter().map(|sent| sent.text.as_str()).collect::<Vec<_>>(), ["third", "second", "first"]);
    let first = run(&store, &list[2], None).unwrap();
    assert_eq!((first.end, first.took, first.cost), (Some(End::Failed), Some(20.0), Some(1.0)));
    assert_eq!((first.steps, first.agents, first.unread), (4, 2, 1));
    assert_eq!(first.files, ["src/a.rs", "src/b.rs"]);
    assert_eq!(first.tools.iter().map(|(name, n)| (name.as_str(), *n)).collect::<Vec<_>>(), [("edit", 3), ("read", 2)]);
    assert_eq!(first.tokens.unwrap().total(), 44.0);
    assert_eq!(first.answer.as_deref(), Some("Done one"));

    let second = run(&store, &list[1], None).unwrap();
    // The first subagent went on working under the second prompt.
    assert_eq!((second.end, second.steps, second.agents, second.cost), (Some(End::Continued), 2, 2, Some(3.0)));
    assert_eq!((second.took, second.answer), (Some(10.0), None));

    let third = run(&store, &list[0], None).unwrap();
    assert!(!third.is_known() && third.cost.is_none() && third.tokens.is_none() && third.took.is_none());
    assert_eq!(run(&store, &prompt("not loaded"), None), None);

    let early = run(&store, &list[2], Some(12.0)).unwrap();
    assert_eq!((early.end, early.steps, early.cost), (None, 1, Some(0.5)));
}

#[test]
fn suggests_two_that_are_alike() {
    let list = [
        "go on",
        "Fix the login page and add tests",
        "go on",
        "Write the docs for the release",
        "Fix the sign-in page and add a test",
        "Write the docs for the release",
    ]
    .map(prompt);
    // Two that differ beat two that are the same, and "go on" never counts.
    assert_eq!(closest(&list), Some((4, 1)));
    assert_eq!(closest(&[list[0].clone(), list[3].clone(), list[5].clone()]), Some((2, 1)));
    assert_eq!(closest(&list[..2]), None);
    assert_eq!(closest(&[]), None);
    assert_eq!(nearest(&list, "docs of the release"), Some(3));
    assert_eq!(nearest(&list, "zebra"), None);
    assert_eq!(nearest(&list, ""), None);
    assert_eq!(likeness("a b", "B, a!"), 1.0);
    let store = sample(NOW);
    let mut list = sent(&seeded(), None);
    list.extend(sent(&store, None));
    let (a, b) = closest(&list).unwrap();
    assert!(list[a].title.ends_with("first try") && list[b].title.ends_with("second try"));
    let (first, second) = (run(&store, &list[a], None).unwrap(), run(&store, &list[b], None).unwrap());
    assert_eq!((first.end, first.files.len(), second.files.len()), (Some(End::Finished), 3, 1));
    assert_eq!((money(first.cost.unwrap()), second.steps), ("$0.84".to_owned(), 4));
}

#[test]
fn writes_numbers_plainly() {
    assert_eq!([0.0, 0.0042, 0.62, 12.5].map(money), ["$0.00", "$0.0042", "$0.62", "$12.50"]);
    assert_eq!(count(12_400.4), "12,400");
    assert_eq!(count(-1.0), "0");
}
