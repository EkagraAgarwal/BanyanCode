//! The store fed with event sequences shaped like the server's (`packages/schema/src/session-event.ts`).
//!
//! Ignored tests are store bugs: they assert what the server's projector
//! (`core/src/session/message-updater.ts`) does, so a refetch would disagree with the live view.

use std::sync::Arc;

use banyan_client::store::{RunState, Transcript};
use banyan_client::{Assistant, Change, Event, Message, MessageBody, Outcome, Part, SessionInfo, Store, ToolState};
use serde_json::{Value, json};

struct Feed {
    store: Store,
    next: u32,
}

impl Feed {
    /// A store with one opened, empty session `ses_1`.
    fn new() -> Self {
        let mut feed = Feed { store: Store::default(), next: 0 };
        feed.create("ses_1", None);
        feed.store.set_messages(&"ses_1".into(), Vec::new(), None);
        feed
    }

    fn create(&mut self, id: &str, parent: Option<&str>) -> Vec<Change> {
        let mut data = json!({
            "sessionID": id, "projectID": "prj", "location": { "directory": "/repo" },
            "slug": "slug", "version": "1",
        });
        if let Some(parent) = parent {
            data["parentID"] = parent.into();
        }
        self.send("session.created", data)
    }

    fn send(&mut self, kind: &str, data: Value) -> Vec<Change> {
        self.next += 1;
        self.store.apply(&Event {
            id: format!("evt_{}", self.next),
            kind: kind.into(),
            created: f64::from(self.next),
            data: Arc::new(data),
            location: None,
        })
    }

    /// A `session.*` event of `ses_1`.
    fn session(&mut self, kind: &str, mut data: Value) -> Vec<Change> {
        data["sessionID"] = "ses_1".into();
        self.send(&format!("session.{kind}"), data)
    }

    /// An event inside the assistant message `message`.
    fn step(&mut self, kind: &str, message: &str, mut data: Value) -> Vec<Change> {
        data["assistantMessageID"] = message.into();
        self.session(kind, data)
    }

    fn start_step(&mut self, message: &str) -> Vec<Change> {
        let model = json!({ "id": "m", "providerID": "p" });
        self.step("step.started", message, json!({ "agent": "build", "model": model, "started": 1 }))
    }

    fn enqueue(&mut self, id: &str, text: &str, delivery: &str) -> Vec<Change> {
        let item = json!({ "type": "user", "payload": { "text": text }, "delivery": delivery });
        self.session("inbox.enqueued", json!({ "inboxID": id, "item": item }))
    }

    fn run(&self) -> RunState {
        self.store.session("ses_1").unwrap().run
    }

    fn transcript(&self) -> &Transcript {
        self.store.transcript("ses_1").unwrap()
    }

    fn content(&self, message: &str) -> &[Part] {
        match &self.transcript().get(message).unwrap().body {
            MessageBody::Assistant(assistant) => &assistant.content,
            other => panic!("not an assistant message: {other:?}"),
        }
    }

    fn ids(&self) -> Vec<&str> {
        self.transcript().messages.iter().map(|message| &*message.id).collect()
    }
}

#[test]
fn a_whole_turn() {
    let mut feed = Feed::new();
    assert_eq!(feed.enqueue("msg_u", "do it", "steer"), [Change::Inbox("ses_1".into())]);
    assert_eq!(feed.store.inbox["ses_1"][0].text(), "do it");
    feed.session("execution.started", json!({}));
    assert_eq!(feed.run(), RunState::Thinking);

    assert_eq!(
        feed.session("inbox.delivered", json!({ "inboxID": "msg_u" })),
        [Change::Inbox("ses_1".into()), Change::Transcript("ses_1".into())]
    );
    assert!(feed.store.inbox["ses_1"].is_empty());
    assert!(matches!(&feed.transcript().get("msg_u").unwrap().body, MessageBody::User { text, .. } if text == "do it"));

    feed.start_step("msg_a");
    feed.step("reasoning.started", "msg_a", json!({ "ordinal": 0 }));
    feed.step("reasoning.delta", "msg_a", json!({ "ordinal": 0, "delta": "hm" }));
    feed.step("reasoning.ended", "msg_a", json!({ "ordinal": 0, "text": "hmm" }));
    feed.step("text.started", "msg_a", json!({ "ordinal": 0 }));
    assert_eq!(feed.run(), RunState::Writing);
    feed.step("text.delta", "msg_a", json!({ "ordinal": 0, "delta": "Hel" }));
    let changes = feed.step("text.delta", "msg_a", json!({ "ordinal": 0, "delta": "lo" }));
    assert_eq!(changes, [Change::Message { session: "ses_1".into(), message: "msg_a".into() }]);
    assert!(matches!(&feed.content("msg_a")[1], Part::Text { text } if text == "Hello"));

    for (id, name) in [("call_1", "read"), ("call_2", "shell")] {
        feed.step("tool.input.started", "msg_a", json!({ "id": id, "name": name }));
        assert_eq!(feed.run(), RunState::Working);
        feed.step("tool.input.delta", "msg_a", json!({ "id": id, "delta": "{\"a\"" }));
        feed.step("tool.input.ended", "msg_a", json!({ "id": id, "text": "{\"a\":1}" }));
        feed.step("tool.called", "msg_a", json!({ "id": id, "input": { "a": 1 }, "executed": false }));
    }
    let content = json!([{ "type": "text", "text": "done" }]);
    feed.step("tool.success", "msg_a", json!({ "id": "call_1", "content": content, "executed": true }));
    let error = json!({ "type": "tool.error", "message": "boom" });
    feed.step("tool.failed", "msg_a", json!({ "id": "call_2", "error": error, "executed": true }));
    assert_eq!(feed.run(), RunState::Thinking);
    let Part::Tool(ok) = &feed.content("msg_a")[2] else { panic!("no tool") };
    assert_eq!(ok.state.text(), "done");
    assert_eq!(ok.state.input(), Some(&json!({ "a": 1 })));
    let Part::Tool(failed) = &feed.content("msg_a")[3] else { panic!("no tool") };
    assert!(matches!(&failed.state, ToolState::Error { error, .. } if error.message == "boom"));

    let tokens = json!({ "input": 1, "output": 2, "reasoning": 0, "cache": { "read": 0, "write": 0 } });
    feed.step("step.ended", "msg_a", json!({ "finish": "stop", "cost": 0.5, "tokens": tokens, "files": ["a.rs"] }));
    feed.session("execution.succeeded", json!({}));
    assert_eq!(feed.run(), RunState::Idle);
    assert_eq!(feed.store.session("ses_1").unwrap().info.outcome, Some(Outcome::Succeeded));
    let MessageBody::Assistant(assistant) = &feed.transcript().get("msg_a").unwrap().body else {
        panic!("no assistant")
    };
    assert_eq!(assistant.cost, Some(0.5));
    assert_eq!(assistant.snapshot.as_ref().unwrap().files, ["a.rs"]);
    let last = feed.transcript().messages.last().unwrap();
    assert!(matches!(last.body, MessageBody::Idle { outcome: Some(Outcome::Succeeded), .. }));
    assert_eq!(feed.ids(), ["msg_u", "msg_a", &*last.id]);
}

