use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use banyan_client::insight::case::{Case, Record};
use banyan_client::insight::sample;
use banyan_client::insight::search::*;
use banyan_client::*;
use serde_json::json;

const NOW: f64 = 1_790_000_000_000.0;
const DAY: f64 = 86_400_000.0;

fn demo() -> Vec<Arc<Index>> {
    sample::cases(NOW).into_iter().map(|case| Arc::new(Index::new(Arc::new(case)))).collect()
}

fn ask(indexes: &[Arc<Index>], text: &str) -> Found {
    search(indexes, &Query::parse(text, NOW, 0.0), Order::Best, NOW, &AtomicBool::new(false)).expect("not stopped")
}

fn lines(indexes: &[Arc<Index>], text: &str) -> Vec<String> {
    let query = Query::parse(text, NOW, 0.0);
    let shown = |session: &SessionHits| {
        let index = indexes[session.index].clone();
        session.hits.iter().map(|hit| index.snippet(hit.doc, &query, 120).text).collect::<Vec<_>>()
    };
    ask(indexes, text).sessions.iter().flat_map(shown).collect()
}

fn root(indexes: &[Arc<Index>], session: &SessionHits) -> String {
    indexes[session.index].root().expect("a lead").info.id.to_string()
}

fn message(id: &str, at: f64, body: MessageBody) -> Message {
    Message { id: id.into(), time: MessageTime { created: at, streamed: None, completed: Some(at + 5_000.0) }, body }
}

fn call(name: &str, input: serde_json::Value, output: &str, metadata: serde_json::Value, at: f64) -> Part {
    let time = PartTime { created: at, ran: Some(at), completed: Some(at + 1_000.0) };
    let content = vec![ToolContent::Text { text: output.into() }];
    let state = ToolState::Completed { input, content, metadata };
    Part::Tool(ToolPart { id: format!("call_{at}"), name: name.into(), state, time })
}

fn case(id: &str, at: f64, messages: Vec<Message>) -> Case {
    let info: SessionInfo = serde_json::from_value(json!({
        "id": id, "agent": "coder", "title": format!("Session {id}"),
        "model": {"id": "muse", "providerID": "go"},
        "time": {"created": at, "updated": at}, "location": {"directory": "C:\\work\\harbor"},
    }))
    .expect("a session");
    Case { records: vec![Record { info, messages, partial: false }] }
}

fn answer(id: &str, at: f64, content: Vec<Part>) -> Message {
    message(id, at, MessageBody::Assistant(Assistant { content, cost: Some(0.2), ..Default::default() }))
}

fn index(cases: Vec<Case>) -> Vec<Arc<Index>> {
    cases.into_iter().map(|case| Arc::new(Index::new(Arc::new(case)))).collect()
}

#[test]
fn finds_prompts_answers_thinking_commands_output_and_diffs() {
    let all = demo();
    for (text, place) in [
        ("\"expires while the second request\"", Place::Prompt),
        ("\"rechecked and written in one serializable\"", Place::Answer),
        ("\"row lock would block\"", Place::Thinking),
        ("\"script/profile.ts occupancy\"", Place::Input),
        ("\"could not serialize access\"", Place::Output),
        ("safeEqual", Place::Diff),
    ] {
        let found = ask(&all, text);
        let session = found.sessions.first().unwrap_or_else(|| panic!("{text}"));
        assert_eq!(all[session.index].place(session.hits[0].doc), Some(place), "{text}");
    }
}

#[test]
fn every_hit_shows_its_match() {
    let all = demo();
    for text in ["hold", "expires", "SECRET_V2", "holds.ts", "price transaction", "isFree(tx"] {
        let query = Query::parse(text, NOW, 0.0);
        let found = ask(&all, text);
        assert!(!found.sessions.is_empty(), "{text}");
        for session in &found.sessions {
            for hit in &session.hits {
                let snippet = all[session.index].snippet(hit.doc, &query, 80);
                assert!(!snippet.marks.is_empty(), "{text}: {}", snippet.text);
                assert!(snippet.text.chars().count() <= 130, "{}", snippet.text);
                for mark in &snippet.marks {
                    let marked = fold(snippet.text.get(mark.clone()).expect("a whole character"));
                    assert!(text.split(' ').any(|word| marked.contains(&fold(word))), "{text}: {marked}");
                }
            }
        }
    }
}

