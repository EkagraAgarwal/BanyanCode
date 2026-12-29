use std::time::{Duration, Instant};

use serde_json::json;

use super::*;
use crate::demo;

const NOW: Millis = 1_798_480_800_000.0;
const HOUR: Millis = 3_600_000.0;

fn message(value: Value) -> Message {
    serde_json::from_value(value).unwrap()
}

fn user(id: &str, at: Millis, text: &str) -> Message {
    message(json!({ "id": id, "type": "user", "time": { "created": at }, "text": text }))
}

fn assistant(id: &str, at: Millis, agent: &str, content: Value) -> Message {
    message(json!({
        "id": id, "type": "assistant", "time": { "created": at }, "agent": agent,
        "model": { "id": "m", "providerID": "p" }, "content": content,
    }))
}

fn shell(id: &str, command: &str, output: &str, failed: bool) -> Value {
    let content = json!([{ "type": "text", "text": output }]);
    let input = json!({ "command": command });
    let state = if failed {
        json!({ "status": "error", "input": input, "content": content, "error": { "type": "e", "message": "exit code 1" } })
    } else {
        json!({ "status": "completed", "input": input, "content": content })
    };
    json!({ "type": "tool", "id": id, "name": "shell", "state": state })
}

fn put(index: &mut Index, session: &str, message: &Message) {
    index.put(&session.into(), &message.id, message.time.created, read(message));
}

fn card(title: &str) -> Card {
    Card { title: title.into(), updated: NOW - 50.0 * HOUR, ..Card::default() }
}

fn harbor() -> Index {
    let mut index = Index::default();
    index.put_session(&"a".into(), card("Passkey sign-in"));
    index.put_session(
        &"b".into(),
        Card { parent: Some("a".into()), agent: Some("coder".into()), ..card("Server routes") },
    );
    put(&mut index, "a", &user("a1", NOW - 30.0 * HOUR, "Add passkey login to the harbor app"));
    put(
        &mut index,
        "a",
        &assistant(
            "a2",
            NOW - 29.0 * HOUR,
            "build",
            json!([
                { "type": "reasoning", "text": "The session cookie is set in berthDelay." },
                { "type": "text", "text": "I will start with the Session Cookie, then the login sheet." },
                shell("c1", "bun test login", "3 pass", false),
            ]),
        ),
    );
    put(&mut index, "b", &user("b1", NOW - 2.0 * HOUR, "Write the login routes"));
    put(
        &mut index,
        "b",
        &assistant(
            "b2",
            NOW - HOUR,
            "coder",
            json!([
                { "type": "tool", "id": "c2", "name": "edit", "state": { "status": "completed",
                    "input": { "path": "src\\auth\\login.ts", "oldString": "createSession(id)" } } },
                shell("c3", "bun run typecheck", "error TS2307: no module ./passkey", true),
            ]),
        ),
    );
    index
}

fn ids(index: &Index, raw: &str) -> Vec<String> {
    let query = Query::parse(raw, Clock { now: NOW, offset: 0.0 });
    let mut ids: Vec<String> = index
        .search(&query, NOW)
        .groups
        .iter()
        .flat_map(|group| &group.hits)
        .map(|hit| {
            hit.call.clone().or(hit.message.as_ref().map(|id| id.to_string())).unwrap_or(hit.session.to_string())
        })
        .collect();
    ids.sort();
    ids
}

#[test]
fn words_must_all_match_and_may_be_half_typed() {
    let index = harbor();
    assert_eq!(ids(&index, "login"), ["a1", "a2", "b1", "c1", "c2"]);
    assert_eq!(ids(&index, "LOG rou"), ["b1"]);
    assert_eq!(ids(&index, "delay"), ["a2"]);
    assert_eq!(ids(&index, "login walrus"), [] as [&str; 0]);
    assert_eq!(ids(&index, "serv"), ["b"]);
    assert_eq!(ids(&index, "createsession"), ["c2"]);
}

#[test]
fn phrases_need_the_exact_text() {
    let index = harbor();
    assert_eq!(ids(&index, "\"session cookie\""), ["a2", "a2"]);
    assert_eq!(ids(&index, "\"cookie session\""), [] as [&str; 0]);
    assert_eq!(ids(&index, "createSession(id"), ["c2"]);
    assert_eq!(ids(&index, "\"(\""), ["c2"]);
}

#[test]
fn filters_narrow_and_alternatives_widen() {
    let index = harbor();
    assert_eq!(ids(&index, "tool:shell"), ["c1", "c3"]);
    assert_eq!(ids(&index, "tool:shell is:failed"), ["c3"]);
    assert_eq!(ids(&index, "tool:shell tool:edit agent:coder"), ["c2", "c3"]);
    assert_eq!(ids(&index, "tool:shell -is:failed"), ["c1"]);
    assert_eq!(ids(&index, "file:auth/login"), ["c2"]);
    assert_eq!(ids(&index, "is:thinking"), ["a2"]);
    assert_eq!(ids(&index, "is:session passkey"), ["a"]);
    assert_eq!(ids(&index, "login after:3h"), ["b1", "c2"]);
    assert_eq!(ids(&index, "is:message before:today"), ["a1", "a2"]);
}