#[test]
fn inbox_items_change_and_cancel() {
    let mut feed = Feed::new();
    feed.enqueue("msg_1", "one", "steer");
    feed.session("inbox.delivery.changed", json!({ "inboxID": "msg_1", "delivery": "queue" }));
    assert_eq!(feed.store.inbox["ses_1"][0].delivery, "queue");
    feed.session("inbox.cancelled", json!({ "inboxID": "msg_1" }));
    assert!(feed.store.inbox["ses_1"].is_empty());
    assert!(feed.ids().is_empty());
}

#[test]
fn an_inbox_item_already_listed_is_not_listed_twice() {
    let mut feed = Feed::new();
    feed.enqueue("inb_1", "one", "queue");
    feed.enqueue("inb_2", "two", "queue");
    feed.enqueue("inb_1", "one", "steer");
    let items: Vec<_> = feed.store.inbox["ses_1"].iter().map(|item| (&*item.id, item.delivery.as_str())).collect();
    assert_eq!(items, [("inb_1", "steer"), ("inb_2", "queue")]);
}

#[test]
fn revert_is_staged_cleared_and_committed() {
    let mut feed = Feed::new();
    for id in ["msg_1", "msg_2"] {
        feed.enqueue(id, id, "steer");
        feed.session("inbox.delivered", json!({ "inboxID": id }));
    }
    let staged = |feed: &Feed| feed.store.session("ses_1").unwrap().info.revert.clone();
    feed.session("revert.staged", json!({ "revert": { "messageID": "msg_2", "files": [] } }));
    assert_eq!(staged(&feed).unwrap().message, "msg_2");
    feed.session("revert.cleared", json!({}));
    assert!(staged(&feed).is_none());
    assert_eq!(feed.ids(), ["msg_1", "msg_2"]);

    feed.session("revert.staged", json!({ "revert": { "messageID": "msg_2" } }));
    feed.session("revert.committed", json!({ "to": "msg_2" }));
    assert!(staged(&feed).is_none());
    assert_eq!(feed.ids(), ["msg_1"]);
    assert!(feed.transcript().get("msg_2").is_none());
}

#[test]
fn subagents_form_a_tree() {
    let mut feed = Feed::new();
    assert_eq!(feed.create("ses_2", Some("ses_1")), [Change::Sessions]);
    feed.create("ses_3", Some("ses_2"));
    let ids: Vec<_> = feed.store.children("ses_1").iter().map(|child| child.info.id.to_string()).collect();
    assert_eq!(ids, ["ses_2"]);
    assert_eq!(&*feed.store.root_of("ses_3").unwrap().info.id, "ses_1");
    assert_eq!(feed.store.roots().len(), 1);

    feed.send("session.execution.started", json!({ "sessionID": "ses_3" }));
    assert!(feed.store.session("ses_3").unwrap().run.is_live());
    assert_eq!(feed.run(), RunState::Idle);
    let error = json!({ "type": "provider", "message": "no" });
    feed.send("session.execution.failed", json!({ "sessionID": "ses_3", "error": error }));
    assert_eq!(feed.store.session("ses_3").unwrap().run, RunState::Failed);
    // A transcript nobody opened stays unloaded.
    assert!(feed.store.transcript("ses_3").is_none());

    feed.send("session.deleted", json!({ "sessionID": "ses_3" }));
    assert!(feed.store.session("ses_3").is_none());
}

#[test]
fn a_family_lists_parents_before_children() {
    let mut feed = Feed::new();
    let walk = |store: &Store, id: &str| {
        let mut family: Vec<banyan_client::Id> = vec![id.into()];
        let mut ix = 0;
        while ix < family.len() {
            let children: Vec<_> = store.children(&family[ix]).iter().map(|child| child.info.id.clone()).collect();
            family.extend(children.into_iter().filter(|child| !family.contains(child)).collect::<Vec<_>>());
            ix += 1;
        }
        family
    };
    // Children arrive before their parents and out of order.
    for (id, parent) in [
        ("d", "b"),
        ("a", "ses_1"),
        ("e", "a"),
        ("b", "ses_1"),
        ("f", "d"),
        ("c", "ses_1"),
        ("g", "a"),
        ("x", "y"),
        ("y", "z"),
        ("z", "x"),
        ("self", "self"),
        ("orphan", "gone"),
    ] {
        feed.create(id, Some(parent));
    }
    feed.store.sessions.get_mut("c").unwrap().info.time.created = 0.0;
    let ids = |family: &[banyan_client::Id]| family.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(" ");
    assert_eq!(ids(&feed.store.family(&"ses_1".into())), "ses_1 c a b e g d f");
    for id in ["ses_1", "a", "f", "x", "y", "self", "orphan", "gone", "unknown"] {
        assert_eq!(ids(&feed.store.family(&id.into())), ids(&walk(&feed.store, id)), "family of {id}");
    }
}

#[test]
fn permissions_are_asked_and_replied() {
    let mut feed = Feed::new();
    let request = json!({ "id": "per_1", "sessionID": "ses_1", "action": "shell", "resources": ["ls"] });
    assert_eq!(feed.send("permission.asked", request.clone()), [Change::Permissions]);
    feed.send("permission.asked", request);
    assert_eq!(feed.store.permissions.len(), 1);
    feed.send("permission.replied", json!({ "sessionID": "ses_1", "requestID": "per_1", "reply": "once" }));
    assert!(feed.store.permissions.is_empty());
}

#[test]
fn only_listed_sessions_run_after_a_reconnect() {
    let mut feed = Feed::new();
    for id in ["ses_2", "ses_3", "ses_4"] {
        feed.create(id, None);
    }
    feed.store.set_active(&["ses_1".into(), "ses_2".into(), "ses_9".into()]);
    feed.store.sessions.get_mut("ses_2").unwrap().run = RunState::Working;
    feed.store.sessions.get_mut("ses_4").unwrap().info.outcome = Some(Outcome::Failed);
    feed.store.sessions.get_mut("ses_4").unwrap().run = RunState::Writing;
    feed.store.set_active(&["ses_2".into(), "ses_3".into(), "ses_3".into()]);
    let runs: Vec<_> = feed.store.sessions.values().map(|session| session.run).collect();
    assert_eq!(runs, [RunState::Idle, RunState::Working, RunState::Thinking, RunState::Failed]);
}

#[test]
fn a_retry_is_shown_until_the_step_fails() {
    let mut feed = Feed::new();
    feed.start_step("msg_a");
    let error = json!({ "type": "provider", "message": "overloaded" });
    feed.step("retry.scheduled", "msg_a", json!({ "attempt": 2, "at": 99, "error": error }));
    assert_eq!(feed.run(), RunState::Retrying);
    feed.step("step.failed", "msg_a", json!({ "error": error }));
    let MessageBody::Assistant(assistant) = &feed.transcript().get("msg_a").unwrap().body else {
        panic!("no assistant")
    };
    assert!(assistant.retry.is_none());
    assert_eq!(assistant.error.as_ref().unwrap().message, "overloaded");
}

