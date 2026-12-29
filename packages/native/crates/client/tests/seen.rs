//! What counts as new after being away, on transcripts shaped like the server's.

use banyan_client::seen::{Look, Missed, Seen, Watch, long_ago, missed};
use banyan_client::{Id, Message, Place, SessionInfo, Store};
use serde_json::{Value, json};

const LEAD: &str = "ses_lead";
const SUB: &str = "ses_sub";
const SECOND: f64 = 1000.0;
const MINUTE: f64 = 60.0 * SECOND;

fn id(text: &str) -> Id {
    text.into()
}

fn session(name: &str, parent: Option<&str>) -> SessionInfo {
    serde_json::from_value(json!({ "id": name, "parentID": parent, "title": name })).expect("a session")
}

fn message(value: Value) -> Message {
    serde_json::from_value(value).expect("a message")
}

fn user(name: &str, at: f64) -> Message {
    message(json!({ "id": name, "type": "user", "text": "go", "time": { "created": at } }))
}

fn says(name: &str, at: f64) -> Message {
    let content = [json!({ "type": "text", "text": "Done." })];
    message(json!({ "id": name, "type": "assistant", "content": content, "time": { "created": at, "completed": at } }))
}

fn call(name: &str, status: &str, from: f64, to: Option<f64>) -> Value {
    let time = json!({ "created": from, "completed": to });
    json!({ "type": "tool", "id": name, "name": "read", "state": { "status": status }, "time": time })
}

fn works(name: &str, at: f64, calls: &[Value]) -> Message {
    message(json!({ "id": name, "type": "assistant", "content": calls, "time": { "created": at } }))
}

fn store(lead: Vec<Message>, sub: Vec<Message>) -> Store {
    let mut store = Store::default();
    store.set_sessions(vec![session(LEAD, None), session(SUB, Some(LEAD)), session("ses_other", None)]);
    store.set_messages(&id(LEAD), lead, None);
    store.set_messages(&id(SUB), sub, None);
    store
}

fn seen(at: f64, message: Option<&str>) -> Seen {
    Seen { at, message: message.map(id) }
}

fn at_call(session: &str, message: &str, call: &str) -> Option<Place> {
    Some(Place { call: Some(call.into()), ..Place::message(id(session), id(message)) })
}

#[test]
fn counts_calls_and_answers_of_the_whole_family() {
    let store = store(
        vec![
            user("m1", 10.0),
            works(
                "m2",
                20.0,
                &[call("old", "completed", 21.0, Some(30.0)), call("new", "completed", 110.0, Some(120.0))],
            ),
            says("m3", 130.0),
        ],
        vec![works("s1", 90.0, &[call("a", "completed", 91.0, Some(105.0)), call("b", "error", 106.0, Some(107.0))])],
    );
    let found = missed(&store, &id(LEAD), &seen(100.0, None), 1000.0);
    assert_eq!((found.steps, found.failed, found.waiting, found.more), (4, 1, 0, false));
    assert_eq!(found.first, at_call(LEAD, "m2", "new"), "the lead's own first step comes before a subagent's");
    assert_eq!(found.problem, at_call(SUB, "s1", "b"));
}

#[test]
fn a_subagent_is_first_when_the_lead_only_waited() {
    let store = store(
        vec![user("m1", 10.0)],
        vec![works(
            "s1",
            110.0,
            &[call("late", "completed", 150.0, Some(160.0)), call("early", "running", 120.0, None)],
        )],
    );
    let found = missed(&store, &id(LEAD), &seen(100.0, Some("m1")), 1000.0);
    assert_eq!((found.steps, found.first), (2, at_call(SUB, "s1", "early")));
}

#[test]
fn what_happens_after_coming_back_is_not_news() {
    let calls = [call("before", "completed", 110.0, Some(120.0)), call("runs", "error", 190.0, Some(250.0))];
    let store = store(
        vec![works("m1", 105.0, &calls), works("m2", 260.0, &[call("later", "error", 261.0, Some(262.0))])],
        vec![],
    );
    let found = missed(&store, &id(LEAD), &seen(100.0, None), 200.0);
    assert_eq!((found.steps, found.failed, found.problem), (2, 0, None));
}

#[test]
fn a_step_that_showed_up_late_counts_by_its_place() {
    let store = store(vec![user("m1", 50.0), says("m2", 60.0)], vec![]);
    assert_eq!(missed(&store, &id(LEAD), &seen(100.0, Some("m1")), 200.0).steps, 1);
    assert_eq!(missed(&store, &id(LEAD), &seen(100.0, Some("m2")), 200.0).steps, 0);
}

