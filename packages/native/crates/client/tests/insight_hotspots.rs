use std::sync::Arc;

use banyan_client::insight::case::{Case, Record};
use banyan_client::insight::hotspots::*;
use banyan_client::insight::sample;
use banyan_client::*;
use serde_json::{Value, json};

const NOW: f64 = 1_790_000_000_000.0;
const MINUTE: f64 = 60_000.0;

fn view(columns: usize) -> View {
    View { now: NOW, offset: 0.0, columns, days: 1, folders: false }
}

fn call(name: &str, input: Value, metadata: Value, at: f64) -> Part {
    let time = PartTime { created: at, ran: Some(at), completed: Some(at + 1_000.0) };
    let state = ToolState::Completed { input, content: vec![], metadata };
    Part::Tool(Box::new(ToolPart { id: format!("call_{at}"), name: name.into(), state, time }))
}

fn edit(path: &str, patch: &str, at: f64) -> Part {
    let count = |mark: char| patch.lines().filter(|line| line.starts_with(mark)).count();
    let file = json!({"file": path, "patch": patch, "additions": count('+'), "deletions": count('-')});
    call("edit", json!({"path": path}), json!({"files": [file]}), at)
}

fn read(path: &str, at: f64) -> Part {
    call("read", json!({"path": path}), json!({}), at)
}

fn shell(command: &str, code: i64, at: f64) -> Part {
    call("shell", json!({"command": command}), json!({"exit": code}), at)
}

fn session(id: &str, content: Vec<Part>) -> Arc<Trace> {
    let info: SessionInfo = serde_json::from_value(json!({
        "id": id, "title": id, "projectID": "harbor", "time": {"created": NOW, "updated": NOW},
        "location": {"directory": "/w/harbor"},
    }))
    .expect("a session");
    let body = MessageBody::Assistant(Assistant { content, ..Default::default() });
    let message = Message { id: "m".into(), time: Default::default(), body };
    let case = Case { records: vec![Record { info, messages: vec![message], partial: false }] };
    Arc::new(Trace::new(&case).expect("a lead"))
}

fn changes(id: &str, paths: &[&str], days: f64) -> Arc<Trace> {
    session(id, paths.iter().map(|path| edit(path, "+something new", NOW - days * DAY)).collect())
}

#[test]
fn files_are_counted_per_session_and_per_day() {
    let traces = [
        session(
            "one",
            vec![
                read("src/a.ts", NOW - DAY),
                edit("/w/harbor/src/a.ts", "+let first = 1;", NOW - DAY),
                edit("src/a.ts", "-let first = 1;\n+let first = 2;", NOW - DAY + 1.0),
                read("src/b.ts", NOW),
                read("src/b.ts", NOW + 1.0),
            ],
        ),
        session("two", vec![edit("src/a.ts", "+let second = 2;", NOW), read("src/a.ts", NOW - 90.0 * DAY)]),
    ];
    let spots = heat(&traces, view(7));
    let (a, b) = (&spots[0], &spots[1]);
    assert_eq!((a.path.as_str(), a.changed_by, a.edits, a.read_by, a.idle_reads), ("src/a.ts", 2, 3, 0, 0));
    assert_eq!((a.additions, a.deletions, a.last), (3, 1, NOW));
    assert_eq!(a.cells.iter().map(|cell| cell.edits).collect::<Vec<_>>(), [0, 0, 0, 0, 0, 2, 1]);
    assert_eq!((b.changed_by, b.read_by, b.idle_reads), (0, 1, 2));
    let folders = heat(&traces, View { folders: true, ..view(7) });
    assert_eq!((folders.len(), folders[0].path.as_str(), folders[0].changed_by), (1, "src", 2));
}