#[test]
fn a_restarted_step_keeps_its_content() {
    let mut feed = Feed::new();
    feed.start_step("msg_a");
    feed.step("text.started", "msg_a", json!({ "ordinal": 0 }));
    feed.step("text.ended", "msg_a", json!({ "ordinal": 0, "text": "kept" }));
    feed.start_step("msg_a");
    assert_eq!(feed.content("msg_a").len(), 1);
}

#[test]
fn a_tool_that_reports_after_the_end_does_not_restart_the_run() {
    for (end, reason, rest) in [
        ("execution.interrupted", "user", RunState::Interrupted),
        ("execution.interrupted", "shutdown", RunState::Interrupted),
        ("execution.succeeded", "", RunState::Idle),
    ] {
        let mut feed = Feed::new();
        feed.session("execution.started", json!({}));
        feed.start_step("msg_a");
        feed.step("tool.input.started", "msg_a", json!({ "id": "call_1", "name": "shell" }));
        feed.session(end, json!({ "reason": reason }));
        feed.step("tool.failed", "msg_a", json!({ "id": "call_1", "error": { "type": "x", "message": "stopped" } }));
        assert_eq!(feed.run(), rest);
        assert!(matches!(&feed.content("msg_a")[0], Part::Tool(tool) if !tool.state.is_live()));
        feed.start_step("msg_b");
        assert_eq!(feed.run(), RunState::Thinking);
    }
}

#[test]
fn a_run_joined_in_the_middle_shows_as_running() {
    let mut feed = Feed::new();
    feed.step("tool.called", "msg_a", json!({ "id": "call_1", "input": {} }));
    assert_eq!(feed.run(), RunState::Working);
}

#[test]
fn a_shutdown_interruption_adds_no_message() {
    let mut feed = Feed::new();
    feed.session("execution.interrupted", json!({ "reason": "shutdown" }));
    assert!(feed.ids().is_empty());
}

#[test]
fn an_interrupted_retry_is_cleared() {
    let mut feed = Feed::new();
    feed.start_step("msg_a");
    let error = json!({ "type": "provider", "message": "overloaded" });
    feed.step("retry.scheduled", "msg_a", json!({ "attempt": 1, "at": 99, "error": error }));
    feed.session("execution.interrupted", json!({ "reason": "user" }));
    let MessageBody::Assistant(assistant) = &feed.transcript().get("msg_a").unwrap().body else {
        panic!("no assistant")
    };
    assert!(assistant.retry.is_none());
}

#[test]
fn a_start_the_fetched_transcript_already_shows_adds_no_part() {
    let mut feed = Feed::new();
    let page = json!([{ "id": "msg_a", "type": "assistant", "content": [
        { "type": "reasoning", "text": "", "time": { "created": 2 } },
        { "type": "text", "text": "" },
        { "type": "tool", "id": "call_1", "name": "read", "time": { "created": 4 }, "state": { "status": "streaming" } },
    ] }]);
    feed.store.set_messages(&"ses_1".into(), serde_json::from_value(page).unwrap(), None);
    feed.step("reasoning.started", "msg_a", json!({ "ordinal": 0 }));
    feed.step("text.started", "msg_a", json!({ "ordinal": 0 }));
    feed.step("tool.input.started", "msg_a", json!({ "id": "call_1", "name": "read" }));
    assert_eq!(feed.content("msg_a").len(), 3);

    feed.step("text.started", "msg_a", json!({ "ordinal": 1 }));
    feed.step("text.delta", "msg_a", json!({ "ordinal": 1, "delta": "next" }));
    feed.step("tool.input.started", "msg_a", json!({ "id": "call_1", "name": "read" }));
    assert_eq!(feed.content("msg_a")[3], Part::Text { text: "next".into() });
    assert_eq!(feed.content("msg_a").len(), 5);
}

#[test]
fn a_started_text_the_copy_holds_is_restarted_rather_than_doubled() {
    let mut feed = Feed::new();
    let page = json!([{ "id": "msg_a", "type": "assistant", "content": [{ "type": "text", "text": "Hello" }] }]);
    feed.store.set_messages(&"ses_1".into(), serde_json::from_value(page).unwrap(), None);
    let text = |feed: &Feed| match &feed.content("msg_a")[0] {
        Part::Text { text } => text.clone(),
        other => panic!("not text: {other:?}"),
    };
    feed.step("text.started", "msg_a", json!({ "ordinal": 0 }));
    assert!(text(&feed).len() <= "Hello".len(), "after text.started: {:?}", text(&feed));
    feed.step("text.delta", "msg_a", json!({ "ordinal": 0, "delta": "Hel" }));
    assert!(text(&feed).len() <= "Hello".len(), "after the first delta: {:?}", text(&feed));
    feed.step("text.delta", "msg_a", json!({ "ordinal": 0, "delta": "lo" }));
    assert_eq!(text(&feed), "Hello");
}

#[test]
fn a_repeated_tool_call_id_in_a_later_attempt_adds_a_new_part() {
    let mut feed = Feed::new();
    feed.start_step("msg_a");
    feed.step("tool.input.started", "msg_a", json!({ "id": "call_1", "name": "read" }));
    feed.step("tool.input.ended", "msg_a", json!({ "id": "call_1", "text": "{}" }));
    feed.step("tool.called", "msg_a", json!({ "id": "call_1", "input": {}, "executed": false }));
    feed.step("tool.success", "msg_a", json!({ "id": "call_1", "content": [], "executed": true }));
    assert_eq!(feed.content("msg_a").len(), 1);
    feed.step("tool.input.started", "msg_a", json!({ "id": "call_1", "name": "read" }));
    assert_eq!(feed.content("msg_a").len(), 2);
    let Part::Tool(first) = &feed.content("msg_a")[0] else { panic!("no first tool") };
    assert!(matches!(first.state, ToolState::Completed { .. }), "the old part stays: {first:?}");
    let Part::Tool(second) = &feed.content("msg_a")[1] else { panic!("no second tool") };
    assert!(matches!(second.state, ToolState::Streaming { .. }), "the new attempt streams: {second:?}");
}

#[test]
fn compaction_takes_its_input_id() {
    let mut feed = Feed::new();
    feed.session("compaction.started", json!({ "reason": "manual", "inputID": "msg_c" }));
    assert_eq!(feed.ids(), ["msg_c"]);
}

