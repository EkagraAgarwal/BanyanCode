use banyan_client::insight::case::Record;
use banyan_client::insight::context::{Fate, Scan, scan};
use banyan_client::insight::sample;
use banyan_client::insight::window::{Kind, Window};
use banyan_client::{
    Assistant, CacheTokens, Message, MessageBody, ModelInfo, ModelRef, Part, PartTime, Tokens, ToolContent, ToolPart,
    ToolState,
};
use serde_json::{Value, json};

const NOW: f64 = 1_790_000_000_000.0;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1.0)
}

fn models() -> Vec<ModelInfo> {
    sample::demo_store(NOW).models
}

fn record(messages: Vec<MessageBody>) -> Record {
    let mut record = sample::history(NOW).remove(1).records.remove(0);
    let message = |(ix, body): (usize, MessageBody)| Message {
        id: format!("msg_{ix}").as_str().into(),
        time: serde_json::from_value(json!({"created": ix * 1000, "completed": ix * 1000 + 900})).unwrap_or_default(),
        body,
    };
    record.messages = messages.into_iter().enumerate().map(message).collect();
    record
}

fn user(text: &str) -> MessageBody {
    MessageBody::User { text: text.into(), files: Vec::new() }
}

fn text(text: &str) -> Part {
    Part::Text { text: text.into() }
}

fn tool(name: &str, input: Value, output: &str) -> Part {
    let content = vec![ToolContent::Text { text: output.into() }];
    let state = ToolState::Completed { input, content, metadata: Value::Null };
    Part::Tool(Box::new(ToolPart { id: "call".into(), name: name.into(), state, time: PartTime::default() }))
}

fn read(path: &str, output: &str) -> Part {
    tool("read", json!({ "path": path }), output)
}

/// A step that was sent `sent` tokens, most of them from the cache.
fn step(sent: f64, content: Vec<Part>) -> MessageBody {
    let cache = CacheTokens { read: (sent * 0.8).floor(), write: 0.0 };
    let tokens = Tokens { input: sent - cache.read, output: 200.0, reasoning: 0.0, cache };
    let model = ModelRef { id: "muse-ember-1.1".into(), provider: "opencode-go".into(), variant: None };
    MessageBody::Assistant(Assistant {
        model,
        content,
        cost: (sent > 0.0).then_some(0.01),
        tokens: (sent > 0.0).then_some(tokens),
        ..Default::default()
    })
}

fn fate(scan: &Scan, label: &str) -> Fate {
    scan.heavy
        .iter()
        .find(|carried| carried.item.label == label && carried.item.kind != Kind::Edit)
        .expect("it is in the window")
        .fate
        .clone()
}

#[test]
fn tells_what_was_used_from_what_was_only_carried() {
    let record = record(vec![
        user("Fix the login"),
        step(
            10_000.0,
            vec![
                read("src/login.ts", "export function loginWithPassword() {}"),
                read("src/theme.ts", "export const brandColour = 1;"),
                read("src/cookie.ts", "export function readSessionCookie() {}"),
                read("Makefile", "test: all"),
                tool("grep", json!({"pattern": "login"}), "src/routes.ts:4 login\nsrc/other.ts:9 login"),
                tool("shell", json!({"command": "ls"}), "src"),
            ],
        ),
        step(12_000.0, vec![tool("edit", json!({"path": "src/login.ts", "newString": "readSessionCookie()"}), "ok")]),
        step(13_000.0, vec![text("Now src/routes.ts, then run the Makefile.")]),
        step(14_000.0, vec![read("src/late.ts", "nothing")]),
        step(15_000.0, vec![text("Done.")]),
    ]);
    let scan = Scan::of(&record, &models());
    assert_eq!(fate(&scan, "src/login.ts"), Fate::Edited(1));
    assert_eq!(fate(&scan, "src/theme.ts"), Fate::Unused);
    assert_eq!(fate(&scan, "src/cookie.ts"), Fate::Quoted(1, "readSessionCookie".into()));
    assert_eq!(fate(&scan, "Makefile"), Fate::Named(2));
    assert_eq!(fate(&scan, "login"), Fate::Quoted(2, "routes.ts".into()));
    assert_eq!(fate(&scan, "ls"), Fate::Unknown);
    assert_eq!(fate(&scan, "src/late.ts"), Fate::New);

    let theme = scan.heavy.iter().find(|carried| carried.item.label == "src/theme.ts").expect("it is in the window");
    assert_eq!(theme.repeats, 3);
    assert!(theme.item.first > 0.0 && theme.item.carried > 0.0);
    assert_eq!(scan.waste.0, 1);
    assert!(close(scan.waste.1, theme.item.size) && close(scan.waste.2, theme.item.carried));
}

#[test]
fn the_same_read_twice_leaves_a_double_but_another_part_of_the_file_does_not() {
    let part = |offset: u32| tool("read", json!({"path": "src/a.ts", "offset": offset}), "lines");
    let record = record(vec![
        step(9_000.0, vec![part(0)]),
        step(9_100.0, vec![part(200)]),
        step(9_200.0, vec![part(0)]),
        step(9_300.0, vec![text("Hm.")]),
    ]);
    let scan = Scan::of(&record, &models());
    let fates: Vec<&Fate> = scan
        .window
        .items
        .iter()
        .filter(|item| item.kind == Kind::Read)
        .map(|item| {
            let carried = scan.heavy.iter().find(|carried| &carried.item == item);
            &carried.expect("all are in the window").fate
        })
        .collect();
    assert_eq!(fates[0], &Fate::Doubled(2));
    assert!(!fates[1].is_waste());
}