#[test]
fn a_command_that_exits_with_an_error_has_failed() {
    let mut index = harbor();
    let ended = |code: i64| {
        json!([{ "type": "tool", "id": format!("exit{code}"), "name": "shell", "state": { "status": "completed",
            "input": { "command": "make" }, "metadata": { "exit": code } } }])
    };
    put(&mut index, "a", &assistant("a6", NOW, "build", ended(2)));
    put(&mut index, "a", &assistant("a7", NOW, "build", ended(0)));
    assert_eq!(ids(&index, "is:failed make"), ["exit2"]);
}

#[test]
fn a_leads_orders_are_not_the_users() {
    let index = harbor();
    assert_eq!(ids(&index, "from:me"), ["a1"]);
    let query = Query::parse("routes is:message", Clock::default());
    assert!(!index.search(&query, NOW).groups[0].hits[0].mine);
}

#[test]
fn titles_and_labels_come_first_and_then_the_newest() {
    let mut index = harbor();
    index.put_session(&"c".into(), card("Login page"));
    let query = Query::parse("login", Clock::default());
    let found = index.search(&query, NOW);
    assert_eq!(&*found.groups[0].session, "c");
    assert_eq!(found.total, 6);
    assert_eq!(found.sessions, 3);
    let server = found.groups.iter().find(|group| &*group.session == "b").unwrap();
    assert_eq!(server.parent.as_deref(), Some("Passkey sign-in"));
    let failed = Query::parse("is:failed", Clock::default());
    let hit = &index.search(&failed, NOW).groups[0].hits[0];
    assert_eq!((hit.label.as_str(), hit.failed), ("bun run typecheck", true));
}

#[test]
fn snippets_start_near_the_match() {
    let mut index = harbor();
    let long = format!("{} the Berth\nplan {}", "word ".repeat(200), "tail ".repeat(200));
    put(&mut index, "a", &user("a3", NOW, &long));
    let query = Query::parse("berth plan", Clock::default());
    let found = index.search(&query, NOW);
    let hit = &found.groups[0].hits[0];
    let marked: Vec<&str> = hit.snippet_marks.iter().map(|range| &hit.snippet[range.clone()]).collect();
    assert_eq!(marked, ["Berth", "plan"]);
    assert!(hit.snippet_marks[0].start < 50, "{}", hit.snippet);
    let around = index.around(hit, &query);
    assert_eq!(around.iter().map(|text| text.hit).collect::<Vec<_>>(), [false, true]);
    assert!(around[1].marks.iter().all(|range| around[1].text.get(range.clone()).is_some()));
}

#[test]
fn a_streaming_message_replaces_only_itself() {
    let mut index = harbor();
    let mut text = String::new();
    for word in ["Drawing", " the", " har", "bor", " walrus"] {
        text.push_str(word);
        let part = json!([{ "type": "text", "text": text }]);
        put(&mut index, "a", &assistant("a4", NOW, "build", part));
    }
    assert_eq!(ids(&index, "drawing harbor"), ["a4"]);
    assert_eq!(ids(&index, "walrus"), ["a4"]);
    put(&mut index, "a", &assistant("a4", NOW, "build", json!([{ "type": "text", "text": "Short" }])));
    assert_eq!(ids(&index, "walrus"), [] as [&str; 0]);
    assert_eq!(ids(&index, "short"), ["a4"]);
    index.remove(&"a".into(), &"a4".into());
    assert_eq!(ids(&index, "short"), [] as [&str; 0]);
    index.remove_session(&"b".into());
    assert_eq!(ids(&index, "login"), ["a1", "a2", "c1"]);
    assert_eq!(index.messages(), 2);
    assert!(index.chips("agent:").iter().all(|chip| chip.filter != "agent:coder"));
}

#[test]
fn an_index_kept_current_equals_one_built_at_once() {
    let messages: Vec<Message> = (0..60)
        .map(|at| user(&format!("m{at}"), at as f64, &format!("word{} word{} shared", at % 7, at % 5)))
        .collect();
    let mut kept = Index::default();
    let mut fresh = Index::default();
    for index in [&mut kept, &mut fresh] {
        index.put_session(&"a".into(), card("One"));
    }
    for message in messages.iter().rev() {
        put(&mut kept, "a", &user(&message.id, message.time.created, "something else entirely"));
    }
    for at in [3, 50, 7] {
        kept.remove(&"a".into(), &messages[at].id);
    }
    for message in &messages {
        put(&mut kept, "a", message);
        put(&mut fresh, "a", message);
    }
    for raw in ["word3", "word1 word2", "shared", "else", "wor"] {
        assert_eq!(ids(&kept, raw), ids(&fresh, raw), "{raw}");
    }
}