#[test]
fn events_that_overtake_the_fetched_transcript_are_kept() {
    let mut feed = Feed::new();
    let id = "ses_1".into();
    feed.enqueue("inb_1", "do it", "queue");
    feed.store.keep_transcripts(&[]);
    feed.session("inbox.delivered", json!({ "inboxID": "inb_1" }));
    feed.start_step("msg_a");
    feed.step("tool.input.started", "msg_a", json!({ "id": "call_1", "name": "read" }));
    feed.step("tool.called", "msg_a", json!({ "id": "call_1", "input": {} }));
    feed.step("tool.success", "msg_a", json!({ "id": "call_1", "content": [], "metadata": {} }));
    feed.step("text.started", "msg_a", json!({ "ordinal": 0 }));
    feed.step("text.delta", "msg_a", json!({ "ordinal": 0, "delta": "Hel" }));
    assert!(feed.store.transcript("ses_1").is_none());

    // The server read its copy when only the step had started.
    let copy = json!([{ "id": "msg_a", "type": "assistant", "content": [] }]);
    feed.store.set_messages(&id, serde_json::from_value(copy).unwrap(), None);
    feed.step("text.delta", "msg_a", json!({ "ordinal": 0, "delta": "lo" }));
    assert!(matches!(feed.content("msg_a"), [Part::Tool(tool), Part::Text { text }]
        if text == "Hello" && matches!(tool.state, ToolState::Completed { .. })));
    assert!(feed.transcript().get("inb_1").is_some());
    assert!(feed.store.inbox["ses_1"].is_empty());

    // A reconnect drops the replay buffer, and an empty answer then shows nothing.
    feed.store.keep_transcripts(&[]);
    feed.store.set_messages(&id, Vec::new(), None);
    assert!(feed.transcript().messages.is_empty());
}

#[test]
fn a_tool_that_finishes_during_a_load_does_not_stay_running() {
    let mut feed = Feed::new();
    feed.start_step("msg_a");
    feed.step("tool.input.started", "msg_a", json!({ "id": "call_1", "name": "read" }));
    feed.step("tool.input.ended", "msg_a", json!({ "id": "call_1", "text": "{}" }));
    feed.step("tool.called", "msg_a", json!({ "id": "call_1", "input": {}, "executed": false }));
    assert_eq!(feed.run(), RunState::Working);
    // The copy being fetched was read before the tool answered, so it still shows it running.
    let running = feed.transcript().get("msg_a").unwrap().clone();
    feed.step("tool.success", "msg_a", json!({ "id": "call_1", "content": [], "executed": true }));
    feed.store.set_messages(&"ses_1".into(), vec![running], None);
    let Part::Tool(tool) = &feed.content("msg_a")[0] else { panic!("no tool") };
    assert!(matches!(tool.state, ToolState::Completed { .. }), "tool settled as: {tool:?}");
}

#[test]
fn reconnecting_and_refetching_shows_nothing_twice() {
    let mut feed = Feed::new();
    feed.enqueue("msg_u", "do it", "steer");
    feed.session("inbox.delivered", json!({ "inboxID": "msg_u" }));
    feed.start_step("msg_a");
    feed.step("text.started", "msg_a", json!({ "ordinal": 0 }));
    feed.step("text.delta", "msg_a", json!({ "ordinal": 0, "delta": "hi" }));
    let page = feed.transcript().messages.clone();
    feed.store.keep_transcripts(&["ses_1".into()]);
    feed.store.set_messages(&"ses_1".into(), page.clone(), None);
    feed.store.set_messages(&"ses_1".into(), page, None);
    assert_eq!(feed.ids(), ["msg_u", "msg_a"]);
    assert!(matches!(&feed.content("msg_a")[0], Part::Text { text } if text == "hi"));
}

#[test]
fn an_unknown_event_leaves_the_rest_of_the_stream_alone() {
    let mut feed = Feed::new();
    feed.session("from_the_future", json!({ "anything": 1 }));
    feed.enqueue("msg_u", "do it", "steer");
    feed.session("inbox.delivered", json!({ "inboxID": "msg_u" }));
    assert_eq!(feed.ids(), ["msg_u"]);
    feed.send("brand.new.thing", json!({}));
    feed.start_step("msg_a");
    assert_eq!(feed.ids(), ["msg_u", "msg_a"]);
}

#[test]
fn a_shell_already_listed_keeps_running_until_it_ends() {
    let mut feed = Feed::new();
    let shell = |status: &str| json!({ "shell": { "id": "sh_1", "command": "ls", "status": status, "exit": 0 } });
    feed.session("shell.started", shell("running"));
    feed.session("shell.started", shell("running"));
    assert_eq!(feed.transcript().messages.len(), 1);
    assert_eq!(feed.transcript().messages[0].time.completed, None);
    feed.session("shell.ended", shell("exited"));
    assert_eq!(feed.transcript().messages[0].time.completed, Some(4.0));
}

#[test]
fn an_instructions_update_is_listed() {
    let mut feed = Feed::new();
    feed.session("instructions.updated", json!({ "delta": {}, "text": "new rules" }));
    assert!(matches!(
        feed.transcript().messages.first().map(|message| &message.body),
        Some(MessageBody::System { .. })
    ));
}

#[test]
fn a_moved_session_changes_directory() {
    let mut feed = Feed::new();
    feed.session("moved", json!({ "location": { "directory": "/other" }, "projectID": "prj" }));
    assert_eq!(feed.store.session("ses_1").unwrap().info.location.directory, "/other");
}

#[test]
fn a_step_is_dated_by_its_request_as_the_server_dates_it() {
    let mut feed = Feed::new();
    feed.session(
        "step.started",
        json!({ "assistantMessageID": "msg_1", "agent": "build", "model": { "id": "m", "providerID": "p" }, "started": 7 }),
    );
    assert_eq!(feed.transcript().get("msg_1").unwrap().time.created, 7.0);
}

#[test]
fn a_fork_takes_its_project_and_model_from_its_source() {
    let mut feed = Feed::new();
    feed.session("model.selected", json!({ "model": { "id": "m", "providerID": "p" } }));
    feed.send(
        "session.forked",
        json!({ "sessionID": "ses_2", "parentID": "ses_1", "boundary": { "type": "through", "messageID": "msg_1" } }),
    );
    let fork = &feed.store.session("ses_2").unwrap().info;
    assert_eq!(fork.parent, None);
    assert_eq!((fork.project.as_str(), fork.location.directory.as_str()), ("prj", "/repo"));
    assert_eq!(fork.model.as_ref().unwrap().id, "m");
}

#[test]
fn the_default_variant_is_no_variant() {
    let model: banyan_client::ModelRef =
        serde_json::from_value(json!({ "id": "m", "providerID": "p", "variant": "default" })).unwrap();
    assert_eq!(model.variant, None);
}

#[test]
fn an_interrupted_step_finishes_as_an_error_as_on_the_server() {
    let mut feed = Feed::new();
    feed.start_step("msg_1");
    let error = json!({ "type": "aborted", "message": "Step interrupted" });
    feed.step("step.failed", "msg_1", json!({ "error": error }));
    let Some(MessageBody::Assistant(assistant)) = feed.transcript().get("msg_1").map(|message| &message.body) else {
        panic!("no assistant message");
    };
    assert_eq!(assistant.finish.as_deref(), Some("error"));
}