#[test]
fn removed_messages_do_not_matter() {
    let store = store(vec![user("m1", 50.0), says("m9", 150.0)], vec![]);
    let found = missed(&store, &id(LEAD), &seen(100.0, Some("gone")), 200.0);
    assert_eq!((found.steps, found.more), (1, false));
    assert_eq!(found.first, Some(Place::message(id(LEAD), id("m9"))));
}

#[test]
fn hidden_messages_do_not_count() {
    let mut store = store(vec![user("m1", 50.0), says("m2", 150.0), says("m3", 160.0)], vec![]);
    let mut info = session(LEAD, None);
    info.revert = Some(serde_json::from_value(json!({ "messageID": "m3" })).expect("a revert"));
    store.put_session(info);
    assert_eq!(missed(&store, &id(LEAD), &seen(100.0, None), 200.0).steps, 1);
}

#[test]
fn messages_not_loaded_yet_are_admitted_and_reached() {
    let mut store = store(vec![], vec![]);
    store.set_messages(&id(LEAD), vec![says("m80", 150.0), says("m81", 151.0)], Some("cursor".into()));
    let found = missed(&store, &id(LEAD), &seen(100.0, Some("m1")), 200.0);
    assert!(found.more);
    assert_eq!(found.first, Some(Place::message(id(LEAD), id("m1"))));
    assert_eq!(found.news("since 15:12"), "At least 2 new steps since 15:12");
}

#[test]
fn one_failure_is_told_once() {
    let error = json!({ "type": "provider", "message": "Overloaded" });
    let broken = |kind: &str| {
        let error = json!({ "type": kind, "message": "x" });
        message(json!({ "id": "m2", "type": "assistant", "error": error, "time": { "created": 150.0 } }))
    };
    let idle = |name: &str| {
        message(
            json!({ "id": name, "type": "idle", "outcome": "failed", "error": error, "time": { "created": 151.0 } }),
        )
    };
    let count = |messages| missed(&store(messages, vec![]), &id(LEAD), &seen(100.0, None), 200.0);
    let found = count(vec![user("m1", 50.0), broken("provider"), idle("m3")]);
    assert_eq!((found.steps, found.failed), (0, 1));
    assert!(found.is_news());
    assert_eq!(found.first, found.problem);
    assert_eq!(count(vec![idle("m3")]).failed, 1);
    assert_eq!(count(vec![broken("aborted")]).failed, 0, "the user stopped that one");
}

#[test]
fn a_command_of_the_user_can_fail() {
    let shell = |exit: f64| {
        message(json!({ "id": "m1", "type": "shell", "command": "make", "exit": exit, "time": { "created": 150.0 } }))
    };
    let count = |exit| missed(&store(vec![shell(exit)], vec![]), &id(LEAD), &seen(100.0, None), 200.0);
    assert_eq!((count(0.0).steps, count(0.0).failed), (1, 0));
    assert_eq!(count(2.0).failed, 1);
}

#[test]
fn only_asks_of_this_session_wait() {
    let mut store = store(vec![], vec![]);
    for (ask, session) in [("p1", SUB), ("p2", "ses_other")] {
        store.permissions.push(serde_json::from_value(json!({ "id": ask, "sessionID": session })).expect("a request"));
    }
    let found = missed(&store, &id(LEAD), &seen(100.0, None), 200.0);
    assert_eq!(found.waiting, 1);
    assert!(!found.is_news());
}

#[test]
fn says_it_in_words() {
    let words = |steps, failed, waiting| {
        let found = Missed { steps, failed, waiting, ..Missed::default() };
        [Some(found.news("since 15:12")), found.failures(), found.asks()].into_iter().flatten().collect::<Vec<_>>()
    };
    assert_eq!(words(14, 2, 1), ["14 new steps since 15:12", "2 failed", "1 needs you"]);
    assert_eq!(words(1, 0, 2), ["1 new step since 15:12", "2 need you"]);
    assert_eq!(words(0, 1, 0), ["Something failed since 15:12"]);
    assert_eq!(long_ago(0.0, 11.0 * 60.0 * MINUTE), None);
    assert_eq!(long_ago(0.0, 14.0 * 60.0 * MINUTE).as_deref(), Some("in the last 14 hours"));
    assert_eq!(long_ago(0.0, 72.0 * 60.0 * MINUTE).as_deref(), Some("in the last 3 days"));
}

