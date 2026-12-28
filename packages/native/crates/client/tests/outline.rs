use banyan_client::outline::{Line, outline, summary};
use banyan_client::store::Store;
use banyan_client::*;
use serde_json::{Value, json};

fn message(id: &str, at: Millis, body: MessageBody) -> Message {
    Message { id: id.into(), time: MessageTime { created: at, ..Default::default() }, body }
}

fn user(id: &str, at: Millis, text: &str) -> Message {
    message(id, at, MessageBody::User { text: text.into(), files: Vec::new() })
}

fn work(id: &str, at: Millis, content: Vec<Part>) -> Message {
    message(id, at, MessageBody::Assistant(Assistant { content, ..Default::default() }))
}

fn tool(id: &str, name: &str, at: Millis, input: Value, metadata: Value) -> Part {
    Part::Tool(ToolPart {
        id: id.into(),
        name: name.into(),
        state: ToolState::Completed { input, content: Vec::new(), metadata },
        time: PartTime { created: at, ran: None, completed: Some(at + 5.0) },
    })
}

fn text(text: &str) -> Part {
    Part::Text { text: text.into() }
}

fn store() -> Store {
    let mut store = Store::default();
    let read = |id, at, path| tool(id, "read", at, json!({ "path": path }), Value::Null);
    let search = |id, at| tool(id, "grep", at, json!({"pattern": "tide"}), Value::Null);
    let edit = |id, at, added, removed| {
        tool(id, "edit", at, json!({"path": "src/tide.ts"}), json!({"additions": added, "deletions": removed}))
    };
    let lead = vec![
        user("m1", 10.0, "Add a tide table\nand keep it small"),
        work("m2", 20.0, vec![read("r1", 21.0, "a.ts"), search("s1", 22.0), read("r2", 23.0, "b.ts")]),
        work(
            "m3",
            30.0,
            vec![search("s2", 31.0), read("r3", 32.0, "a.ts"), edit("e1", 33.0, 10, 3), edit("e2", 34.0, 2, 0)],
        ),
        work(
            "m4",
            40.0,
            vec![
                text("Looking around."),
                tool("b1", "bash", 41.0, json!({"command": "bun test"}), json!({"exit": 1})),
                tool(
                    "t1",
                    "subagent",
                    42.0,
                    json!({"agent": "coder", "title": "Fix the tide test"}),
                    json!({"sessionID": "child"}),
                ),
                text("## All `done`.\nThe table is in."),
            ],
        ),
        user("m5", 90.0, "Thanks"),
    ];
    let child = vec![
        message(
            "c1",
            43.0,
            MessageBody::Synthetic { text: "Fix the tide test".into(), description: Some("Task".into()) },
        ),
        work("c2", 44.0, vec![edit("e3", 45.0, 1, 1), text("Fixed.")]),
    ];
    store.set_messages(&"lead".into(), lead, None);
    store.set_messages(&"child".into(), child, None);
    store
}

fn lines(until: Option<Millis>) -> Vec<Line> {
    outline(&store(), &"lead".into(), until, &|tool| match ToolKind::of(&tool.name) {
        ToolKind::Edit => "Edited tide.ts".into(),
        ToolKind::Shell => "Ran bun test".into(),
        _ => tool.id.clone(),
    })
}

fn told(lines: &[Line]) -> Vec<(usize, &str)> {
    lines.iter().map(|line| (line.depth, line.text.as_str())).collect()
}

#[test]
fn work_is_told_in_plain_words_under_each_message() {
    assert_eq!(
        told(&lines(None)),
        [
            (0, "Add a tide table"),
            (1, "Read 2 files, searched twice"),
            (1, "Edited tide.ts, +12 -3"),
            (1, "Ran bun test, failed"),
            (1, "Started coder: Fix the tide test"),
            (2, "Edited tide.ts, +1 -1"),
            (2, "Answered: Fixed."),
            (1, "Answered: All done."),
            (0, "Thanks"),
        ]
    );
}

#[test]
fn lines_lead_to_the_first_thing_they_stand_for() {
    let lines = lines(None);
    assert_eq!((&*lines[1].message, lines[1].spot.as_deref()), ("m2", Some("r1")));
    assert_eq!(lines[1].parts.len(), 5);
    assert_eq!((&*lines[2].message, lines[2].spot.as_deref()), ("m3", Some("e1")));
    assert_eq!((&*lines[5].session, &*lines[5].message), ("child", "c2"));
    assert_eq!(lines[7].parts, ["## All `done`.\nThe table is in."]);
    assert!(lines[3].failed);
    assert!(lines.iter().filter(|line| line.failed).count() == 1);
}

#[test]
fn a_section_sums_up_its_work() {
    assert_eq!(summary(&lines(None)[1..8]), "2 edits, 1 command, 1 agent, 1 failed");
    assert_eq!(summary(&[]), "");
}

#[test]
fn the_time_machine_hides_what_came_later() {
    assert_eq!(told(&lines(Some(5.0))), []);
    let early = lines(Some(23.0));
    assert_eq!(told(&early), [(0, "Add a tide table"), (1, "Read 2 files, searched once")]);
    let running = lines(Some(43.0));
    assert!(running.iter().any(|line| line.text == "Ran bun test"), "not failed yet");
}

#[test]
fn the_demo_reads_well() {
    let seed = demo::seed(1_800_000_000_000.0);
    let mut store = Store::default();
    store.set_sessions(seed.sessions.clone());
    for (id, messages) in &seed.messages {
        store.set_messages(id, messages.clone(), None);
    }
    let lines = outline(&store, &seed.active, None, &|tool| tool.name.clone());
    assert_eq!(lines[0].depth, 0);
    assert!(lines.iter().any(|line| line.depth == 2), "its agents' work is in it");
    assert!(lines.iter().all(|line| !line.text.is_empty()));
}