#[test]
fn a_run_that_ends_after_the_user_looked_stays_unread() {
    let mut feed = Feed::new();
    feed.session("execution.succeeded", json!({}));
    let first = feed.store.session("ses_1").unwrap().info.time.idle.unwrap();
    feed.session("execution.started", json!({}));
    feed.session("execution.succeeded", json!({}));
    feed.session("viewed", json!({ "idle": first }));
    let time = feed.store.session("ses_1").unwrap().info.time;
    assert_eq!(time.viewed, Some(first));
    assert!(time.idle > time.viewed);
    feed.session("viewed", json!({ "idle": first - 1.0 }));
    assert_eq!(feed.store.session("ses_1").unwrap().info.time.viewed, Some(first), "an old view never goes back");
}

#[test]
fn a_prompt_moves_its_session_to_the_top_and_a_finished_run_does_not() {
    let mut feed = Feed::new();
    feed.create("ses_2", None);
    let first = |feed: &Feed| feed.store.roots()[0].info.id.to_string();
    assert_eq!(first(&feed), "ses_2");
    feed.session("execution.succeeded", json!({}));
    assert_eq!(first(&feed), "ses_2");
    feed.enqueue("msg_1", "go", "steer");
    assert_eq!(first(&feed), "ses_1");
}

#[test]
fn a_shutdown_leaves_the_last_outcome_and_idle_time() {
    let mut feed = Feed::new();
    feed.session("execution.succeeded", json!({}));
    let before = feed.store.session("ses_1").unwrap().info.clone();
    feed.session("execution.interrupted", json!({ "reason": "shutdown" }));
    let after = &feed.store.session("ses_1").unwrap().info;
    assert_eq!((after.outcome, after.time.idle), (before.outcome, before.time.idle));
}

#[test]
fn a_run_that_failed_while_away_shows_as_failed() {
    let mut feed = Feed::new();
    feed.session("execution.started", json!({}));
    let mut info = feed.store.session("ses_1").unwrap().info.clone();
    info.outcome = Some(Outcome::Failed);
    feed.store.keep_transcripts(&["ses_1".into()]);
    feed.store.set_sessions(vec![info]);
    feed.store.set_active(&[]);
    assert_eq!(feed.run(), RunState::Failed);
}

