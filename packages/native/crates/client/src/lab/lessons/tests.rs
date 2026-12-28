use serde_json::json;

use super::*;
use crate::busy::{self, *};
use crate::store::RunState;

const NOW: f64 = 1_767_225_600_000.0;
const MINUTE: f64 = 60_000.0;

fn busy_at(seconds: f64) -> (Store, f64) {
    let seed = busy::seed(NOW);
    let mut store = Store { projects: seed.projects, ..Default::default() };
    store.set_sessions(seed.sessions);
    for (session, messages) in seed.messages {
        store.set_messages(&session, messages, None);
    }
    let mut at = 0;
    for beat in busy::script(NOW) {
        at += beat.after;
        if at as f64 > seconds * 1_000.0 {
            break;
        }
        store.apply(&beat.event);
    }
    (store, NOW + seconds * 1_000.0)
}

fn read(store: &Store, now: f64, book: &Book) -> Report {
    let trails: Vec<(Id, Trail)> = store.sessions.keys().map(|id| (id.clone(), trail(store, id, now))).collect();
    report(store, trails.iter().map(|(id, trail)| (id, trail)), book, NOW - 600.0 * MINUTE)
}

fn find<'a>(report: &'a Report, text: &str) -> &'a Lesson {
    report.lessons.iter().find(|lesson| lesson.signature.line.contains(text)).expect("lesson")
}

/// A store of sessions in one project, each a list of finished calls a minute apart.
fn made(sessions: &[(&str, &str, Vec<serde_json::Value>)]) -> Store {
    let mut store = Store::default();
    for (id, project, calls) in sessions {
        let info =
            json!({"id": id, "title": id, "projectID": project, "location": {"directory": format!("/work/{project}")}});
        store.put_session(serde_json::from_value(info).unwrap());
        let messages = calls
            .iter()
            .enumerate()
            .map(|(ix, call)| {
                let at = NOW + ix as f64 * MINUTE;
                let mut call = call.clone();
                call["type"] = json!("tool");
                call["id"] = json!(format!("c{ix}"));
                call["time"] = json!({"created": at, "completed": at + 1_000.0});
                let body = json!({"id": format!("{id}{ix}"), "type": "assistant", "time": {"created": at}, "cost": 0.1, "content": [call]});
                serde_json::from_value(body).unwrap()
            })
            .collect();
        store.set_messages(&Id::from(*id), messages, None);
        store.sessions.get_mut(*id).unwrap().run = RunState::Working;
    }
    store
}

fn fails(command: &str, output: &str) -> serde_json::Value {
    json!({"name": "shell", "state": {"status": "completed", "input": {"command": command}, "metadata": {"exit": 1}, "content": [{"type": "text", "text": output}]}})
}

fn passes(command: &str) -> serde_json::Value {
    json!({"name": "shell", "state": {"status": "completed", "input": {"command": command}, "metadata": {"exit": 0}}})
}

fn edits(path: &str, old: &str, new: &str) -> serde_json::Value {
    json!({"name": "edit", "state": {"status": "completed", "input": {"filePath": path, "oldString": old, "newString": new}}})
}

const REDIS: &str = "Error: connect ECONNREFUSED redis_cache is not reachable";

#[test]
fn the_parser_gets_what_the_test_agent_found_out() {
    let (store, now) = busy_at(20.0);
    let report = read(&store, now, &Book::default());
    let [found] = report.matches.as_slice() else { panic!("{:?}", report.matches) };
    assert_eq!((&*found.session, found.solver.as_str()), (WIZARD_PARSER, "Tests"));

    let lesson = find(&report, SOLVED_ERROR);
    assert_eq!(report.lessons[0].key, lesson.key);
    assert_eq!(
        lesson.steer(),
        format!(
            "Another agent fixed this same error ({SOLVED_ERROR}). What worked: in tsconfig.json it added paths for @/*. Check whether that applies here."
        )
    );
    let solver = lesson.solver.as_ref().unwrap();
    assert_eq!((&*solver.session, solver.failures), (REFRESH_TESTS, 1));
    assert!(solver.spent > MINUTE && solver.spent < 5.0 * MINUTE && solver.cost > 0.0);
    assert!(lesson.fix.as_ref().unwrap().quote.as_ref().unwrap().contains("tsconfig.json"));
    assert!(lesson.rule().contains("\"paths\": { \"@/*\": [\"./src/*\"] }"), "{}", lesson.rule());
}

#[test]
fn repeats_are_counted_from_what_the_transcripts_show() {
    let (store, now) = busy_at(99.0);
    let report = read(&store, now, &Book::default());
    let lesson = find(&report, SOLVED_ERROR);
    let parser = &lesson.others[0];
    assert_eq!((parser.failures, parser.after, parser.tried.as_slice()), (2, true, &["bun install".to_owned()][..]));
    assert_eq!((report.repeats, report.repeat_time), (1, parser.spent));
    assert!((25_000.0..45_000.0).contains(&parser.spent), "{}", parser.spent);
    assert_eq!(lesson.avoidable().0, parser.spent);
    let (early, now) = busy_at(5.0);
    assert_eq!(read(&early, now, &Book::default()).repeats, 0);
}

#[test]
fn errors_of_one_agent_are_lessons_only_once_solved() {
    let (store, now) = busy_at(99.0);
    let report = read(&store, now, &Book::default());
    let columns = find(&report, "columns is not defined");
    assert_eq!(columns.worked(), "in src/payments/invoices.ts it added `columns`");
    assert!(columns.signature.local);
    assert!(report.lessons.iter().all(|lesson| lesson.fix.is_some()));
    assert!(!report.lessons.iter().any(|lesson| lesson.signature.line.contains("ENOTEMPTY")));
    assert!(report.alone >= 3, "{}", report.alone);
}