#[test]
fn a_failed_check_counts_against_the_changes_just_before_it() {
    let failed = |content| heat(&[session("s", content)], view(3)).first().map(|spot| spot.failed);
    let first = edit("a.ts", "+let value = 1;", NOW);
    assert_eq!(failed(vec![first.clone(), shell("bun test a", 1, NOW + MINUTE)]), Some(1));
    assert_eq!(failed(vec![first.clone(), shell("bun run typecheck", 0, NOW + MINUTE)]), Some(0));
    assert_eq!(failed(vec![first.clone(), shell("bun test a", 1, NOW + 30.0 * MINUTE)]), Some(0));
    // A search that finds nothing also exits with 1, and is no check.
    assert_eq!(failed(vec![first.clone(), shell("grep -r value src/test", 1, NOW + MINUTE)]), Some(0));
    assert_eq!(failed(vec![first.clone(), shell("rm -r build && test -f a.ts", 1, NOW + MINUTE)]), Some(0));
    // Only the first check after a change is about it, and two changes before it fail once.
    let twice = vec![
        first,
        edit("a.ts", "+let other = 1;", NOW + 2_000.0),
        shell("bun test", 1, NOW + MINUTE),
        shell("bun test", 1, NOW + 2.0 * MINUTE),
    ];
    assert_eq!(failed(twice), Some(1));
}

#[test]
fn a_change_that_failed_changed_nothing() {
    let state = ToolState::Error {
        input: json!({"path": "a.ts"}),
        error: Default::default(),
        content: vec![],
        metadata: Value::Null,
    };
    let part = Part::Tool(Box::new(ToolPart { id: "c".into(), name: "edit".into(), state, time: Default::default() }));
    assert!(session("s", vec![part]).visits.is_empty());
}

#[test]
fn columns_follow_the_users_day() {
    let midnight = (NOW / DAY).floor() * DAY;
    let late = [session("s", vec![edit("a.ts", "+let value = 1;", midnight - 1.0)])];
    let cells = |offset| {
        let view = View { now: midnight + 1.0, offset, ..view(2) };
        heat(&late, view)[0].cells.iter().map(|cell| cell.edits).collect::<Vec<_>>()
    };
    assert_eq!(cells(0.0), [1, 0]);
    assert_eq!(cells(3_600_000.0), [0, 1]);
    let weeks = View { days: 7, columns: 13, ..view(0) };
    assert!(weeks.start(12) <= NOW && weeks.start(12) > NOW - 7.0 * DAY);
    // 1 790 000 000 000 falls on 2026-09-21.
    assert_eq!(day_and_month(NOW, 0.0), (21, 9));
    assert_eq!(day_and_month(1_709_164_800_000.0, 0.0), (29, 2));
    assert_eq!(labels(14, 5).collect::<Vec<_>>(), [0..4, 4..9, 9..14]);
}

#[test]
fn trend_needs_enough_changes() {
    let at = |days: &[f64]| {
        let edits = days.iter().map(|day| edit("a.ts", "+let value = 1;", NOW - day * DAY)).collect();
        heat(&[session("s", edits)], view(10))[0].trend
    };
    assert_eq!(at(&[0.0, 1.0, 1.0]), None);
    assert_eq!(at(&[0.0, 1.0, 1.0, 2.0, 9.0]), Some(Trend::Rising));
    assert_eq!(at(&[9.0, 8.0, 8.0, 7.0, 1.0]), Some(Trend::Falling));
    assert_eq!(at(&[9.0, 8.0, 7.0, 1.0, 1.0, 0.0]), Some(Trend::Steady));
}

#[test]
fn levels_keep_small_counts_visible() {
    assert_eq!((level(0, 9), level(1, 100), level(100, 100), level(1, 1)), (0, 1, 4, 4));
    assert!((1..20).all(|count| level(count, 20) <= level(count + 1, 20)));
}

fn history() -> Vec<Arc<Trace>> {
    vec![
        changes("one", &["api.ts", "client.ts", "log.md"], 9.0),
        changes("two", &["api.ts", "client.ts", "log.md"], 8.0),
        changes("three", &["api.ts", "client.ts", "log.md", "odd.ts"], 7.0),
        changes("four", &["api.ts", "log.md"], 6.0),
        changes("five", &["style.css", "log.md"], 5.0),
        changes("six", &["page.ts", "log.md"], 4.0),
    ]
}

