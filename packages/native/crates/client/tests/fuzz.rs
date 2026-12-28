//! The store and the wire types fed with random, repeated, reordered and broken input.
//!
//! A failure names its seed. `FUZZ_SEED=<seed> cargo test -p banyan-client --test fuzz` replays only that one.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use banyan_client::store::Transcript;
use banyan_client::{
    AgentInfo, BlastRadius, Event, FileDiff, FormInfo, GraphEdge, GraphNode, InboxItem, MeshNode, Message, MessageBody,
    ModelInfo, Part, PermissionRequest, Project, ServerInfo, SessionInfo, Store, UsageLimits, VerifyResult,
};
use serde_json::{Value, json};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }

    fn one_in(&mut self, odds: usize) -> bool {
        self.below(odds) == 0
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

fn seeds(count: u64, test: impl Fn(u64)) {
    let only = std::env::var("FUZZ_SEED").ok().and_then(|seed| seed.parse().ok());
    for seed in only.map_or(0..count, |seed: u64| seed..seed + 1) {
        if let Err(cause) = catch_unwind(AssertUnwindSafe(|| test(seed))) {
            let text = cause.downcast_ref::<String>().cloned();
            let text = text.or_else(|| cause.downcast_ref::<&str>().map(|text| (*text).to_owned()));
            panic!("seed {seed}: {}", text.unwrap_or_default());
        }
    }
}

const SESSIONS: [&str; 5] = ["ses_a", "ses_b", "ses_c", "ses_d", "ses_e"];
const STEPS: [&str; 3] = ["msg_1", "msg_2", "msg_3"];
const TOOLS: [&str; 3] = ["call_1", "call_2", "call_3"];
const KINDS: [&str; 57] = [
    "session.created",
    "session.forked",
    "session.deleted",
    "session.archived",
    "session.unarchived",
    "session.renamed",
    "session.viewed",
    "session.metadata.updated",
    "session.agent.selected",
    "session.model.selected",
    "session.usage.updated",
    "session.inbox.enqueued",
    "session.inbox.cancelled",
    "session.inbox.delivery.changed",
    "session.inbox.delivered",
    "session.execution.started",
    "session.execution.succeeded",
    "session.execution.failed",
    "session.execution.interrupted",
    "session.synthetic",
    "session.instructions.updated",
    "session.moved",
    "session.skill.activated",
    "session.shell.started",
    "session.shell.ended",
    "session.compaction.started",
    "session.compaction.delta",
    "session.compaction.ended",
    "session.compaction.failed",
    "session.revert.staged",
    "session.revert.cleared",
    "session.revert.committed",
    "session.step.started",
    "session.step.streamed",
    "session.step.ended",
    "session.step.failed",
    "session.text.started",
    "session.text.delta",
    "session.text.ended",
    "session.reasoning.started",
    "session.reasoning.delta",
    "session.reasoning.ended",
    "session.tool.input.started",
    "session.tool.input.delta",
    "session.tool.input.ended",
    "session.tool.called",
    "session.tool.progress",
    "session.tool.success",
    "session.tool.failed",
    "session.retry.scheduled",
    "permission.asked",
    "permission.replied",
    "form.created",
    "form.replied",
    "vcs.branch.updated",
    "rpc.graph",
    "session.from.the.future",
];

/// An event of any kind, carrying every field some kind reads.
fn event(random: &mut Rng, number: usize) -> Event {
    let kind = random.pick(&KINDS);
    let inbox = format!("inb_{}", random.below(4));
    let ask = format!("ask_{}", random.below(4));
    let mut data = json!({
        "sessionID": random.pick(&SESSIONS),
        "assistantMessageID": random.pick(&STEPS),
        "id": if kind.starts_with("session.") { random.pick(&TOOLS) } else { &ask },
        "requestID": ask,
        "inboxID": inbox,
        "ordinal": random.below(3),
        "delta": "d", "text": "text \u{1F333}", "title": "title", "name": "read", "agent": "build",
        "model": { "id": "m", "providerID": "p" },
        "projectID": "prj", "location": { "directory": "/repo" },
        "item": { "type": random.pick(&["user", "synthetic", "other"]), "payload": { "text": "hi" }, "delivery": "queue" },
        "delivery": "steer", "input": { "path": "a" }, "metadata": { "a": 1 },
        "content": [{ "type": "text", "text": "out" }, { "type": "future" }],
        "error": { "type": "x", "message": "bad" },
        "shell": { "id": random.pick(&TOOLS), "command": "ls", "status": "running", "exit": 0 },
        "output": { "output": "out", "truncated": false },
        "cost": 0.5, "tokens": { "input": 1, "output": 2, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
        "revert": { "messageID": random.pick(&STEPS), "files": [] },
        "to": random.pick(&STEPS), "started": number, "attempt": 1, "at": number, "finish": "stop",
        "form": { "id": ask, "sessionID": random.pick(&SESSIONS), "title": "t", "fields": [] },
        "reason": if kind.ends_with("interrupted") { random.pick(&["user", "shutdown"]) } else { "user" },
    });
    if kind == "session.created" && random.one_in(2) {
        data["parentID"] = random.pick(&SESSIONS).into();
    }
    if !kind.starts_with("session.") || kind == "session.created" || kind == "session.forked" {
        data["action"] = "edit".into();
    }
    Event {
        id: format!("evt_{number}"),
        kind: kind.into(),
        created: number as f64,
        data: Arc::new(data),
        location: None,
    }
}

fn junk(random: &mut Rng, depth: usize) -> Value {
    match random.below(if depth == 0 { 11 } else { 14 }) {
        0 => Value::Null,
        1 => json!(true),
        2 => json!(-1),
        3 => json!(u64::MAX),
        4 => json!(f64::MAX),
        5 => json!(-0.5),
        6 => json!(1e-320),
        7 => json!("NaN"),
        8 => json!(""),
        9 => json!("\u{0}\u{FFFD}\u{1F333}"),
        10 => json!(i64::MIN),
        11 => json!([]),
        12 => (0..random.below(3)).map(|_| junk(random, depth - 1)).collect(),
        _ => {
            let keys = ["id", "type", "text", "time", "status", "sessionID", "x"];
            let fields = (0..random.below(4)).map(|_| (random.pick(&keys).to_owned(), junk(random, depth - 1)));
            Value::Object(fields.collect())
        }
    }
}

/// Removes, adds or replaces one value somewhere inside.
fn damage(random: &mut Rng, value: &mut Value) {
    match value {
        Value::Object(map) if !map.is_empty() && !random.one_in(12) => {
            let ix = random.below(map.len());
            let key = map.keys().nth(ix).cloned().unwrap_or_default();
            if random.one_in(4) {
                map.remove(&key);
                return;
            }
            if let Some(inner) = map.get_mut(&key) {
                damage(random, inner);
            }
        }
        Value::Array(items) if !items.is_empty() && !random.one_in(4) => {
            let ix = random.below(items.len());
            damage(random, &mut items[ix]);
        }
        other => *other = junk(random, 2),
    }
}

/// Events as a bad connection might hand them over: repeated, lost and out of order.
fn shaken(random: &mut Rng, events: Vec<Event>) -> Vec<Event> {
    let mut shaken: Vec<Event> = Vec::with_capacity(events.len() * 2);
    for event in events {
        if random.one_in(12) {
            continue;
        }
        if random.one_in(6) {
            shaken.push(event.clone());
        }
        let at = shaken.len() - random.below(shaken.len().min(6) + 1);
        let at = if random.one_in(5) { at } else { shaken.len() };
        shaken.insert(at, event);
    }
    shaken
}

fn check_transcript(transcript: &Transcript) {
    let mut ids = HashSet::new();
    for (ix, message) in transcript.messages.iter().enumerate() {
        assert!(ids.insert(message.id.clone()), "{} is listed twice", message.id);
        assert_eq!(transcript.position(&message.id), Some(ix), "the index of {} is stale", message.id);
        assert_eq!(transcript.get(&message.id).map(|found| &found.id), Some(&message.id));
    }
    for id in STEPS {
        assert_eq!(transcript.get(id).is_some(), ids.contains(id), "the index still knows {id}");
    }
}

fn check(store: &Store) {
    for transcript in store.transcripts.values() {
        check_transcript(transcript);
    }
    for (id, session) in &store.sessions {
        assert_eq!(*id, session.info.id);
        assert!(store.root_of(id).is_some());
        assert!(store.children(id).len() <= store.sessions.len());
        store.context_used(id);
    }
    assert!(store.roots().len() <= store.sessions.len());
    for items in store.inbox.values() {
        let ids: HashSet<_> = items.iter().map(|item| &item.id).collect();
        assert_eq!(ids.len(), items.len(), "an inbox item is listed twice");
    }
    let asks: HashSet<_> = store.permissions.iter().map(|ask| &ask.id).collect();
    assert_eq!(asks.len(), store.permissions.len(), "a permission is asked twice");
    let forms: HashSet<_> = store.forms.iter().map(|form| &form.id).collect();
    assert_eq!(forms.len(), store.forms.len(), "a form is listed twice");
}

fn opened() -> Store {
    let mut store = Store::default();
    for id in SESSIONS {
        store.put_session(serde_json::from_value(json!({ "id": id })).unwrap());
        store.set_messages(&id.into(), Vec::new(), None);
    }
    store
}

#[test]
fn shaken_events_keep_the_store_consistent() {
    seeds(150, |seed| {
        let mut random = Rng(seed);
        let events = (0..200).map(|number| event(&mut random, number)).collect();
        let mut store = opened();
        let mut ended = HashSet::new();
        for event in shaken(&mut random, events) {
            store.apply(&event);
            let id = event.str("sessionID").unwrap_or_default().to_owned();
            match event.kind.as_str() {
                "session.execution.succeeded" | "session.execution.failed" | "session.execution.interrupted" => {
                    if store.session(&id).is_some() {
                        ended.insert(id);
                    }
                }
                "session.execution.started" | "session.step.started" | "session.deleted" => {
                    ended.remove(&id);
                }
                _ => {}
            }
            for id in &ended {
                let live = store.session(id).is_some_and(|known| known.run.is_live());
                assert!(!live, "{id} runs again after its end, because of {}", event.kind);
            }
            check(&store);
        }
    });
}

#[test]
fn damaged_events_never_break_the_store() {
    seeds(150, |seed| {
        let mut random = Rng(seed);
        let mut store = opened();
        for number in 0..200 {
            let mut event = event(&mut random, number);
            for _ in 0..random.below(4) {
                damage(&mut random, Arc::make_mut(&mut event.data));
            }
            match random.below(12) {
                0 => event.created = random.pick(&[f64::NAN, f64::INFINITY, f64::MIN, -0.0]),
                1 => event.data = Arc::new(junk(&mut random, 3)),
                2 => event.kind.truncate(random.below(event.kind.len())),
                _ => {}
            }
            store.apply(&event);
        }
        check(&store);
    });
}

/// Texts, or reasoning, that a message already has.
fn written(store: &Store, session: &str, message: &str, kind: &str) -> usize {
    let Some(message) = store.transcript(session).and_then(|known| known.get(message)) else { return 0 };
    let MessageBody::Assistant(assistant) = &message.body else { return 0 };
    let parts = assistant.content.iter().filter(|part| match part {
        Part::Text { .. } => kind == "session.text.started",
        Part::Reasoning { .. } => kind == "session.reasoning.started",
        _ => false,
    });
    parts.count()
}

#[test]
fn a_repeated_event_adds_nothing_when_it_can_be_told_apart() {
    seeds(60, |seed| {
        let mut random = Rng(seed);
        let (mut once, mut twice) = (opened(), opened());
        for number in 0..150 {
            let mut event = event(&mut random, number);
            if event.kind.ends_with(".started") {
                // The server counts the parts of one message from 0 without a gap.
                let (session, message) = (event.str("sessionID"), event.str("assistantMessageID"));
                let ordinal = session.zip(message).map_or(0, |(id, message)| written(&once, id, message, &event.kind));
                Arc::make_mut(&mut event.data)["ordinal"] = ordinal.into();
            }
            once.apply(&event);
            twice.apply(&event);
            // A piece of text carries no identity of its own; the server never sends it twice.
            let anonymous = event.kind.ends_with(".delta");
            // The server too adds a summary for an end that finds no compaction running.
            let closing = event.kind.starts_with("session.compaction.");
            if !anonymous && !closing {
                twice.apply(&event);
            }
        }
        for id in SESSIONS {
            let sketch = |store: &Store| {
                let parts = |message: &Message| match &message.body {
                    MessageBody::Assistant(assistant) => assistant.content.len(),
                    _ => 0,
                };
                let transcript = store.transcript(id)?;
                Some(transcript.messages.iter().map(|known| (known.id.clone(), parts(known))).collect::<Vec<_>>())
            };
            assert_eq!(sketch(&once), sketch(&twice), "{id}");
        }
    });
}

#[test]
fn loops_of_parents_end() {
    let mut store = Store::default();
    for (id, parent) in [("ses_a", "ses_b"), ("ses_b", "ses_c"), ("ses_c", "ses_b"), ("ses_d", "ses_d")] {
        store.put_session(serde_json::from_value(json!({ "id": id, "parentID": parent })).unwrap());
    }
    check(&store);
}

#[test]
fn random_json_never_breaks_decoding() {
    fn decode<T: serde::de::DeserializeOwned>(value: &Value) {
        let _ = serde_json::from_value::<T>(value.clone());
        let _ = serde_json::from_str::<T>(&value.to_string());
    }
    let samples = [
        json!({ "id": "a", "sessionID": "s", "type": "assistant", "time": { "created": 1 }, "content": [
            { "type": "tool", "id": "c", "name": "read", "time": {}, "state": { "status": "completed", "input": {}, "content": [] } },
            { "type": "text", "text": "hi" } ], "tokens": { "input": 1 }, "retry": { "attempt": 1, "at": 2 } }),
        json!({ "id": "a", "parentID": "b", "model": { "id": "m", "providerID": "p", "variant": "default" }, "outcome": "failed",
            "metadata": {}, "revert": { "messageID": "m", "files": [{ "file": "a", "additions": 1 }] }, "title": "t" }),
        json!({ "id": "f", "sessionID": "s", "fields": [{ "key": "k", "type": "select", "options": [{ "value": "v" }] }],
            "children": [{ "sessionID": "s", "children": [] }], "limit": { "context": 1 }, "cost": [{ "input": 1 }] }),
    ];
    seeds(3000, |seed| {
        let mut random = Rng(seed);
        let mut value = if random.one_in(5) { junk(&mut random, 5) } else { samples[random.below(3)].clone() };
        for _ in 0..random.below(5) {
            damage(&mut random, &mut value);
        }
        decode::<Message>(&value);
        decode::<SessionInfo>(&value);
        decode::<FormInfo>(&value);
        decode::<PermissionRequest>(&value);
        decode::<InboxItem>(&value);
        decode::<MeshNode>(&value);
        decode::<ModelInfo>(&value);
        decode::<AgentInfo>(&value);
        decode::<Project>(&value);
        decode::<FileDiff>(&value);
        decode::<GraphNode>(&value);
        decode::<GraphEdge>(&value);
        decode::<BlastRadius>(&value);
        decode::<VerifyResult>(&value);
        decode::<UsageLimits>(&value);
        decode::<ServerInfo>(&value);
        decode::<Event>(&value);
    });
}

#[test]
fn a_transcript_fetched_in_the_middle_ends_up_the_same() {
    seeds(300, |seed| {
        let mut random = Rng(seed);
        let id = random.pick(&SESSIONS).into();
        // Pieces of text live only in events, so a copy cannot hold them. A compaction that fails again
        // cannot be told from one that failed while the copy was on its way.
        let skipped = ["session.deleted", "session.compaction.failed"];
        let events: Vec<_> = (0..150)
            .map(|n| event(&mut random, n))
            .filter(|event| !event.kind.ends_with(".delta") && !skipped.contains(&event.kind.as_str()))
            .collect();
        let asked = random.below(events.len());
        let read = asked + random.below((events.len() - asked).min(12));
        let arrived = read + random.below((events.len() - read).min(12));
        let (mut server, mut app) = (opened(), opened());
        app.keep_transcripts(&[]);
        let mut copy = Vec::new();
        for (ix, event) in events.iter().enumerate() {
            if ix == asked {
                app.await_messages(&id);
            }
            if ix == read {
                copy = server.transcript(&id).map(|known| known.messages.clone()).unwrap_or_default();
            }
            if ix == arrived {
                app.set_messages(&id, std::mem::take(&mut copy), None);
            }
            server.apply(event);
            app.apply(event);
        }
        let ids = |store: &Store| {
            let messages = store.transcript(&id).map(|known| &known.messages[..]).unwrap_or_default();
            messages.iter().map(|message| message.id.clone()).collect::<Vec<_>>()
        };
        assert_eq!(ids(&server), ids(&app));
        let runs =
            |store: &Store| store.sessions.values().map(|known| (known.info.id.clone(), known.run)).collect::<Vec<_>>();
        assert_eq!(runs(&server), runs(&app));
        check(&app);
    });
}