#[test]
fn telling_the_agent_ends_the_match() {
    let (mut store, now) = busy_at(20.0);
    let steer = find(&read(&store, now, &Book::default()), SOLVED_ERROR).steer();
    for beat in crate::demo::reply(&Id::from(WIZARD_PARSER), &steer, now) {
        store.apply(&beat.event);
    }
    let report = read(&store, now + MINUTE, &Book::default());
    assert!(report.matches.is_empty());
    assert!(find(&report, SOLVED_ERROR).told());
}

#[test]
fn a_look_at_the_past_knows_nothing_newer() {
    let (store, _) = busy_at(99.0);
    let report = read(&store, NOW, &Book::default());
    assert!(report.matches.is_empty() && find(&report, SOLVED_ERROR).others.is_empty());
}

#[test]
fn a_command_in_between_or_instead_can_be_the_fix() {
    let store = made(&[
        (
            "a",
            "one",
            vec![fails("npm start", REDIS), passes("ls"), passes("docker compose up -d redis"), passes("npm start")],
        ),
        (
            "b",
            "one",
            vec![fails("pytest tests", "ModuleNotFoundError: No module named 'yaml'"), passes("uv run pytest tests")],
        ),
    ]);
    let report = read(&store, f64::MAX, &Book::default());
    assert_eq!(find(&report, "ECONNREFUSED").worked(), "it ran `docker compose up -d redis`");
    assert_eq!(find(&report, "yaml").worked(), "it ran `uv run pytest tests` instead");
}

#[test]
fn passing_on_a_second_try_teaches_nothing() {
    let store = made(&[
        ("a", "one", vec![fails("npm start", REDIS), passes("cat log.txt"), passes("npm start")]),
        ("b", "one", vec![fails("npm start", REDIS), passes("npm test")]),
    ]);
    let report = read(&store, f64::MAX, &Book::default());
    assert!(report.matches.is_empty());
    assert!(!find(&report, "ECONNREFUSED").solved());
}

#[test]
fn an_open_error_names_everyone_who_met_it() {
    let tries = vec![fails("npm start", REDIS), edits("src/redis.ts", "a", "b"), fails("npm start", REDIS)];
    let store =
        made(&[("a", "one", tries), ("b", "two", vec![fails("npm run dev", REDIS)]), ("c", "two", vec![passes("ls")])]);
    let report = read(&store, f64::MAX, &Book::default());
    let lesson = find(&report, "ECONNREFUSED");
    assert!(!lesson.solved() && lesson.solver.is_none());
    assert_eq!(lesson.others.iter().map(|met| met.title.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(lesson.others[0].tried, ["a change in src/redis.ts"]);
    assert_eq!((report.repeats, report.alone), (1, 0));
}

#[test]
fn weak_errors_match_only_inside_their_project() {
    let undefined = "ReferenceError: columns is not defined";
    let solved = || vec![fails("npm test", undefined), edits("a.ts", "", "const columns = 1;"), passes("npm test")];
    let stuck = || vec![passes("ls"), passes("ls"), passes("ls"), fails("npm test", undefined)];
    let near = made(&[("a", "one", solved()), ("b", "one", stuck())]);
    assert_eq!(read(&near, f64::MAX, &Book::default()).matches.len(), 1);
    let far = made(&[("a", "one", solved()), ("b", "two", stuck())]);
    assert!(read(&far, f64::MAX, &Book::default()).matches.is_empty());
}

#[test]
fn generic_failures_never_match() {
    for text in [
        "1 fail",
        "Error: Permission denied",
        "error: script \"test\" exited with code 1",
        "error: expect(received).toBe(expected)",
    ] {
        let solved = vec![fails("make", text), edits("a.ts", "a", "b"), passes("make")];
        let store = made(&[("a", "one", solved), ("b", "one", vec![fails("make", text)])]);
        assert!(read(&store, f64::MAX, &Book::default()).lessons.is_empty(), "{text}");
    }
}

#[test]
fn kept_lessons_match_later_and_thrown_ones_stay_away() {
    let (store, now) = busy_at(99.0);
    let full = read(&store, now, &Book::default());
    let lesson = find(&full, SOLVED_ERROR);
    let mut book = Book::default();
    book.advise(lesson, "add the @ alias to tsconfig.json");
    let book: Book = serde_json::from_str(&serde_json::to_string(&book).unwrap()).unwrap();

    let later = made(&[("new", "other", vec![fails("bun test", SOLVED_ERROR)])]);
    let report = read(&later, f64::MAX, &book);
    assert_eq!((report.matches.len(), report.matches[0].solver.as_str()), (1, "Tests"));
    let kept = find(&report, SOLVED_ERROR);
    assert!(kept.pinned && kept.steer().contains("What worked: add the @ alias to tsconfig.json. Check"));
    assert_eq!(read(&Store::default(), now, &book).lessons.len(), 1);

    let mut book = book;
    book.throw(&lesson.key);
    let report = read(&store, now, &book);
    assert_eq!((report.matches.len(), report.thrown), (0, 1));
}

#[test]
fn search_looks_at_errors_fixes_and_agents() {
    let (store, now) = busy_at(99.0);
    let report = read(&store, now, &Book::default());
    let lesson = find(&report, SOLVED_ERROR);
    assert!(["TSCONFIG", "cannot find", "tidepool", "csv", ""].iter().all(|query| lesson.matches(query)));
    assert!(!lesson.matches("postgres"));
}