#[test]
fn chips_offer_what_is_there() {
    let index = harbor();
    let offered = |raw: &str| index.chips(raw).into_iter().map(|chip| (chip.filter, chip.on)).collect::<Vec<_>>();
    assert!(offered("").contains(&("agent:coder".into(), false)));
    assert_eq!(offered("login agent:co"), [("agent:coder".into(), false)]);
    assert_eq!(offered("file:LOG"), [("file:login.ts".into(), false)]);
    assert_eq!(offered("is:failed x")[0], ("is:failed".into(), true));
    assert_eq!(offered("before:2026-12-20"), [("before:2026-12-20".into(), true)]);
    assert!(offered("tool:sh").contains(&("tool:shell".into(), false)));
}

#[test]
fn counts_what_is_new() {
    let index = harbor();
    let query = Query::parse("is:failed", Clock::default());
    let (count, newest) = index.newer(&query, NOW - 20.0 * HOUR);
    assert_eq!((count, newest.unwrap().label.as_str()), (1, "bun run typecheck"));
    assert_eq!(index.newer(&query, NOW).0, 0);
}

#[test]
fn a_very_long_output_keeps_its_start_and_end() {
    let mut index = harbor();
    let output = format!("firstword {} lastword", "é filler\n".repeat(20_000));
    put(&mut index, "a", &assistant("a5", NOW, "build", json!([shell("c5", "make", &output, true)])));
    assert_eq!(ids(&index, "firstword lastword"), ["c5"]);
}

#[test]
fn the_demo_can_be_searched() {
    let seed = demo::seed(NOW);
    let mut index = Index::default();
    for info in &seed.sessions {
        index.put_session(&info.id, Card::of(info));
    }
    for (session, messages) in &seed.messages {
        for message in messages {
            index.put(session, &message.id, message.time.created, read(message));
        }
    }
    assert!(!ids(&index, "passkey").is_empty());
    assert!(!ids(&index, "file:session.ts").is_empty());
}

/// 200 sessions with 250 messages each. The limits are loose: the test build is slow and machines differ.
#[test]
fn stays_fast_with_fifty_thousand_messages() {
    const STEMS: [&str; 24] = [
        "session", "cookie", "login", "berth", "crane", "schedule", "route", "delay", "token", "index", "render",
        "canvas", "socket", "retry", "patch", "branch", "vessel", "harbor", "anchor", "signal", "worker", "queue",
        "layout", "theme",
    ];
    let mut dice = 7_u64;
    let mut roll = move |sides: usize| {
        dice = dice.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (dice >> 33) as usize % sides
    };
    let mut sentence =
        |words: usize| (0..words).map(|_| format!("{}{}", STEMS[roll(24)], roll(400))).collect::<Vec<_>>().join(" ");
    let mut texts = Vec::new();
    let mut bytes = 0;
    for session in 0..200 {
        for at in 0..250 {
            let id = format!("m{session}_{at}");
            let created = NOW - ((200 - session) * 250 - at) as f64 * 60_000.0;
            let message = match at % 5 {
                0 => user(&id, created, &sentence(20)),
                1 | 2 => assistant(&id, created, "coder", json!([{ "type": "text", "text": sentence(60) }])),
                3 => assistant(&id, created, "scout", json!([shell(&id, &sentence(4), &sentence(120), at % 25 == 3)])),
                _ => assistant(&id, created, "build", json!([{ "type": "reasoning", "text": sentence(40) }])),
            };
            let text = read(&message);
            bytes += text.iter().map(|text| text.body.len() + text.label.len()).sum::<usize>();
            texts.push((Id::from(format!("s{session}")), message.id.clone(), created, text));
        }
    }
    let mut index = Index::default();
    let started = Instant::now();
    for session in 0..200 {
        index.put_session(&format!("s{session}").into(), card(&format!("Session {session}")));
    }
    for (session, id, created, text) in texts {
        index.put(&session, &id, created, text);
    }
    let built = started.elapsed();
    assert_eq!(index.messages(), 50_000);

    let time = |raw: &str| {
        let query = Query::parse(raw, Clock { now: NOW, offset: 0.0 });
        let started = Instant::now();
        let found = index.search(&query, NOW);
        let took = started.elapsed();
        println!("  {raw:<34} {:>7} matches  {:>8.2} ms", found.total, took.as_secs_f64() * 1000.0);
        assert!(found.groups.iter().map(|group| group.hits.len()).sum::<usize>() <= LIMIT);
        took
    };
    println!("{} MB in 50000 messages, built in {:.0} ms", bytes / 1_000_000, built.as_secs_f64() * 1000.0);
    let queries = ["s", "login12", "login1 cookie2", "\"berth12 ", "is:failed", "crane3 agent:scout tool:shell", "zzz"];
    let slowest = queries.into_iter().map(time).max().unwrap_or_default();

    let started = Instant::now();
    let part = json!([{ "type": "text", "text": sentence(200) }]);
    put(&mut index, "s100", &assistant("m100_1", NOW, "coder", part));
    let update = started.elapsed();
    println!("  one changed message {:.2} ms", update.as_secs_f64() * 1000.0);

    assert!(built < Duration::from_secs(90), "built in {built:?}");
    assert!(slowest < Duration::from_secs(3), "slowest search {slowest:?}");
    assert!(update < Duration::from_millis(500), "update {update:?}");
}