#[test]
fn quotes_minus_and_partial_words() {
    let all = demo();
    assert!(ask(&all, "\"hold expires\"").steps < ask(&all, "hold expires").steps);
    assert!(ask(&all, "creat").steps >= ask(&all, "createHold").steps);
    let without = lines(&all, "hold -expires");
    assert!(!without.is_empty() && without.iter().all(|line| !line.to_lowercase().contains("expires")));
    assert_eq!(ask(&all, "nosuchwordanywhere").steps, 0);
    assert_eq!(ask(&all, "hold nosuchwordanywhere").steps, 0);
    assert!(Query::parse("  ", NOW, 0.0).is_empty());
}

#[test]
fn filters_narrow_and_combine() {
    let all = demo();
    let each = |text: &str, check: &dyn Fn(&Index, &Step) -> bool| {
        let found = ask(&all, text);
        assert!(found.steps > 0, "{text}");
        for session in &found.sessions {
            let index = &all[session.index];
            assert!(session.hits.iter().all(|hit| check(index, &index.steps[hit.step])), "{text}");
        }
    };
    each("agent:scout", &|index, step| index.case.records[step.record].agent() == "scout");
    each("-agent:scout hold", &|index, step| index.case.records[step.record].agent() != "scout");
    each("tool:shell is:failed", &|_, step| step.failed && step.tool.as_deref() == Some("shell"));
    each("is:edit file:holds.ts", &|_, step| step.files.iter().any(|file| file.ends_with("holds.ts")));
    each("file:src/*.prisma", &|_, step| step.files.iter().any(|file| &**file == "src/db/schema.prisma"));
    each("is:thinking is:prompt", &|_, step| matches!(step.kind, Kind::Thinking | Kind::Prompt));
    each("model:muse", &|index, step| {
        index.case.records[step.record].info.model.as_ref().is_some_and(|model| model.id.contains("muse"))
    });
    each("after:30h", &|_, step| step.at >= NOW - 30.0 * 3_600_000.0);
    each("before:30h", &|_, step| step.at < NOW - 30.0 * 3_600_000.0);
    each("cost:>0.01", &|_, step| step.cost.is_some_and(|cost| cost > 0.01));
}

#[test]
fn dates_mean_the_users_day_and_mistakes_are_named() {
    let day = (NOW / DAY).floor() * DAY;
    let one = |at: f64| {
        index(vec![case("a", at, vec![message("m", at, MessageBody::User { text: "berth".into(), files: vec![] })])])
    };
    // 1 790 000 000 000 falls on 2026-09-21.
    assert_eq!(ask(&one(day + 1.0), "berth after:2026-09-21").steps, 1);
    assert_eq!(ask(&one(day - 1.0), "berth after:2026-09-21").steps, 0);
    assert_eq!(ask(&one(day - 1.0), "berth before:2026-09-21").steps, 1);
    let east = Query::parse("berth after:2026-09-21", NOW, 3_600_000.0);
    let found = search(&one(day - 1.0), &east, Order::Best, NOW, &AtomicBool::new(false)).expect("not stopped");
    assert_eq!(found.steps, 1);
    for text in ["before:soon", "is:banana", "cost:lots"] {
        assert_eq!(Query::parse(text, NOW, 0.0).problems.len(), 1, "{text}");
    }
    assert!(Query::parse("agent:", NOW, 0.0).is_empty());
    // Not a filter, so it is a word to look for.
    assert!(!Query::parse("std::vec", NOW, 0.0).is_empty());
}