#[test]
fn a_failed_compaction_leaves_an_earlier_one_alone() {
    let mut feed = Feed::new();
    feed.session("compaction.started", json!({ "reason": "manual", "inputID": "msg_c" }));
    feed.session("compaction.ended", json!({ "reason": "manual", "text": "summary" }));
    let error = json!({ "type": "aborted", "message": "Compaction cancelled" });
    feed.session("compaction.failed", json!({ "reason": "manual", "error": error }));
    let states: Vec<(&str, &str)> = feed
        .transcript()
        .messages
        .iter()
        .filter_map(|message| match &message.body {
            MessageBody::Compaction { status, summary, .. } => Some((status.as_str(), summary.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(states, [("completed", "summary"), ("failed", "")]);
}

#[test]
fn only_the_named_transcripts_survive_a_reconnect() {
    let mut feed = Feed::new();
    feed.create("ses_2", None);
    feed.store.set_messages(&"ses_2".into(), Vec::new(), None);
    feed.store.keep_transcripts(&["ses_1".into()]);
    assert!(feed.store.transcript("ses_1").is_some());
    assert!(feed.store.transcript("ses_2").is_none());
}

#[test]
fn a_folder_replaces_only_its_own_permissions() {
    let mut feed = Feed::new();
    feed.send("session.created", json!({ "sessionID": "ses_2", "projectID": "p", "location": { "directory": "/b" } }));
    let ask = |id: &str, session: &str| json!({ "id": id, "sessionID": session, "action": "shell" });
    feed.send("permission.asked", ask("per_1", "ses_1"));
    feed.send("permission.asked", ask("per_2", "ses_2"));
    feed.store.keep_transcripts(&[]);
    let listed = serde_json::from_value(ask("per_3", "ses_1")).unwrap();
    feed.store.set_permissions("/repo", vec![listed]);
    let ids: Vec<_> = feed.store.permissions.iter().map(|ask| ask.id.as_str()).collect();
    assert_eq!(ids, ["per_2", "per_3"]);
}

#[test]
fn a_question_of_the_folder_goes_with_its_folder() {
    let mut feed = Feed::new();
    let form =
        |id: &str| json!({ "id": id, "sessionID": "global", "title": "github is requesting input", "fields": [] });
    feed.store.apply(&Event {
        id: "evt_form".into(),
        kind: "form.created".into(),
        created: 1.0,
        data: Arc::new(json!({ "form": form("frm_1") })),
        location: Some(banyan_client::Location { directory: "/repo".into() }),
    });
    let folder = |feed: &Feed, ix: usize| feed.store.forms[ix].location.clone().map(|location| location.directory);
    assert_eq!(folder(&feed, 0).as_deref(), Some("/repo"));
    feed.store.set_forms("/other", vec![serde_json::from_value(form("frm_2")).unwrap()]);
    assert_eq!((feed.store.forms.len(), folder(&feed, 1).as_deref()), (2, Some("/other")));
    feed.store.set_forms("/repo", Vec::new());
    assert_eq!((feed.store.forms.len(), folder(&feed, 0).as_deref()), (1, Some("/other")));
}

fn assistant<'a>(feed: &'a Feed, message: &str) -> &'a Assistant {
    match &feed.transcript().get(message).unwrap().body {
        MessageBody::Assistant(assistant) => assistant,
        other => panic!("not an assistant message: {other:?}"),
    }
}

fn provider_error() -> Value {
    json!({ "type": "provider", "message": "overloaded" })
}

#[test]
fn a_retry_of_a_failed_step_ends_when_the_next_step_starts() {
    let mut feed = Feed::new();
    feed.start_step("msg_a");
    feed.step("step.failed", "msg_a", json!({ "error": provider_error() }));
    feed.step("retry.scheduled", "msg_a", json!({ "attempt": 1, "at": 99, "error": provider_error() }));
    assert!(assistant(&feed, "msg_a").retry.is_some());
    feed.start_step("msg_b");
    assert!(assistant(&feed, "msg_a").retry.is_none());
}

#[test]
fn a_shell_whose_start_is_not_loaded_adds_nothing_when_it_ends() {
    let mut feed = Feed::new();
    let shell = json!({ "id": "sh_1", "status": "exited", "command": "npm run dev", "exit": 0, "metadata": {} });
    feed.session("shell.ended", json!({ "shell": shell, "output": { "output": "bye", "truncated": false } }));
    assert!(feed.ids().is_empty());
}

#[test]
fn a_shell_runs_and_ends() {
    let mut feed = Feed::new();
    let shell = |status: &str| json!({ "id": "sh_1", "status": status, "command": "ls", "exit": 0, "metadata": {} });
    let started = json!({ "shell": shell("running") });
    feed.session("shell.started", started);
    feed.session("shell.ended", json!({ "shell": shell("exited"), "output": { "output": "a", "truncated": false } }));
    assert_eq!(feed.ids().len(), 1);
    let message = &feed.transcript().messages[0];
    assert_eq!(message.time.completed, Some(3.0));
    assert!(matches!(&message.body, MessageBody::Shell { output: Some(output), status, .. }
        if output.output == "a" && status == "exited"));
}

#[test]
fn a_tool_result_after_the_tool_settled_is_ignored() {
    let mut feed = Feed::new();
    feed.start_step("msg_a");
    feed.step("tool.input.started", "msg_a", json!({ "id": "call_1", "name": "shell" }));
    feed.step("tool.called", "msg_a", json!({ "id": "call_1", "input": {}, "executed": false }));
    let aborted = json!({ "type": "aborted", "message": "Tool execution interrupted" });
    feed.step("tool.failed", "msg_a", json!({ "id": "call_1", "error": aborted, "executed": false }));
    let content = json!([{ "type": "text", "text": "late" }]);
    feed.step("tool.success", "msg_a", json!({ "id": "call_1", "content": content, "executed": false }));
    let Part::Tool(tool) = &feed.content("msg_a")[0] else { panic!("no tool") };
    assert!(matches!(&tool.state, ToolState::Error { error, .. } if error.kind == "aborted"));
}

#[test]
fn a_running_step_moves_its_session_to_the_top_as_on_the_server() {
    let mut feed = Feed::new();
    feed.create("ses_2", None);
    feed.start_step("msg_a");
    assert_eq!(&*feed.store.roots()[0].info.id, "ses_1");
}

#[test]
fn a_shutdown_after_a_start_keeps_the_last_outcome() {
    let mut feed = Feed::new();
    feed.session("execution.failed", json!({ "error": provider_error() }));
    feed.session("execution.started", json!({}));
    feed.session("execution.interrupted", json!({ "reason": "shutdown" }));
    assert_eq!(feed.store.session("ses_1").unwrap().info.outcome, Some(Outcome::Failed));
}

#[test]
fn committing_a_revert_drops_what_was_queued_after_its_boundary() {
    let mut feed = Feed::new();
    feed.enqueue("msg_1", "one", "steer");
    feed.enqueue("msg_2", "before", "queue");
    feed.session("inbox.delivered", json!({ "inboxID": "msg_1" }));
    feed.enqueue("msg_3", "after", "queue");
    let changes = feed.session("revert.committed", json!({ "to": "msg_1" }));
    assert!(changes.contains(&Change::Inbox("ses_1".into())));
    let queued: Vec<_> = feed.store.inbox["ses_1"].iter().map(|item| &*item.id).collect();
    assert_eq!(queued, ["msg_2"]);
}

fn user(id: &str, created: f64) -> Message {
    serde_json::from_value(json!({ "id": id, "type": "user", "text": id, "time": { "created": created } })).unwrap()
}

#[test]
fn a_revert_to_before_the_loaded_page_ends_the_whole_page() {
    let mut feed = Feed::new();
    feed.store.set_messages(&"ses_1".into(), vec![user("msg_5", 0.5), user("msg_6", 0.6)], Some("cursor".into()));
    feed.session("revert.staged", json!({ "revert": { "messageID": "msg_2" } }));
    let changes = feed.session("revert.committed", json!({ "to": "msg_2" }));
    assert!(feed.ids().is_empty());
    assert!(!feed.transcript().loaded, "the page before the boundary is fetched");
    assert!(changes.contains(&Change::Sessions));
}

#[test]
fn a_revert_the_loaded_page_already_shows_changes_nothing() {
    let mut feed = Feed::new();
    let fork = "msg_f00_9";
    feed.store.set_messages(&"ses_1".into(), vec![user(fork, 0.5)], Some("cursor".into()));
    feed.session("revert.committed", json!({ "to": "msg_f00_10" }));
    assert_eq!(feed.ids(), [fork]);
    assert!(feed.transcript().loaded);
}

#[test]
fn a_message_queued_before_the_app_connected_is_fetched_when_delivered() {
    let mut feed = Feed::new();
    let changes = feed.session("inbox.delivered", json!({ "inboxID": "msg_1" }));
    assert!(!feed.transcript().loaded);
    assert!(changes.contains(&Change::Sessions));
    feed.store.set_messages(&"ses_1".into(), vec![user("msg_1", 1.0)], None);
    assert!(feed.transcript().loaded);
    assert_eq!(feed.ids(), ["msg_1"]);
}

#[test]
fn a_step_that_ran_while_its_session_loaded_is_whole() {
    let mut feed = Feed::new();
    feed.store.keep_transcripts(&[]);
    feed.start_step("msg_a");
    feed.step("text.started", "msg_a", json!({ "ordinal": 0 }));
    feed.step("text.delta", "msg_a", json!({ "ordinal": 0, "delta": "Hel" }));
    feed.store.set_messages(&"ses_1".into(), Vec::new(), None);
    feed.step("text.delta", "msg_a", json!({ "ordinal": 0, "delta": "lo" }));
    assert_eq!(feed.content("msg_a"), [Part::Text { text: "Hello".into() }]);
}

#[test]
fn an_event_the_loaded_copy_already_holds_adds_nothing() {
    let mut feed = Feed::new();
    let step = json!({ "id": "msg_a", "type": "assistant", "agent": "build", "time": { "created": 1 },
        "model": { "id": "m", "providerID": "p" }, "content": [{ "type": "text", "text": "Hello" }] });
    feed.store.set_messages(&"ses_1".into(), vec![serde_json::from_value(step).unwrap()], None);
    feed.start_step("msg_a");
    feed.step("text.started", "msg_a", json!({ "ordinal": 0 }));
    feed.step("text.ended", "msg_a", json!({ "ordinal": 0, "text": "Hello" }));
    assert_eq!(feed.content("msg_a"), [Part::Text { text: "Hello".into() }]);
}

#[test]
fn a_queued_message_delivered_while_away_is_no_longer_queued() {
    let mut feed = Feed::new();
    feed.enqueue("msg_1", "one", "queue");
    feed.enqueue("msg_2", "two", "queue");
    feed.store.set_messages(&"ses_1".into(), vec![user("msg_1", 9.0)], None);
    let queued: Vec<_> = feed.store.inbox["ses_1"].iter().map(|item| &*item.id).collect();
    assert_eq!(queued, ["msg_2"]);
}

#[test]
fn an_older_step_still_on_its_way_does_not_end_the_running_one() {
    let mut feed = Feed::new();
    let step = json!({ "id": "msg_b", "type": "assistant", "agent": "build", "time": { "created": 9.0 },
        "model": { "id": "m", "providerID": "p" }, "content": [] });
    feed.store.set_messages(&"ses_1".into(), vec![serde_json::from_value(step).unwrap()], Some("cursor".into()));
    feed.start_step("msg_a");
    assert_eq!(feed.ids(), ["msg_b"]);
    assert_eq!(feed.transcript().get("msg_b").unwrap().time.completed, None);
}

#[test]
fn a_new_or_renamed_project_is_known_at_once() {
    let mut feed = Feed::new();
    let project = |name: &str| json!({ "id": "prj", "canonical": "/repo", "name": name, "sandboxes": [] });
    assert_eq!(feed.send("project.updated", project("One")), [Change::Catalog]);
    feed.send("project.updated", project("Two"));
    let names: Vec<_> = feed.store.projects.iter().map(|project| project.label()).collect();
    assert_eq!(names, ["Two"]);
}

#[test]
fn a_list_read_before_an_event_does_not_undo_it() {
    let mut feed = Feed::new();
    let listed = feed.store.session("ses_1").unwrap().info.clone();
    feed.session("renamed", json!({ "title": "New name" }));
    feed.store.set_sessions(vec![listed.clone()]);
    assert_eq!(feed.store.session("ses_1").unwrap().info.title.as_deref(), Some("New name"));
    feed.session("deleted", json!({}));
    feed.store.set_sessions(vec![listed]);
    assert!(feed.store.session("ses_1").is_none());
}

#[test]
fn a_run_that_ended_while_the_running_list_was_on_its_way_stays_ended() {
    let mut feed = Feed::new();
    feed.store.keep_transcripts(&["ses_1".into()]);
    feed.session("execution.started", json!({}));
    feed.session("execution.succeeded", json!({}));
    feed.store.set_active(&["ses_1".into()]);
    assert_eq!(feed.run(), RunState::Idle);
}

#[test]
fn a_subagent_listed_after_the_running_ones_shows_as_running() {
    let mut feed = Feed::new();
    feed.store.set_active(&["ses_2".into()]);
    let child = json!({ "id": "ses_2", "parentID": "ses_1", "projectID": "prj" });
    feed.store.set_sessions(vec![serde_json::from_value(child).unwrap()]);
    assert!(feed.store.session("ses_2").unwrap().run.is_live());
}

#[test]
fn a_question_asked_while_the_list_was_on_its_way_stays() {
    let mut feed = Feed::new();
    let ask = |id: &str| json!({ "id": id, "sessionID": "ses_1", "action": "shell" });
    feed.send("permission.asked", ask("per_1"));
    feed.send("permission.asked", ask("per_2"));
    feed.send("permission.replied", json!({ "sessionID": "ses_1", "requestID": "per_1", "reply": "once" }));
    let form = json!({ "id": "frm_1", "sessionID": "ses_1", "title": "Which", "fields": [] });
    feed.send("form.created", json!({ "form": form }));
    feed.store.set_permissions("/repo", vec![serde_json::from_value(ask("per_1")).unwrap()]);
    feed.store.set_forms("/repo", Vec::new());
    let ids: Vec<_> = feed.store.permissions.iter().map(|ask| ask.id.as_str()).collect();
    assert_eq!(ids, ["per_2"]);
    assert_eq!(feed.store.forms.len(), 1);
}

#[test]
fn stopping_a_session_takes_its_question_back() {
    let mut feed = Feed::new();
    feed.send("permission.asked", json!({ "id": "per_1", "sessionID": "ses_1", "action": "shell" }));
    let changes = feed.session("execution.interrupted", json!({ "reason": "user" }));
    assert!(feed.store.permissions.is_empty());
    assert!(changes.contains(&Change::Permissions));
}

#[test]
fn a_fork_is_named_after_its_source() {
    let mut feed = Feed::new();
    let boundary = json!({ "type": "through", "messageID": "msg_1" });
    let mut fork = |title: &str, id: &str| {
        feed.session("renamed", json!({ "title": title }));
        feed.send("session.forked", json!({ "sessionID": id, "parentID": "ses_1", "boundary": boundary }));
        feed.store.session(id).unwrap().info.title.clone().unwrap()
    };
    assert_eq!(fork("Fix login", "ses_2"), "Fix login (fork #1)");
    assert_eq!(fork("Fix login (fork #9)", "ses_3"), "Fix login (fork #10)");
}

#[test]
fn a_value_a_newer_server_added_hides_only_itself() {
    let info: SessionInfo =
        serde_json::from_value(json!({ "id": "ses_1", "title": "Kept", "outcome": "paused" })).unwrap();
    assert_eq!((info.title.as_deref(), info.outcome), (Some("Kept"), None));

    let idle = json!({ "id": "msg_1", "type": "idle", "outcome": "paused", "time": { "created": 1 } });
    let idle: Message = serde_json::from_value(idle).unwrap();
    assert!(matches!(idle.body, MessageBody::Idle { outcome: None, .. }));

    let tool = json!({ "type": "tool", "id": "call_1", "name": "shell", "state": { "status": "paused" } });
    let content = json!([{ "type": "text", "text": "Kept" }, tool, { "type": "chart" }]);
    let step = json!({ "id": "msg_2", "type": "assistant", "content": content, "time": { "created": 1 } });
    let step: Message = serde_json::from_value(step).unwrap();
    let MessageBody::Assistant(step) = step.body else { panic!("no assistant") };
    assert_eq!(step.content, [Part::Text { text: "Kept".into() }, Part::Unknown, Part::Unknown]);
}

/// One session's events in the order a server sends them. `ties` puts several in each millisecond.
fn log(ties: bool) -> Vec<Event> {
    let model = json!({ "id": "m", "providerID": "p" });
    let error = provider_error();
    let tokens = json!({ "input": 1, "output": 2, "reasoning": 0, "cache": { "read": 0, "write": 0 } });
    let content = json!([{ "type": "text", "text": "done" }]);
    let user = |text: &str| json!({ "type": "user", "payload": { "text": text }, "delivery": "steer" });
    let shell = |status: &str| json!({ "id": "sh_1", "status": status, "command": "ls", "metadata": {} });
    let a = |mut data: Value, message: &str| {
        data["assistantMessageID"] = message.into();
        data
    };
    let step = |message: &str| json!({ "assistantMessageID": message, "agent": "build", "model": model });
    let events = [
        ("agent.selected", json!({ "agent": "build" })),
        ("inbox.enqueued", json!({ "inboxID": "msg_010", "item": user("one") })),
        ("execution.started", json!({})),
        ("inbox.delivered", json!({ "inboxID": "msg_010" })),
        ("instructions.updated", json!({ "delta": { "core": 1 }, "text": "rules" })),
        ("step.started", step("msg_020")),
        ("reasoning.started", a(json!({ "ordinal": 0 }), "msg_020")),
        ("reasoning.delta", a(json!({ "ordinal": 0, "delta": "hm" }), "msg_020")),
        ("reasoning.ended", a(json!({ "ordinal": 0, "text": "hm" }), "msg_020")),
        ("text.started", a(json!({ "ordinal": 0 }), "msg_020")),
        ("text.delta", a(json!({ "ordinal": 0, "delta": "Hel" }), "msg_020")),
        ("text.delta", a(json!({ "ordinal": 0, "delta": "lo" }), "msg_020")),
        ("text.ended", a(json!({ "ordinal": 0, "text": "Hello" }), "msg_020")),
        ("tool.input.started", a(json!({ "id": "call_1", "name": "shell" }), "msg_020")),
        ("tool.input.delta", a(json!({ "id": "call_1", "delta": "{}" }), "msg_020")),
        ("tool.input.ended", a(json!({ "id": "call_1", "text": "{}" }), "msg_020")),
        ("tool.called", a(json!({ "id": "call_1", "input": { "a": 1 }, "executed": false }), "msg_020")),
        ("tool.input.started", a(json!({ "id": "call_2", "name": "read" }), "msg_020")),
        ("tool.progress", a(json!({ "id": "call_1", "metadata": { "pid": 7 } }), "msg_020")),
        ("tool.failed", a(json!({ "id": "call_2", "error": error, "executed": false }), "msg_020")),
        ("step.streamed", a(json!({}), "msg_020")),
        ("tool.success", a(json!({ "id": "call_1", "content": content, "executed": false }), "msg_020")),
        ("text.started", a(json!({ "ordinal": 1 }), "msg_020")),
        ("text.delta", a(json!({ "ordinal": 1, "delta": "Bye" }), "msg_020")),
        ("text.ended", a(json!({ "ordinal": 1, "text": "Bye" }), "msg_020")),
        ("step.ended", a(json!({ "finish": "stop", "cost": 1, "tokens": tokens, "snapshot": "s" }), "msg_020")),
        ("inbox.enqueued", json!({ "inboxID": "msg_030", "item": user("two") })),
        ("inbox.delivered", json!({ "inboxID": "msg_030" })),
        ("step.started", step("msg_040")),
        ("retry.scheduled", a(json!({ "attempt": 1, "at": 9999, "error": error }), "msg_040")),
        ("step.started", step("msg_040")),
        ("text.started", a(json!({ "ordinal": 0 }), "msg_040")),
        ("step.failed", a(json!({ "error": error }), "msg_040")),
        ("retry.scheduled", a(json!({ "attempt": 2, "at": 9999, "error": error }), "msg_040")),
        ("synthetic", json!({ "text": "go on" })),
        ("compaction.started", json!({ "reason": "auto" })),
        ("compaction.delta", json!({ "text": "sum" })),
        ("compaction.ended", json!({ "reason": "auto", "text": "summary" })),
        ("step.started", step("msg_050")),
        ("text.started", a(json!({ "ordinal": 0 }), "msg_050")),
        ("text.ended", a(json!({ "ordinal": 0, "text": "ok" }), "msg_050")),
        ("step.ended", a(json!({ "finish": "stop", "cost": 1, "tokens": tokens }), "msg_050")),
        ("execution.succeeded", json!({})),
        ("shell.started", json!({ "shell": shell("running") })),
        ("shell.ended", json!({ "shell": shell("exited"), "output": { "output": "a", "truncated": false } })),
        ("revert.staged", json!({ "revert": { "messageID": "msg_030" } })),
        ("revert.committed", json!({ "to": "msg_030" })),
        ("inbox.enqueued", json!({ "inboxID": "msg_960", "item": user("three") })),
        ("execution.started", json!({})),
        ("inbox.delivered", json!({ "inboxID": "msg_960" })),
        ("step.started", step("msg_970")),
        ("text.started", a(json!({ "ordinal": 0 }), "msg_970")),
        ("text.ended", a(json!({ "ordinal": 0, "text": "end" }), "msg_970")),
        ("step.ended", a(json!({ "finish": "stop", "cost": 1, "tokens": tokens }), "msg_970")),
        ("execution.interrupted", json!({ "reason": "user" })),
    ];
    let number = |ix: usize| if ix < 5 { ix } else { 100 + ix * 10 };
    events
        .into_iter()
        .enumerate()
        .map(|(ix, (kind, mut data))| {
            let created = 1000.0 + if ties { ix / 3 } else { ix } as f64;
            data["sessionID"] = "ses_1".into();
            if kind == "step.started" {
                data["started"] = json!(created - 1.0 + ix as f64 / 1000.0);
            }
            Event {
                id: format!("evt_{:03}", number(ix)),
                kind: format!("session.{kind}"),
                created,
                data: Arc::new(data),
                location: None,
            }
        })
        .collect()
}

/// The newest `size` messages the server has after `events`: it never stores stream fragments.
fn page(events: &[Event], size: usize) -> (Vec<Message>, Option<String>) {
    let mut server = Feed::new().store;
    for event in events.iter().filter(|event| !event.kind.ends_with("delta") && !event.kind.ends_with("progress")) {
        server.apply(event);
    }
    let messages = &server.transcripts["ses_1"].messages;
    let from = messages.len().saturating_sub(size);
    (messages[from..].to_vec(), (from > 0).then(|| "cursor".into()))
}

/// Connects at every event, with the page read at any moment and answered at any other.
#[test]
fn a_transcript_loaded_at_any_moment_ends_as_the_server_has_it() {
    let session = "ses_1".into();
    for (ties, size) in [(false, 100), (true, 100), (false, 2), (false, 3)] {
        let log = log(ties);
        let pages: Vec<_> = (0..=log.len()).map(|at| page(&log[..at], size)).collect();
        let (last, _) = page(&log, 100);
        assert_eq!(last.len(), 7);
        for connect in (0..=log.len()).step_by(9) {
            for read in connect..=log.len() {
                for answer in connect.max(read.saturating_sub(9))..=log.len().min(read + 9) {
                    let mut store = Store::default();
                    let load = |store: &mut Store, read: usize| {
                        let (messages, older) = pages[read].clone();
                        store.set_messages(&session, messages, older);
                    };
                    for at in connect..=log.len() {
                        if at == answer {
                            load(&mut store, read);
                        }
                        if store.transcript("ses_1").is_some_and(|known| !known.loaded) {
                            load(&mut store, at);
                            assert!(
                                store.transcripts["ses_1"].loaded,
                                "connect {connect} read {read} answer {answer} at {at} {size}"
                            );
                        }
                        if let Some(event) = log.get(at) {
                            store.apply(event);
                        }
                    }
                    let found = &store.transcripts["ses_1"].messages;
                    let ids: Vec<_> = found.iter().map(|message| &*message.id).collect();
                    let case = format!("connect {connect} read {read} answer {answer} ties {ties} size {size}");
                    assert!(last.ends_with(found) && !found.is_empty(), "{case} {ids:?}");
                    assert!(size < last.len() || found.len() == last.len(), "{case} {ids:?}");
                }
            }
        }
    }
}

#[test]
fn older_pages_join_in_front_and_every_message_is_found() {
    let page = |ids: std::ops::Range<u32>| -> Vec<banyan_client::Message> {
        ids.map(|id| serde_json::from_value(json!({ "id": format!("msg_{id}"), "type": "user" })).unwrap()).collect()
    };
    let mut store = Store::default();
    let id = "ses_1".into();
    store.set_messages(&id, page(20..30), Some("second".into()));
    // Pages overlap when a message arrived between the two requests.
    store.prepend_messages(&id, page(10..22), Some("third".into()));
    store.prepend_messages(&id, page(0..10), None);
    let transcript = store.transcript("ses_1").unwrap();
    assert_eq!(transcript.messages, page(0..30));
    assert_eq!(transcript.older, None);
    for (ix, message) in transcript.messages.iter().enumerate() {
        assert_eq!(transcript.position(&message.id), Some(ix));
    }
}