#[test]
fn pairs_beat_chance_and_need_more_than_one_session() {
    let pairs = pairs(&history(), false);
    // Every session changes the log, so it goes with nothing in particular.
    assert_eq!(pairs.len(), 1, "{pairs:?}");
    assert_eq!((pairs[0].a.as_str(), pairs[0].b.as_str()), ("api.ts", "client.ts"));
    assert_eq!((pairs[0].both, pairs[0].a_total, pairs[0].b_total), (3, 4, 3));
}

#[test]
fn a_sweep_says_nothing_about_pairs() {
    let paths: Vec<String> = (0..SWEEP + 1).map(|ix| format!("f{ix}.ts")).collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let traces = [changes("a", &paths, 3.0), changes("b", &paths, 2.0), changes("c", &["x.ts"], 1.0)];
    assert!(pairs(&traces, false).is_empty());
}

#[test]
fn the_open_session_hears_about_the_file_it_left_out() {
    let traces = history();
    let open = changes("open", &["api.ts"], 0.0);
    let found = missing(&open, &traces);
    let wanted = Missing { changed: "api.ts".into(), absent: "client.ts".into(), both: 3, of: 4 };
    assert_eq!(found, [wanted]);
    assert!(missing(&changes("open", &["api.ts", "client.ts"], 0.0), &traces).is_empty());
    // Its own past does not count as evidence.
    assert!(missing(&traces[3], &traces[2..]).is_empty());
}

#[test]
fn lines_that_did_not_last_are_found_across_sessions() {
    let write = |id: &str, patch: &str, days: f64| session(id, vec![edit("a.ts", patch, NOW - days * DAY)]);
    let first = write("first", "+const limit = 30;\n+}\n+const other = true;", 5.0);
    let again = write("again", "-const limit = 30;\n-}\n+const limit = 60;", 4.0);
    let found = rewrites(&[again.clone(), first.clone()]);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].lines, found[0].sample.as_str()), (1, "const limit = 30;"));
    assert_eq!((found[0].before.0, found[0].after.0, found[0].gap), (1, 0, DAY));
    let late = write("late", "-const other = true;\n+const other = false;", 1.0);
    assert!(rewrites(&[first.clone(), late]).is_empty());
    // Moved within one diff, the line is still there.
    let moved = write("moved", "-const limit = 30;\n+  const limit = 30;", 4.0);
    assert!(rewrites(&[first, moved]).is_empty());
}

#[test]
fn a_fresh_copy_keeps_what_the_older_one_saw() {
    let older = session("s", vec![read("a.ts", NOW - DAY), read("b.ts", NOW)]);
    let fresh = session("s", vec![read("b.ts", NOW), read("c.ts", NOW + 1.0)]);
    let both = Trace::clone(&fresh).with(&older);
    assert_eq!(both.visits.iter().map(|visit| &*visit.path).collect::<Vec<_>>(), ["a.ts", "b.ts", "c.ts"]);
}

#[test]
fn shares_wait_for_five_sessions() {
    assert_eq!(share(3, 4), "3 of 4 sessions");
    assert_eq!(share(1, 1), "1 of 1 session");
    assert_eq!(share(7, 9), "7 of 9 sessions, 78%");
}

#[test]
fn the_sample_sessions_have_hot_files() {
    let traces: Vec<Arc<Trace>> = sample::cases(NOW).iter().filter_map(Trace::new).map(Arc::new).collect();
    let spots = heat(&traces, view(28));
    assert!(spots.iter().any(|spot| spot.path == "src/bookings/holds.ts" && spot.changed_by == 2 && spot.failed > 0));
    let sessions = stops(&traces, "src/bookings/holds.ts", false);
    assert!(sessions.windows(2).all(|pair| {
        let last = |stop: &Stop| traces[stop.trace].visits[stop.visits[stop.visits.len() - 1]].at;
        last(&pair[0]) >= last(&pair[1])
    }));
    assert_eq!(pairs(&traces, false)[0].b, "test/bookings/holds.spec.ts");
}
