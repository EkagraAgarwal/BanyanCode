use banyan_client::steps::{Pick, Stop, step, stops};
use banyan_client::*;
use serde_json::{Value, json};

fn message(id: &str, at: Millis, body: MessageBody) -> Message {
    Message { id: id.into(), time: MessageTime { created: at, ..Default::default() }, body }
}

fn user(id: &str, at: Millis, text: &str) -> Message {
    message(id, at, MessageBody::User { text: text.into(), files: Vec::new() })
}

fn done(metadata: Value) -> ToolState {
    ToolState::Completed { input: Value::Null, content: Vec::new(), metadata }
}

fn broken() -> ToolState {
    let error = StructuredError { message: "No such file\nmore".into(), ..Default::default() };
    ToolState::Error { input: Value::Null, error, content: Vec::new(), metadata: Value::Null }
}

fn tool(id: &str, name: &str, at: Millis, state: ToolState) -> Part {
    let time = PartTime { created: at, ran: None, completed: Some(at + 5.0) };
    Part::Tool(ToolPart { id: id.into(), name: name.into(), state, time })
}

fn fault(text: &str) -> StructuredError {
    StructuredError { kind: "provider".into(), message: text.into(), status: None }
}

fn session() -> Vec<Message> {
    let work = Assistant {
        content: vec![
            Part::Reasoning { text: "hm".into(), time: None },
            Part::Text { text: "On it.\nFirst the reader.".into() },
            tool("read", "read", 20.0, done(Value::Null)),
            tool("edit", "edit", 30.0, done(Value::Null)),
            tool("lint", "bash", 40.0, done(json!({"exit": 1}))),
            tool("check", "verify", 50.0, done(json!({"status": "failed"}))),
            tool("miss", "edit", 60.0, broken()),
            tool("help", "subagent", 70.0, done(Value::Null)),
            tool("ok", "bash", 80.0, done(json!({"exit": 0}))),
        ],
        ..Default::default()
    };
    let lost = Assistant { error: Some(fault("The provider is overloaded")), ..Default::default() };
    vec![
        user("m1", 10.0, "Add a berth\nand a tide"),
        message("m2", 15.0, MessageBody::Assistant(work)),
        user("m3", 100.0, "Go on"),
        message("m4", 110.0, MessageBody::Assistant(lost)),
        message("m5", 120.0, MessageBody::Idle { outcome: Some(Outcome::Failed), error: Some(fault("same")) }),
        user("m6", 130.0, "Again"),
        message("m7", 140.0, MessageBody::Idle { outcome: Some(Outcome::Failed), error: None }),
    ]
}

fn list(pick: Pick, until: Option<Millis>, revert: Option<&str>) -> Vec<Stop> {
    stops(&"s".into(), &session(), until, revert, pick, |tool| tool.id.clone())
}

fn texts(stops: &[Stop]) -> Vec<&str> {
    stops.iter().map(|stop| stop.text.as_str()).collect()
}

#[test]
fn each_pick_has_its_own_stops() {
    assert_eq!(texts(&list(Pick::Yours, None, None)), ["Add a berth", "Go on", "Again"]);
    assert_eq!(texts(&list(Pick::Edits, None, None)), ["edit", "miss"]);
    assert_eq!(texts(&list(Pick::Commands, None, None)), ["lint", "check", "ok"]);
    assert_eq!(texts(&list(Pick::Agents, None, None)), ["help"]);
    assert_eq!(
        texts(&list(Pick::Problems, None, None)),
        ["lint", "check", "miss", "The provider is overloaded", "The turn failed"],
        "one failure is told once"
    );
    assert_eq!(list(Pick::Everything, None, None).len(), 13);
}

#[test]
fn a_stop_says_which_part_it_is() {
    let everything = list(Pick::Everything, None, None);
    let spots: Vec<_> = everything.iter().take(4).map(|stop| stop.spot.as_deref()).collect();
    assert_eq!(spots, [None, Some("1"), Some("read"), Some("edit")]);
}

#[test]
fn the_time_machine_and_taken_back_messages_hide_stops() {
    assert_eq!(texts(&list(Pick::Edits, Some(59.0), None)), ["edit"]);
    assert_eq!(texts(&list(Pick::Problems, Some(42.0), None)), Vec::<&str>::new(), "it was still running");
    assert_eq!(texts(&list(Pick::Problems, Some(45.0), None)), ["lint"]);
    assert_eq!(texts(&list(Pick::Yours, None, Some("m3"))), ["Add a berth"]);
}

#[test]
fn stepping_goes_from_stop_to_stop() {
    let edits = list(Pick::Edits, None, None);
    assert_eq!(step(&edits, Some(&edits[0]), None, 1), Some(1));
    assert_eq!(step(&edits, Some(&edits[1]), None, 1), None);
    assert_eq!(step(&edits, Some(&edits[0]), None, -1), None);
}

#[test]
fn stepping_starts_from_what_is_being_read() {
    let edits = list(Pick::Edits, None, None);
    assert_eq!(step(&edits, None, None, -1), Some(1), "following the newest");
    assert_eq!(step(&edits, None, None, 1), None);
    assert_eq!(step(&edits, None, Some(10.0), 1), Some(0));
    assert_eq!(step(&edits, None, Some(100.0), -1), Some(1));
    assert_eq!(step(&[], None, Some(100.0), -1), None);
}

#[test]
fn another_pick_goes_on_from_the_last_stop() {
    let edits = list(Pick::Edits, None, None);
    let commands = list(Pick::Commands, None, None);
    assert_eq!(step(&commands, Some(&edits[1]), Some(10.0), 1), Some(2));
    assert_eq!(step(&commands, Some(&edits[1]), Some(10.0), -1), Some(1));
}

#[test]
fn picks_turn_round() {
    assert_eq!(Pick::Yours.turn(-1), Pick::Everything);
    assert_eq!(Pick::Everything.turn(1), Pick::Yours);
}

#[test]
fn the_demo_has_problems_in_its_agents() {
    let seed = demo::seed(1_800_000_000_000.0);
    let (id, messages) = seed.messages.iter().find(|(id, _)| *id == seed.active).unwrap();
    let agents = stops(id, messages, None, None, Pick::Agents, |tool| tool.name.clone());
    assert!(!agents.is_empty());
    let all = stops(id, messages, None, None, Pick::Everything, |tool| tool.name.clone());
    assert!(all.len() > agents.len());
}
