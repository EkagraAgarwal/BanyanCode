//! The store fed with event sequences shaped like the server's (`packages/schema/src/session-event.ts`).
//!
//! Ignored tests are store bugs: they assert what the server's projector
//! (`core/src/session/message-updater.ts`) does, so a refetch would disagree with the live view.

use std::sync::Arc;

use banyan_client::store::{RunState, Transcript};
use banyan_client::{Change, Event, MessageBody, Outcome, Part, Store, ToolState};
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
    feed.store.await_messages(&id);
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

    feed.store.await_messages(&id);
    feed.store.give_up_messages(&id);
    feed.store.set_messages(&id, Vec::new(), None);
    assert!(feed.transcript().messages.is_empty());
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
    let listed = serde_json::from_value(ask("per_3", "ses_1")).unwrap();
    feed.store.set_permissions("/repo", vec![listed]);
    let ids: Vec<_> = feed.store.permissions.iter().map(|ask| ask.id.as_str()).collect();
    assert_eq!(ids, ["per_2", "per_3"]);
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