#[test]
fn a_pasted_path_finds_the_file_however_it_is_written() {
    let all = demo();
    let plain = ask(&all, "file:src/bookings/holds.ts");
    for text in [
        r"C:\work\harbor\src\bookings\holds.ts",
        r"C:\work\harbor\src\bookings\holds.ts:12:4",
        "/home/me/other-copy/src/bookings/holds.ts:12",
        "src/bookings/holds.ts(4,17)",
    ] {
        assert_eq!(Query::parse(text, NOW, 0.0).reading, Some(Reading::Path), "{text}");
        let found = ask(&all, text);
        assert!(found.sessions.len() >= plain.sessions.len() && plain.steps > 3, "{text}");
        assert_eq!(&*found.files[0].0, "src/bookings/holds.ts", "{text}");
    }
    for text in ["/music/a.mp3:12:4", "track.mp3:9", "C:\\a b\\c.ts"] {
        assert_eq!(Query::parse(text, NOW, 0.0).reading, Some(Reading::Path), "{text}");
    }
    for text in ["10.0.0.1:8080", "a.ts", "12:30", "https://a.dev/b/c.html"] {
        assert_eq!(Query::parse(text, NOW, 0.0).reading, None, "{text}");
    }
    assert_eq!(Query::parse("look at a.ts:3 please", NOW, 0.0).reading, None);
}

#[test]
fn a_pasted_error_finds_the_step_that_printed_it() {
    let all = demo();
    // The place in the file and the numbers differ from what the session saw.
    let text = "src/bookings/holds.ts(9,3): error TS2554: Expected 4 arguments, but got 7.";
    assert_eq!(Query::parse(text, NOW, 0.0).reading, Some(Reading::Message));
    let best = lines(&all, text);
    assert!(best[0].contains("error TS2554"), "{best:?}");
}

#[test]
fn words_side_by_side_beat_words_far_apart_and_prompts_beat_output() {
    let far = format!("cookie {} lifetime", "filler words here ".repeat(60));
    let texts = |text: &str| vec![answer("m", NOW - DAY, vec![Part::Text { text: text.into() }])];
    let all = index(vec![case("far", NOW - DAY, texts(&far)), case("near", NOW - DAY, texts("the cookie lifetime"))]);
    let found = ask(&all, "cookie lifetime");
    assert_eq!(root(&all, &found.sessions[0]), "near");

    let prompt = vec![message("m", NOW - DAY, MessageBody::User { text: "check the pier".into(), files: vec![] })];
    let output =
        vec![answer("m", NOW - DAY, vec![call("shell", json!({"command": "ls"}), "pier", json!({}), NOW - DAY)])];
    let all = index(vec![case("output", NOW - DAY, output), case("prompt", NOW - DAY, prompt)]);
    assert_eq!(root(&all, &ask(&all, "pier").sessions[0]), "prompt");
}

#[test]
fn recent_sessions_win_a_tie_and_newest_order_ignores_the_rest() {
    let say = |id: &str, days: f64, text: &str| {
        case(id, NOW - days * DAY, vec![answer("m", NOW - days * DAY, vec![Part::Text { text: text.into() }])])
    };
    let all = index(vec![say("old", 60.0, "mooring"), say("new", 1.0, "mooring")]);
    assert_eq!(root(&all, &ask(&all, "mooring").sessions[0]), "new");
    let all = index(vec![say("exact", 9.0, "mooring"), say("part", 1.0, "unmooringly")]);
    let query = Query::parse("mooring", NOW, 0.0);
    let first = |order| {
        let found = search(&all, &query, order, NOW, &AtomicBool::new(false)).expect("not stopped");
        root(&all, &found.sessions[0])
    };
    assert_eq!((first(Order::Best).as_str(), first(Order::Newest).as_str()), ("exact", "part"));
}