#[test]
fn sizes_follow_what_the_server_reports() {
    let long = "word ".repeat(800);
    let record = record(vec![
        user("Go"),
        step(8_000.0, vec![read("a.ts", &long), read("b.ts", &long)]),
        step(11_000.0, vec![text("ok")]),
    ]);
    let window = Window::of(&record, &models());
    let size = |label: &str| window.items.iter().find(|item| item.label == label).map(|item| item.size);
    assert!(close(size("a.ts").unwrap_or_default(), 1_500.0));
    assert!(close(size("b.ts").unwrap_or_default(), 1_500.0));
    assert!(close(window.steps[1].total(), 11_000.0));
    assert!(window.items[0].size > 7_900.0 && !window.loose);
}

#[test]
fn a_summary_empties_the_window() {
    let long = "word ".repeat(4_000);
    let summary = |status: &str| MessageBody::Compaction {
        status: status.into(),
        reason: "auto".into(),
        summary: "The login is fixed.".into(),
    };
    let messages = |status: &str| {
        vec![
            user("Go"),
            step(8_000.0, vec![read("a.ts", &long)]),
            step(13_000.0, vec![text("ok")]),
            summary(status),
            step(9_000.0, vec![text("On we go.")]),
        ]
    };
    let scan = Scan::of(&record(messages("completed")), &models());
    assert!(scan.columns[2].compacted && !scan.columns[1].compacted);
    let labels: Vec<&str> = scan.heavy.iter().map(|carried| carried.item.label.as_str()).collect();
    assert!(!labels.contains(&"a.ts"));
    assert!(labels.contains(&"Summary of the steps before"));
    assert!(labels.contains(&"Latest steps, kept as they were"));
    assert!(close(scan.window.steps[2].total(), 9_000.0));

    let running = Scan::of(&record(messages("running")), &models());
    assert!(running.columns.iter().all(|column| !column.compacted));
}

#[test]
fn thinking_that_is_not_sent_again_leaves_the_window() {
    let thought = Part::Reasoning { text: "word ".repeat(4_000), time: None };
    let record = record(vec![
        user("Go"),
        step(8_000.0, vec![thought, read("a.ts", &"word ".repeat(400))]),
        step(8_600.0, vec![text("ok")]),
    ]);
    let window = Window::of(&record, &models());
    assert_eq!(window.steps[1].sent[Kind::Thinking as usize], 0.0);
    assert!(window.items.iter().any(|item| item.label == "a.ts" && close(item.size, 600.0)));
}

#[test]
fn unreported_steps_are_estimated_and_long_runs_share_columns() {
    let mut messages = vec![user("Go")];
    messages.extend((0..500).map(|ix| step(8_000.0 + ix as f64 * 300.0, vec![read(&format!("f{ix}.ts"), "text")])));
    messages.push(step(0.0, Vec::new()));
    let scan = Scan::of(&record(messages), &models());
    assert!(scan.columns.len() <= 160);
    assert_eq!(scan.columns.last().map(|column| column.step), Some(500));
    assert!(!scan.window.steps[500].reported() && scan.window.steps[500].total() > 150_000.0);
    assert!(close(scan.growth, 300.0));
    assert_eq!(scan.limit, Some(200_000.0));
    let room = scan.room().unwrap_or_default();
    assert!((100..170).contains(&room), "{room}");
    assert!(scan.heavy.len() <= 100);
}

#[test]
fn every_demo_agent_can_be_scanned() {
    for case in sample::cases(NOW) {
        for scan in scan(&case, &models()) {
            assert_eq!(scan.window.steps.is_empty(), scan.columns.is_empty());
            assert!(scan.heavy.windows(2).all(|pair| pair[0].item.size >= pair[1].item.size));
            assert!(scan.heavy.iter().all(|carried| carried.item.size.is_finite() && carried.item.carried >= 0.0));
        }
    }
    let scan = Scan::of(&record(Vec::new()), &[]);
    assert!(scan.columns.is_empty() && scan.limit.is_none() && scan.next_cost.is_none() && scan.room().is_none());
}

#[test]
fn a_call_made_side_by_side_did_not_use_the_answer() {
    let timed = |part: Part, from: f64, to: f64| match part {
        Part::Tool(tool) => {
            Part::Tool(Box::new(ToolPart { time: PartTime { created: from, ran: None, completed: Some(to) }, ..*tool }))
        }
        part => part,
    };
    let edit = |from: f64| timed(tool("edit", json!({"path": "a.ts"}), "ok"), from, from + 5.0);
    let scan = |from: f64| {
        let first = vec![timed(read("a.ts", "text"), 10.0, 20.0), edit(from)];
        let steps = [9_100.0, 9_200.0, 9_300.0].map(|sent| step(sent, vec![text("Hm.")]));
        Scan::of(&record(std::iter::once(step(9_000.0, first)).chain(steps).collect()), &models())
    };
    assert_eq!(fate(&scan(12.0), "a.ts"), Fate::Unused);
    assert_eq!(fate(&scan(30.0), "a.ts"), Fate::Edited(0));
}
