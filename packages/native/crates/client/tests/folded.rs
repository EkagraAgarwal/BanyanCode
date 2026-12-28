//! Pins what the store makes of a long event stream, so a faster store can be shown to do the same.
//!
//! The numbers were recorded from the store as it was before it was made faster. They also change
//! when `stress.rs` or a wire type's serialized form changes on purpose: record them again then.

use std::sync::Arc;

use banyan_client::stress::{self, Size};
use banyan_client::{Event, Store};
use serde_json::{Value, json};

const NOW: f64 = 1_767_225_600_000.0;

struct Digest(u64);

impl Digest {
    fn add(&mut self, text: &str) {
        for byte in text.bytes() {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
    }

    /// Key order depends on the features other crates turn on in serde_json, so it must not count.
    fn add_value(&mut self, value: &Value) {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<_> = map.keys().collect();
                keys.sort();
                for key in keys {
                    self.add(key);
                    self.add_value(&map[key]);
                }
            }
            Value::Array(items) => {
                self.add("[");
                items.iter().for_each(|item| self.add_value(item));
            }
            value => self.add(&value.to_string()),
        }
    }
}

fn digest(events: &[Event]) -> u64 {
    let mut store = stress::store(&stress::seed(Size::SMALL, NOW));
    let mut digest = Digest(0xcbf2_9ce4_8422_2325);
    for event in events {
        digest.add(&format!("{:?}", store.apply(event)));
        if event.kind == "session.created"
            && let Some(id) = event.str("sessionID")
        {
            store.set_messages(&id.into(), Vec::new(), None);
        }
    }
    add_store(&mut digest, &store);
    digest.0
}

fn add_store(digest: &mut Digest, store: &Store) {
    for (id, session) in &store.sessions {
        digest.add(&format!("{id} {:?} {}", session.run, session.last_activity));
        digest.add_value(&json!(session.info));
        if let Some(transcript) = store.transcript(id) {
            for (ix, message) in transcript.messages.iter().enumerate() {
                digest.add_value(&json!(message));
                assert_eq!(transcript.position(&message.id), Some(ix));
            }
        }
        digest.add_value(&json!(store.inbox.get(id)));
        digest.add(&format!("{:?}", store.context_used(id)));
        digest.add(&format!("{:?}", store.root_of(id).map(|root| &root.info.id)));
        for child in store.children(id) {
            digest.add(&child.info.id);
        }
    }
    for root in store.roots() {
        digest.add(&root.info.id);
    }
    digest.add_value(&json!([store.permissions, store.forms]));
}

/// The same events with fields dropped, given another shape, sent twice or skipped.
fn damaged(events: &[Event]) -> Vec<Event> {
    let odd =
        [Value::Null, json!(7), json!("text"), json!([1, "two"]), json!({ "id": "x", "type": "file" }), json!(true)];
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut below = |limit: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % limit as u64) as usize
    };
    let mut out = Vec::new();
    for event in events {
        let mut event = event.clone();
        match below(12) {
            0 => continue,
            1 => out.push(event.clone()),
            2..=5 => {
                let mut target = Arc::make_mut(&mut event.data);
                if below(2) == 0 {
                    let nested = ["content", "metadata", "tokens", "item", "model", "error", "input"];
                    if let Some(key) = nested.into_iter().find(|key| target.get(key).is_some()) {
                        target = &mut target[key];
                    }
                }
                if let Value::Object(map) = target {
                    let mut keys: Vec<String> = map.keys().filter(|key| *key != "sessionID").cloned().collect();
                    keys.sort();
                    if !keys.is_empty() {
                        let key = &keys[below(keys.len())];
                        match below(odd.len() + 1) {
                            0 => drop(map.remove(key)),
                            pick => map[key] = odd[pick - 1].clone(),
                        }
                    }
                }
            }
            _ => {}
        }
        out.push(event);
    }
    out
}

/// Kinds the made-up stream has none of, in good and bad shapes.
fn others() -> Vec<Event> {
    let session = &*stress::session_id(0);
    let file = json!({ "file": "a.ts", "patch": "+x", "additions": 1, "deletions": 0, "status": "modified" });
    let kinds = [
        ("session.metadata.updated", json!({ "metadata": { "a": [2, null], "b": 1 } })),
        ("session.metadata.updated", json!({ "metadata": 5 })),
        ("session.renamed", json!({ "title": "Another title" })),
        ("session.viewed", json!({ "idle": 5.0 })),
        ("session.agent.selected", json!({ "agent": "coder" })),
        ("session.model.selected", json!({ "model": { "id": "m", "providerID": "p", "variant": "default" } })),
        ("session.model.selected", json!({ "model": { "id": "m" } })),
        ("session.instructions.updated", json!({ "text": "Read this", "delta": { "AGENTS.md": "x", "b": 1 } })),
        ("session.moved", json!({ "location": { "directory": "/elsewhere" }, "projectID": "other" })),
        ("session.moved", json!({ "location": {} })),
        ("session.skill.activated", json!({ "name": "review" })),
        ("session.shell.started", json!({ "shell": { "id": "sh_1", "command": "ls", "status": "running" } })),
        (
            "session.shell.ended",
            json!({
                "shell": { "id": "sh_1", "command": "ls", "status": "exited", "exit": 0 },
                "output": { "output": "a\nb", "truncated": false },
            }),
        ),
        ("session.shell.ended", json!({ "shell": { "id": "sh_2" }, "output": "text" })),
        ("session.compaction.started", json!({ "reason": "auto" })),
        ("session.compaction.delta", json!({ "text": "Some " })),
        ("session.compaction.ended", json!({ "text": "Some words" })),
        ("session.compaction.failed", json!({ "reason": "manual" })),
        ("session.revert.staged", json!({ "revert": { "messageID": "msg_seed_0000_000012", "files": [file] } })),
        ("session.revert.staged", json!({ "revert": { "files": 1 } })),
        ("session.revert.committed", json!({ "to": "msg_seed_0000_000012" })),
        ("session.synthetic", json!({ "text": "note", "description": "why" })),
        ("session.forked", json!({ "parentID": session })),
        (
            "form.created",
            json!({ "form": {
                "id": "frm_1", "sessionID": session, "title": "Pick",
                "fields": [{ "key": "a", "type": "select", "options": [{ "value": "1", "label": "One" }], "default": [1] }],
            } }),
        ),
        ("form.created", json!({ "form": { "id": 4 } })),
        ("rpc.banyancode.mesh", json!({ "nodes": [1, 2] })),
        ("vcs.branch.updated", json!({})),
        ("mcp.changed", json!(null)),
    ];
    let mut events = Vec::new();
    for (ix, (kind, mut data)) in kinds.into_iter().enumerate() {
        if let Value::Object(map) = &mut data {
            let id = if kind == "session.forked" { "ses_fork" } else { session };
            map.insert("sessionID".into(), id.into());
        }
        events.push(Event {
            id: format!("evt_other_{ix}"),
            kind: kind.into(),
            created: NOW + ix as f64,
            data: Arc::new(data),
            location: None,
        });
    }
    events
}

#[test]
fn the_stream_folds_to_the_recorded_state() {
    let events = stress::events(Size::SMALL, NOW);
    assert_eq!(digest(&events), 5_800_180_425_062_626_501);
}

#[test]
fn damaged_and_rare_events_fold_to_the_recorded_state() {
    let mut events = damaged(&stress::events(Size::SMALL, NOW));
    events.extend(others());
    events.extend(damaged(&others()));
    assert_eq!(digest(&events), 15_056_454_639_350_461_676);
}