#[test]
fn words_spread_over_a_session_still_count_and_say_so() {
    let say = |id: &str, text: &str| answer(id, NOW - DAY, vec![Part::Text { text: text.into() }]);
    let all = index(vec![case("a", NOW, vec![say("m1", "the anchor"), say("m2", "the winch")])]);
    let found = ask(&all, "anchor winch");
    assert!(found.sessions[0].scattered);
    assert_eq!(found.sessions[0].total, 2);
    assert!(!ask(&all, "the anchor").sessions[0].scattered);
}

#[test]
fn odd_text_is_safe() {
    let text = "Ünïcode ΑΒΓ naïve\u{1F980} 日本語テキスト İstanbul ẞ `=>` a\\b";
    let long = format!("start {} end-marker", "日本 é ".repeat(40_000));
    let all = index(vec![case(
        "a",
        NOW,
        vec![
            answer("m1", NOW, vec![Part::Text { text: text.into() }]),
            answer("m2", NOW, vec![call("shell", json!({"command": "x"}), &long, json!({"exit": 1}), NOW)]),
        ],
    )]);
    for word in [
        "ünïcode",
        "αβγ",
        "本語",
        "\u{1F980}",
        "=>",
        "a/b",
        "end-marker",
        "start",
        "\"",
        "-",
        "--",
        "é",
        ":",
        "-\"",
        "is:\"",
    ] {
        let query = Query::parse(word, NOW, 0.0);
        for session in &ask(&all, word).sessions {
            for hit in &session.hits {
                let snippet = all[session.index].snippet(hit.doc, &query, 40);
                assert!(snippet.marks.iter().all(|mark| snippet.text.get(mark.clone()).is_some()));
            }
        }
    }
    for word in ["ünïcode", "αβγ", "本語", "=>", r"a\b", "end-marker", "start"] {
        assert!(ask(&all, word).steps > 0, "{word}");
    }
}

#[test]
fn facets_count_steps_and_filters_toggle() {
    let all = demo();
    let found = ask(&all, "holds.ts");
    assert_eq!(found.agents.iter().map(|(_, count)| count).sum::<usize>(), found.steps);
    assert!(found.agents.windows(2).all(|pair| pair[0].1 >= pair[1].1));
    let text = toggled("holds.ts", "agent", "coder");
    assert_eq!(text, "holds.ts agent:coder");
    assert!(has_filter(&text, "agent", "coder"));
    let wanted = found.agents.iter().find(|(name, _)| &**name == "coder").map(|(_, count)| *count);
    assert_eq!(Some(ask(&all, &text).steps), wanted);
    assert_eq!(toggled(&text, "agent", "coder"), "holds.ts");
    assert_eq!(toggled("", "file", "my docs/a.md"), "file:\"my docs/a.md\"");
}

#[test]
fn words_far_apart_on_one_line_are_both_shown() {
    let text = format!("Start at the anchor, {}then the winch, and stop.", "go on for a while ".repeat(20));
    let all = index(vec![case("a", NOW, vec![answer("m", NOW, vec![Part::Text { text }])])]);
    let query = Query::parse("anchor winch", NOW, 0.0);
    let found = ask(&all, "anchor winch");
    let snippet = all[0].snippet(found.sessions[0].hits[0].doc, &query, 90);
    let marked: Vec<_> = snippet.marks.iter().map(|mark| &snippet.text[mark.clone()]).collect();
    assert_eq!(marked, ["anchor", "winch"], "{}", snippet.text);
    assert!(snippet.text.chars().count() < 110, "{}", snippet.text);
}

#[test]
fn a_failed_command_shows_why_it_failed() {
    let shown = lines(&demo(), "tool:shell is:failed");
    assert!(shown.iter().any(|line| line == "STRIPE_SECRET_V2 is not set"), "{shown:?}");
    assert!(shown.iter().any(|line| line.contains("could not serialize access")), "{shown:?}");
}