struct Desk {
    store: Store,
    watch: Watch,
}

impl Desk {
    fn new() -> Self {
        Self { store: store(vec![user("m1", 1.0)], vec![]), watch: Watch::default() }
    }

    fn look(&mut self, session: Option<&str>, active: bool, follows: bool, now: f64) -> Option<Seen> {
        let session = session.map(id);
        self.watch.look(Look { session: session.as_ref(), active, follows }, &self.store, now)
    }
}

#[test]
fn coming_back_from_another_session_tells_when_it_was_left() {
    let mut desk = Desk::new();
    assert_eq!(desk.look(Some(LEAD), true, true, 1.0 * MINUTE), None, "never seen before");
    assert_eq!(desk.look(Some("ses_other"), true, true, 5.0 * MINUTE), None);
    assert_eq!(desk.look(Some("ses_other"), true, true, 6.0 * MINUTE), None);
    assert_eq!(desk.look(Some(LEAD), true, true, 9.0 * MINUTE), Some(seen(5.0 * MINUTE, Some("m1"))));
    assert_eq!(desk.look(Some(LEAD), true, true, 9.1 * MINUTE), None, "told once");
}

#[test]
fn a_glance_is_not_being_away() {
    let mut desk = Desk::new();
    desk.look(Some(LEAD), true, true, 1.0 * MINUTE);
    desk.look(Some("ses_other"), true, true, 2.0 * MINUTE);
    assert_eq!(desk.look(Some(LEAD), true, true, 2.0 * MINUTE + 5.0 * SECOND), None);
    desk.look(Some(LEAD), false, true, 3.0 * MINUTE);
    assert_eq!(desk.look(Some(LEAD), true, true, 5.0 * MINUTE), None);
    desk.look(Some(LEAD), false, true, 6.0 * MINUTE);
    desk.look(Some(LEAD), false, true, 8.0 * MINUTE);
    assert_eq!(desk.look(Some(LEAD), true, true, 10.0 * MINUTE), Some(seen(6.0 * MINUTE, Some("m1"))));
}

#[test]
fn a_notification_that_opens_another_session_is_not_a_glance() {
    let mut desk = Desk::new();
    desk.look(Some("ses_other"), true, true, 1.0 * MINUTE);
    desk.look(Some(LEAD), true, true, 2.0 * MINUTE);
    desk.look(Some(LEAD), false, true, 3.0 * MINUTE);
    assert_eq!(desk.look(Some("ses_other"), true, true, 4.0 * MINUTE), Some(seen(2.0 * MINUTE, None)));
}

#[test]
fn what_came_in_while_scrolled_up_was_not_seen() {
    let mut desk = Desk::new();
    desk.look(Some(LEAD), true, true, 1.0 * MINUTE);
    desk.store.set_messages(&id(LEAD), vec![user("m1", 1.0), says("m2", 2.0 * MINUTE)], None);
    desk.look(Some(LEAD), true, false, 2.0 * MINUTE);
    desk.look(Some("ses_other"), true, false, 3.0 * MINUTE);
    assert_eq!(desk.look(Some(LEAD), true, true, 9.0 * MINUTE), Some(seen(1.0 * MINUTE, Some("m1"))));
}

#[test]
fn closing_the_app_is_being_away() {
    let mut desk = Desk::new();
    desk.look(Some(LEAD), true, true, 1.0 * MINUTE);
    desk.look(None, false, true, 2.0 * MINUTE);
    let file = serde_json::to_string(&desk.watch.seen).expect("a file");
    desk.watch = Watch::new(serde_json::from_str(&file).expect("the same file"));
    assert_eq!(desk.look(Some(LEAD), true, true, 30.0 * MINUTE), Some(seen(2.0 * MINUTE, Some("m1"))));
}

#[test]
fn two_windows_keep_the_newest_and_old_sessions_are_forgotten() {
    let mut watch = Watch::new([(id("a"), seen(5.0, None)), (id("b"), seen(6.0, None))].into());
    watch.merge([(id("a"), seen(7.0, Some("m"))), (id("b"), seen(1.0, None))].into());
    assert_eq!((watch.seen["a"].at, watch.seen["b"].at), (7.0, 6.0));
    watch.merge((0..800).map(|ix| (id(&format!("s{ix}")), seen(10.0 + f64::from(ix), None))).collect());
    assert_eq!(watch.seen.len(), 500);
    assert!(watch.seen.contains_key("s799") && !watch.seen.contains_key("a"));
}
