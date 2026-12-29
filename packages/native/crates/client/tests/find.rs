use std::sync::Arc;
use std::time::Instant;

use banyan_client::find::{Found, Page, Query, pages, spans};
use banyan_client::*;
use rustc_hash::FxHashSet;
use serde_json::{Value, json};

fn any(text: &str) -> Query {
    Query { text: text.into(), case: false }
}

fn exact(text: &str) -> Query {
    Query { text: text.into(), case: true }
}

fn user(id: &str, at: Millis, text: &str) -> Message {
    let body = MessageBody::User { text: text.into(), files: Vec::new() };
    Message { id: id.into(), time: MessageTime { created: at, ..Default::default() }, body }
}

fn assistant(id: &str, at: Millis, content: Vec<Part>) -> Message {
    let body = MessageBody::Assistant(Assistant { content, ..Default::default() });
    Message { id: id.into(), time: MessageTime { created: at, ..Default::default() }, body }
}

fn text(text: &str) -> Part {
    Part::Text { text: text.into() }
}

fn tool(id: &str, name: &str, at: Millis, input: Value, output: &str, metadata: Value) -> Part {
    let content = vec![ToolContent::Text { text: output.into() }];
    Part::Tool(Box::new(ToolPart {
        id: id.into(),
        name: name.into(),
        state: ToolState::Completed { input, content, metadata },
        time: PartTime { created: at, ran: None, completed: Some(at + 10.0) },
    }))
}

fn all(messages: &[Message]) -> Vec<Arc<Page>> {
    pages(messages, None, None, &[], &FxHashSet::default())
}

fn find(messages: &[Message], query: Query) -> Found {
    Found::search(query, all(messages), None)
}

#[test]
fn matches_do_not_overlap() {
    assert_eq!(spans("aaaa", &any("aa")), [0..2, 2..4]);
    assert_eq!(spans("aaab", &any("aab")), vec![1..4]);
    assert_eq!(spans("ababa", &exact("aba")), vec![0..3]);
    assert!(spans("abc", &any("")).is_empty());
    assert!(spans("ab", &any("abc")).is_empty());
}

#[test]
fn case_counts_only_when_asked() {
    assert_eq!(spans("Session session", &any("SESSION")), [0..7, 8..15]);
    assert_eq!(spans("Session session", &exact("session")), vec![8..15]);
}

#[test]
fn letters_beyond_ascii_match_in_either_case() {
    let text = "Ärger, ärger und ÄRGER";
    let found = spans(text, &any("ÄRGER"));
    assert_eq!(found.iter().map(|range| &text[range.clone()]).collect::<Vec<_>>(), ["Ärger", "ärger", "ÄRGER"]);
    assert_eq!(spans(text, &exact("ärger")).len(), 1);
    assert_eq!(spans("naïve plan", &any("plan")), vec![7..11]);
    let turkish = "x İstanbul y";
    assert_eq!(spans(turkish, &any("istanbul")).len(), 0);
    assert_eq!(&turkish[spans(turkish, &any("İSTANBUL"))[0].clone()], "İstanbul");
    assert_eq!(spans("नमस्ते दुनिया", &any("दुनिया")).len(), 1);
    assert!(spans("plain", &any("é")).is_empty());
}

#[test]
fn folded_parts_are_found_and_named() {
    let edit = json!({"path": "src/auth/session.ts", "oldString": "berth one", "newString": "berth two"});
    let diff = json!({"diff": "--- a/berth\n+++ b/berth\n@@ -1 +1 @@\n-berth one\n+berth two\n"});
    let messages = [
        user("m1", 1.0, "Add a berth"),
        assistant(
            "m2",
            2.0,
            vec![
                Part::Reasoning { text: "Which berth?".into(), time: None },
                tool("c1", "bash", 3.0, json!({"command": "ls berth"}), "berth.ts\nother", Value::Null),
                tool("c2", "edit", 4.0, edit, "Edited berth", diff),
                text("The Berth is there."),
            ],
        ),
    ];
    let found = find(&messages, any("berth"));
    let labels: Vec<_> = (0..found.len()).filter_map(|ix| found.page(ix)).map(|(_, piece)| &*piece.label).collect();
    assert_eq!(
        labels,
        [
            "Your message",
            "Thinking",
            "Command",
            "Output of the command",
            "Change to session.ts",
            "Change to session.ts",
            "Reply"
        ]
    );
    let spots: Vec<_> = (0..found.len()).filter_map(|ix| found.page(ix)).map(|(_, piece)| piece.spot.clone()).collect();
    assert_eq!(spots[0], None);
    assert_eq!(spots[1].as_deref(), Some("0"));
    assert_eq!(spots[2].as_deref(), Some("c1"));
    assert_eq!(spots[6].as_deref(), Some("3"));
}

#[test]
fn the_time_machine_hides_what_came_later() {
    let messages = [
        user("m1", 1.0, "berth"),
        assistant(
            "m2",
            2.0,
            vec![
                tool("c1", "bash", 10.0, json!({"command": "ls berth"}), "berth.ts", Value::Null),
                tool("c2", "bash", 50.0, json!({"command": "cat berth"}), "berth.ts", Value::Null),
                text("berth"),
            ],
        ),
        user("m3", 90.0, "berth"),
    ];
    let at = |until| Found::search(any("berth"), pages(&messages, until, None, &[], &FxHashSet::default()), None).len();
    assert_eq!(at(None), 7);
    assert_eq!(at(Some(90.0)), 7);
    assert_eq!(at(Some(60.0)), 6);
    assert_eq!(at(Some(55.0)), 5, "the second command had not answered, but its text is drawn");
    assert_eq!(at(Some(20.0)), 3);
    assert_eq!(at(Some(12.0)), 2, "the first command had not answered yet");
    assert_eq!(at(Some(1.0)), 1);
    assert_eq!(at(Some(0.0)), 0);
    let taken_back = pages(&messages, None, Some("m2"), &[], &FxHashSet::default());
    assert_eq!(Found::search(any("berth"), taken_back, None).len(), 1);
}