#[test]
fn an_edit_found_by_its_path_shows_what_it_wrote() {
    let all = demo();
    let found = ask(&all, "is:edit file:session.ts after:1d");
    let glimpses: Vec<_> = found
        .sessions
        .iter()
        .flat_map(|session| session.hits.iter().filter_map(|hit| all[session.index].glimpse(hit.step)))
        .collect();
    assert!(glimpses.contains(&"+const MAX_AGE = 60 * 60 * 12;"), "{glimpses:?}");
}

#[test]
fn a_title_is_shown_once() {
    let all = demo();
    let query = Query::parse("double booking", NOW, 0.0);
    let found = ask(&all, "double booking");
    let index = &all[found.sessions[0].index];
    assert_eq!(index.title(&query).marks.len(), 2);
    assert!(found.sessions[0].hits.iter().all(|hit| hit.step > 0));
    // With nothing else to show, the title itself is the result.
    let all = index_of_title("Mooring lines");
    assert_eq!(ask(&all, "mooring").sessions[0].hits[0].step, 0);
}

fn index_of_title(title: &str) -> Vec<Arc<Index>> {
    let mut only = case("a", NOW, vec![]);
    only.records[0].info.title = Some(title.into());
    index(vec![only])
}

#[test]
fn an_open_session_adds_to_what_the_archive_has() {
    let say = |id: &str, at: f64, text: &str| answer(id, at, vec![Part::Text { text: text.into() }]);
    let old = case("a", NOW, vec![say("m1", NOW, "first"), say("m2", NOW + 1.0, "half")]);
    let new = case("a", NOW, vec![say("m2", NOW + 1.0, "whole"), say("m3", NOW + 2.0, "third")]);
    let both = index(vec![joined(&old, new)]);
    assert_eq!(both[0].case.records[0].messages.len(), 3);
    assert_eq!((ask(&both, "first").steps, ask(&both, "half").steps, ask(&both, "whole").steps), (1, 0, 1));
}

#[test]
fn a_newer_search_stops_the_old_one() {
    let query = Query::parse("hold", NOW, 0.0);
    assert!(search(&demo(), &query, Order::Best, NOW, &AtomicBool::new(true)).is_none());
}

#[test]
fn two_hundred_long_sessions_answer_while_typing() {
    let mut seed = 7u64;
    let mut next = |below: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % below
    };
    let common = ["the", "return", "const", "import", "token", "session", "error", "value", "file", "test"];
    let mut words = |count: u64| {
        (0..count)
            .map(|_| match next(3) {
                0 => common[next(10) as usize].to_owned(),
                1 => format!("name{}", next(4_000)),
                _ => format!("handler_{}", next(900)),
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let cases: Vec<Case> = (0..200)
        .map(|session| {
            let start = NOW - session as f64 * DAY / 4.0;
            let messages = (0..200)
                .map(|ix| {
                    let at = start + ix as f64 * 1_000.0;
                    let path = format!("src/part{}/file{}.ts", ix % 9, ix % 31);
                    let edit = json!({"files": [{"file": path, "patch": format!("@@ -1 +1 @@\n-{}\n+{}", words(8), words(8))}]});
                    let content = vec![
                        Part::Text { text: words(30) },
                        call("shell", json!({"command": words(5)}), &words(60), json!({"exit": ix % 7 / 6}), at),
                        call("edit", json!({"path": path}), "", edit, at),
                    ];
                    answer(&format!("m{ix}"), at, content)
                })
                .collect();
            case(&format!("s{session}"), start, messages)
        })
        .collect();
    let built = Instant::now();
    let all = index(cases);
    println!("built 200 indexes in {:?}", built.elapsed());
    for text in [
        "t",
        "to",
        "token",
        "token error",
        "handler_12 session -test",
        "\"token error\"",
        "src/part3/file3.ts",
        "is:failed token",
        "is:edit",
    ] {
        let started = Instant::now();
        let found = ask(&all, text);
        let took = started.elapsed();
        println!("{text:32} {:6} steps {took:?}", found.steps);
        assert!(took.as_millis() < 1_000, "{text} took {took:?}");
    }
}
