//! Times the store on a very large made-up session and counts what it holds.
//!
//! `cargo run --release --locked -p banyan-client --example timings [small|large|huge]`

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;
use std::hint::black_box;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use banyan_client::stress::{self, Size};
use banyan_client::{Event, Id, Message, MessageBody, Part, Store, ToolContent, ToolState};
use serde_json::json;

struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static CALLS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to the system allocator unchanged; only sizes are counted.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        HELD.fetch_add(layout.size(), Relaxed);
        CALLS.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        HELD.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        HELD.fetch_add(size, Relaxed);
        HELD.fetch_sub(layout.size(), Relaxed);
        CALLS.fetch_add(1, Relaxed);
        unsafe { System.realloc(pointer, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const NOW: f64 = 1_767_225_600_000.0;

/// Prints the fastest and the middle run. `ready` is not timed, and neither is dropping.
fn time<S, R>(name: &str, runs: usize, mut ready: impl FnMut() -> S, mut run: impl FnMut(&mut S) -> R) {
    let mut calls = 0;
    let mut times: Vec<f64> = (0..runs)
        .map(|_| {
            let mut state = ready();
            let before = CALLS.load(Relaxed);
            let start = Instant::now();
            let result = black_box(run(&mut state));
            let time = start.elapsed().as_secs_f64() * 1e6;
            calls = CALLS.load(Relaxed) - before;
            drop((result, state));
            time
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!("{name:<44} {:>12.1} {:>12.1} {calls:>10}", times[0], times[runs / 2]);
}

fn event(kind: &str, data: serde_json::Value) -> Event {
    Event { id: "evt_1".into(), kind: kind.into(), created: NOW, data: Arc::new(data), location: None }
}

/// The open tree, parents first, walked the way the app does it.
fn family(store: &Store, root: &Id) -> Vec<Id> {
    let mut family = vec![root.clone()];
    let mut ix = 0;
    while ix < family.len() {
        let children: Vec<Id> = store.children(&family[ix]).iter().map(|child| child.info.id.clone()).collect();
        family.extend(children);
        ix += 1;
    }
    family
}

fn digest(store: &Store) -> u64 {
    let mut hasher = DefaultHasher::new();
    for session in store.sessions.values() {
        hasher.write(json!([session.info, format!("{:?}", session.run)]).to_string().as_bytes());
        let transcript = store.transcript(&session.info.id);
        for message in transcript.iter().flat_map(|transcript| &transcript.messages) {
            hasher.write(json!(message).to_string().as_bytes());
        }
    }
    hasher.finish()
}

fn held<R>(name: &str, make: impl FnOnce() -> R) -> R {
    let before = HELD.load(Relaxed);
    let result = make();
    println!("{name:<44} {:>12.2} MB", (HELD.load(Relaxed) as f64 - before as f64) / 1e6);
    result
}

/// Bytes the text of every message takes, with nothing around it.
fn text_bytes(store: &Store) -> [usize; 3] {
    let (mut prose, mut outputs, mut raw) = (0, 0, 0);
    for message in store.transcripts.values().flat_map(|transcript| &transcript.messages) {
        match &message.body {
            MessageBody::User { text, .. } | MessageBody::Synthetic { text, .. } => prose += text.len(),
            MessageBody::Assistant(assistant) => {
                for part in &assistant.content {
                    match part {
                        Part::Text { text } | Part::Reasoning { text, .. } => prose += text.len(),
                        Part::Tool(tool) => {
                            raw += tool.state.input().map_or(0, |value| value.to_string().len());
                            raw += tool.state.metadata().map_or(0, |value| value.to_string().len());
                            if let ToolState::Completed { content, .. } | ToolState::Error { content, .. } = &tool.state
                            {
                                outputs += content
                                    .iter()
                                    .map(|part| if let ToolContent::Text { text } = part { text.len() } else { 0 })
                                    .sum::<usize>();
                            }
                        }
                        Part::Unknown => {}
                    }
                }
            }
            _ => {}
        }
    }
    [prose, outputs, raw]
}

fn main() {
    let name = std::env::args().nth(1).unwrap_or_else(|| "large".to_owned());
    let Some(size) = Size::named(&name) else {
        eprintln!("Sizes are small, large and huge.");
        std::process::exit(2);
    };
    let runs = if name == "huge" { 5 } else { 15 };
    let seed = stress::seed(size, NOW);
    let events = stress::events(size, NOW);
    println!("{name}: {} agents, {} other sessions, {} live events", size.agents, size.sessions, events.len());
    println!("{:<44} {:>12} {:>12} {:>10}", "", "min us", "median us", "allocs");

    let lines: Vec<String> = events
        .iter()
        .map(|event| {
            json!({
                "id": event.id, "type": event.kind, "created": event.created,
                "data": &*event.data, "location": event.location,
            })
            .to_string()
        })
        .collect();
    time(
        "decode every event from text",
        runs,
        || (),
        |()| lines.iter().map(|line| serde_json::from_str::<Event>(line)).collect::<Result<Vec<_>, _>>(),
    );
    drop(lines);
    time("fold every event", runs, || stress::store(&seed), |store| stress::play(store, &events));

    let whole: Vec<Event> = events.iter().filter(|event| !event.kind.ends_with(".delta")).cloned().collect();
    let name = format!("fold the {} events that are not deltas", whole.len());
    time(&name, runs, || stress::store(&seed), |store| stress::play(store, &whole));
    drop(whole);

    let (lead, transcript) = &seed.messages[0];
    let part = |kind: &str, ordinal: usize, extra: &str| {
        event(
            &format!("session.{kind}"),
            json!({ "sessionID": lead, "assistantMessageID": "msg_long", "ordinal": ordinal, "id": extra, "delta": "two words " }),
        )
    };
    let long = |parts: usize| {
        let mut store = stress::store(&seed);
        store.apply(&part("step.started", 0, ""));
        for ordinal in 0..parts {
            store.apply(&part("text.started", ordinal, ""));
            store.apply(&part("tool.input.started", 0, &format!("call_{ordinal}")));
        }
        store
    };
    let delta = part("text.delta", 0, "");
    let repeat = |store: &mut Store, event: &Event| (0..10_000).map(|_| store.apply(event).len()).sum::<usize>();
    time("10000 text deltas, short message", runs, || long(1), |store| repeat(store, &delta));
    let delta = part("text.delta", 199, "");
    time("10000 text deltas, message of 400 parts", runs, || long(200), |store| repeat(store, &delta));
    let delta = part("tool.input.delta", 0, "call_199");
    time("10000 tool input deltas, 400 parts", runs, || long(200), |store| repeat(store, &delta));

    let output = "a line of output that a build prints\n".repeat(30_000);
    let done = event(
        "session.tool.success",
        json!({
            "sessionID": lead, "assistantMessageID": "msg_long", "id": "call_0",
            "content": [{ "type": "text", "text": output }], "metadata": { "exit": 0, "output": output },
        }),
    );
    time("one tool result with 2 MB of output", runs * 4, || long(1), |store| store.apply(&done));

    time(
        "set_messages, one agent",
        runs * 4,
        || (Store::default(), transcript.clone()),
        |(store, messages)| store.set_messages(lead, std::mem::take(messages), None),
    );
    let whole: Vec<Message> = seed.messages.iter().flat_map(|(_, messages)| messages.iter().cloned()).collect();
    println!("  (the next one joins {} messages)", whole.len());
    time(
        "prepend_messages, a page of 100",
        runs * 4,
        || {
            let mut store = Store::default();
            store.set_messages(lead, whole[100..].to_vec(), None);
            (store, whole[..100].to_vec())
        },
        |(store, page)| store.prepend_messages(lead, std::mem::take(page), None),
    );
    drop(whole);

    let mut store = stress::store(&seed);
    let ids: Vec<Id> = store.sessions.keys().cloned().collect();
    time("roots", runs * 20, || (), |()| store.roots().len());
    time("children of the lead", runs * 20, || (), |()| store.children(lead).len());
    time("family", runs * 20, || (), |()| store.family(lead));
    time("walk the open tree", runs * 20, || (), |()| family(&store, lead));
    time("root_of for every session", runs * 20, || (), |()| ids.iter().filter_map(|id| store.root_of(id)).count());
    time(
        "context_used, every agent",
        runs * 20,
        || (),
        |()| seed.messages.iter().filter_map(|(id, _)| store.context_used(id)).count(),
    );
    let active: Vec<String> = (0..size.agents).map(|agent| stress::session_id(agent).to_string()).collect();
    time(
        "set_active on and off",
        runs * 20,
        || (),
        |()| {
            store.set_active(&active);
            store.set_active(&[]);
        },
    );
    drop(store);

    let mut store = held("held by the store before the stream", || stress::store(&seed));
    held("more after the stream", || stress::play(&mut store, &events));
    let [prose, outputs, raw] = text_bytes(&store).map(|bytes| bytes as f64 / 1e6);
    println!("  plain text {prose:.2} MB, tool output {outputs:.2} MB, tool input and metadata {raw:.2} MB");
    println!("digest of the final store {:016x}", digest(&store));
}