#[test]
fn the_current_match_survives_new_text() {
    let mut messages = vec![user("m1", 1.0, "dock"), assistant("m2", 2.0, vec![text("dock, dock")])];
    let first = find(&messages, any("dock"));
    let spot = first.spot(1).unwrap();
    messages[1] = assistant("m2", 2.0, vec![text("dock, dock and dock")]);
    messages.push(user("m3", 3.0, "dock"));
    let next = find(&messages, any("dock"));
    assert_eq!((first.len(), next.len()), (3, 5));
    assert_eq!(next.nearest(&spot), Some(1));
    messages[1] = assistant("m2", 2.0, vec![text("no more")]);
    let gone = find(&messages, any("dock"));
    assert_eq!(gone.nearest(&spot), Some(1), "the next one after it");
    messages.remove(0);
    assert_eq!(find(&messages, any("nothing")).nearest(&spot), None);
}

#[test]
fn starts_where_the_reader_is() {
    let messages = [user("m1", 1.0, "dock"), user("m2", 2.0, "quiet"), user("m3", 3.0, "dock dock")];
    let found = find(&messages, any("dock"));
    assert_eq!(found.from(Some("m2")), Some(1));
    assert_eq!(found.from(None), Some(2));
    assert_eq!(find(&messages, any("nope")).from(None), None);
}

#[test]
fn context_is_one_line_with_every_match_marked() {
    let long = format!("first\n\t{} the dock and a dock\tnext\nlast dock", "word ".repeat(20));
    let messages = [user("m1", 1.0, &long)];
    let found = find(&messages, any("dock"));
    let context = found.context(0).unwrap();
    assert!(context.text.starts_with('…'));
    assert!(context.text.ends_with("the dock and a dock next"));
    assert_eq!(&context.text[context.here.clone()], "dock");
    assert_eq!(context.also.len(), 1);
    assert_eq!(&context.text[context.also[0].clone()], "dock");
    assert_eq!(found.context(2).unwrap().text, "last dock");
    assert_eq!(found.context(3), None);
}

#[test]
fn context_never_cuts_a_letter_in_two() {
    let messages = [user("m1", 1.0, &format!("{}hafen{}", "ä".repeat(300), "ö".repeat(400)))];
    let context = find(&messages, any("HAFEN")).context(0).unwrap();
    assert_eq!(&context.text[context.here], "hafen");
    assert_eq!(context.text.chars().count(), 241);
}

#[test]
fn unchanged_messages_are_not_read_again() {
    let mut messages = vec![user("m1", 1.0, "dock"), user("m2", 2.0, "dock")];
    let old = all(&messages);
    messages[1] = user("m2", 2.0, "dock dock");
    let new = pages(&messages, None, None, &old, &FxHashSet::from_iter([Id::from("m2")]));
    assert!(Arc::ptr_eq(&old[0], &new[0]));
    assert!(!Arc::ptr_eq(&old[1], &new[1]));
    let before = Found::search(any("dock"), old, None);
    assert_eq!(Found::search(any("dock"), new, Some(&before)).len(), 3);
}

#[test]
fn the_overview_goes_to_the_first_match_of_each_slot() {
    let messages: Vec<_> =
        (0..100).map(|ix| user(&format!("m{ix}"), ix as f64, if ix % 50 == 0 { "dock dock" } else { "" })).collect();
    assert_eq!(find(&messages, any("dock")).overview(10), [(0, 0), (5, 2)]);
    assert!(Found::default().overview(10).is_empty());
}

#[test]
fn finds_in_the_demo() {
    let seed = demo::seed(1_800_000_000_000.0);
    let messages = &seed.messages.iter().find(|(id, _)| *id == seed.active).unwrap().1;
    let found = find(messages, any("session.ts"));
    assert!(found.len() > 3);
    for ix in 0..found.len() {
        let context = found.context(ix).unwrap();
        assert!(context.text[context.here].eq_ignore_ascii_case("session.ts"));
        assert_eq!(found.nearest(&found.spot(ix).unwrap()), Some(ix));
    }
}

#[test]
fn a_very_long_transcript_stays_quick() {
    let page = "The harbour master checks every berth before the tide turns.\n".repeat(60);
    let foreign = "Der Hafenmeister prüft jeden Liegeplatz vor der Flut.\n".repeat(60);
    let messages: Vec<_> =
        (0..3000).map(|ix| user(&format!("m{ix}"), ix as f64, if ix % 4 == 0 { &foreign } else { &page })).collect();
    let pages = all(&messages);
    let start = Instant::now();
    let found = Found::search(any("BERTH"), pages.clone(), None);
    let whole = start.elapsed();
    assert_eq!(found.len(), 2250 * 60);
    let start = Instant::now();
    let again = Found::search(any("BERTH"), pages, Some(&found));
    assert_eq!(again.len(), found.len());
    let kept = start.elapsed();
    println!("10 MB searched in {whole:?}, then {kept:?} when nothing changed");
    assert!(whole.as_millis() < 3000, "took {whole:?}");
    assert!(kept < whole / 4, "took {kept:?} after {whole:?}");
}
