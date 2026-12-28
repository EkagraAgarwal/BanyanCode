use super::*;
use crate::busy::{self, *};
use crate::demo as scripted;

const NOW: f64 = 1_767_225_600_000.0;

fn at(seconds: f64) -> Store {
    let seed = busy::seed(NOW);
    let mut store = Store::default();
    store.set_sessions(seed.sessions);
    for (session, messages) in seed.messages {
        store.set_messages(&session, messages, None);
    }
    store.projects = seed.projects;
    let mut passed = 0;
    for beat in busy::script(NOW) {
        passed += beat.after;
        if passed as f64 > seconds * 1_000.0 {
            break;
        }
        store.apply(&beat.event);
    }
    store
}

fn play(store: &mut Store, beats: Vec<scripted::Beat>) {
    for beat in beats {
        store.apply(&beat.event);
    }
}

fn room(store: &Store) -> Vec<Seat> {
    seats(store, NOW + 30_000.0, false).0
}

fn find<'a>(seats: &'a [Seat], id: &str) -> &'a Seat {
    seats.iter().find(|seat| *seat.id == *id).expect("seat")
}

fn all(columns: &[&str]) -> Vec<String> {
    columns.iter().map(|&column| column.to_owned()).collect()
}

#[test]
fn the_room_holds_recent_agents_with_their_facts() {
    let store = at(30.0);
    let (seats, left_out) = seats(&store, NOW + 30_000.0, false);
    assert!(left_out >= 4, "old sessions stay out");
    assert!(seats.iter().all(|seat| *seat.id != *DONE_LEAK));
    assert_eq!(super::seats(&store, NOW, true).0.len(), store.sessions.len());

    let server = find(&seats, REFRESH_SERVER);
    assert_eq!((server.name.as_str(), server.project.as_str(), server.route), ("Server side", "harbor", Route::Steer));
    assert!(server.task.starts_with("Issue, store and rotate refresh tokens"));
    assert!(server.files.contains(&"src/auth/tokens.ts".to_owned()));
    assert_eq!(find(&seats, ROUTER).route, Route::Held);
    assert_eq!(find(&seats, WIZARD).route, Route::Held);
    assert_eq!(find(&seats, DONE_TABLE).route, Route::Prompt);
    assert!(find(&seats, WIZARD_PARSER).error.is_some());

    let projects: Vec<_> = seats.iter().map(|seat| seat.project.as_str()).collect();
    let mut grouped = projects.clone();
    grouped.dedup();
    assert_eq!(grouped, ["harbor", "lighthouse", "tidepool"]);
    let lead = seats.iter().position(|seat| *seat.id == *REFRESH);
    assert!(lead < seats.iter().position(|seat| *seat.id == *REFRESH_SERVER));
}

#[test]
fn quick_sets_follow_what_agents_do() {
    let seats = room(&at(30.0));
    let sets = quick_sets(&seats);
    let set = |label: &str| sets.iter().find(|set| set.label == label).map(|set| set.ids.len());
    assert!(set("Everyone working") >= Some(6), "{sets:?}");
    assert_eq!(set("Waiting for you"), Some(2));
    assert!(set("All in harbor") >= Some(5));
    let auth = sets.iter().find(|set| set.label == "Touched src/auth").expect("folder set");
    assert!(auth.ids.iter().any(|id| **id == *REFRESH_SERVER) && auth.ids.iter().any(|id| **id == *REFRESH_CLIENT));
    assert!(sets.iter().any(|set| set.label.starts_with("Using deepseek")));
    assert!(sets.iter().all(|set| !set.ids.is_empty()));
    assert!(quick_sets(&[]).is_empty());
}

#[test]
fn slots_take_each_agents_own_facts() {
    let seats = room(&at(30.0));
    let server = find(&seats, REFRESH_SERVER);
    let text = fill("{name} in {project}: {files}. {last error}. {other} fn main() {}", server);
    assert!(text.starts_with("Server side in harbor: src/auth/"), "{text}");
    assert!(text.ends_with("no error. {other} fn main() {}"), "{text}");
    let bare = Seat { files: Vec::new(), task: String::new(), error: None, ..server.clone() };
    assert_eq!(fill("{task} {files} {last error}", &bare), "your task no files yet no error");
}

#[test]
fn a_roll_call_collects_the_scripted_answers() {
    let mut store = at(30.0);
    let seats = room(&store);
    let chosen = [REFRESH_SERVER, REFRESH_CLIENT, DONE_TABLE].map(|id| find(&seats, id));
    let now = NOW + 30_000.0;
    let mut call = RollCall::new(now, PRESETS[0].question, all(PRESETS[0].columns), &chosen);
    assert_eq!(call.collect(&store), (0, false));
    assert_eq!(call.progress(&chosen[0].id, &store), Progress::Sent);

    let (server, client) = (chosen[0].id.clone(), chosen[1].id.clone());
    let mut beats = demo::play(&store, &server, &call.message(), &call.columns, now).expect("script");
    let reached = beats.iter().position(|beat| beat.event.kind.ends_with("delivered")).expect("delivery");
    let mut answer = beats.split_off(reached + 1);
    play(&mut store, beats);
    assert_eq!(call.progress(&server, &store), Progress::Read);
    let rest = answer.split_off(answer.len() / 2);
    play(&mut store, answer);
    assert_eq!(call.collect(&store).0, 0, "a half written answer does not count");
    play(&mut store, rest);
    let beats = demo::play(&store, &client, &call.message(), &call.columns, now).expect("script");
    play(&mut store, beats);
    assert_eq!(call.collect(&store), (2, true));
    assert_eq!(call.collect(&store), (0, false));
    assert!(!call.is_done());

    let read = readings(&call);
    assert_eq!(read[0].cells[1].as_deref(), Some("Nothing"));
    assert!(read[0].took > 1_000.0 && read[0].took < 20_000.0, "{}", read[0].took);
    let findings = agreement(&call.columns, &read);
    assert!(
        findings
            .contains(&Finding::SameFile { file: CONFLICT_FILE.into(), agents: vec![server.clone(), client.clone()] }),
        "{findings:?}"
    );
    assert!(findings.contains(&Finding::Waits { waits: client, on: server, reason: Reason::Named }), "{findings:?}");
}

#[test]
fn any_text_counts_when_the_form_was_ignored() {
    let mut store = at(30.0);
    let id = find(&room(&store), DONE_TABLE).id.clone();
    let seats = room(&store);
    let now = NOW + 31_000.0;
    let mut call = RollCall::new(now, "How are you?", all(&["Doing"]), &[find(&seats, DONE_TABLE)]);
    play(&mut store, scripted::reply(&id, &call.message(), now));
    assert_eq!(call.collect(&store).0, 1);
    let read = readings(&call);
    assert!(read[0].text.starts_with("This reply is scripted"));
    assert_eq!(call.progress(&id, &store), Progress::Answered);
}

#[test]
fn an_agent_that_stops_without_a_word_is_silent() {
    let mut store = at(30.0);
    let seats = room(&store);
    let seat = find(&seats, DONE_TABLE);
    let now = NOW + 31_000.0;
    let mut call = RollCall::new(now, "Still there?", Vec::new(), &[seat]);
    let mut beats = scripted::reply(&seat.id, &call.message(), now);
    beats.retain(|beat| !beat.event.kind.contains(".text."));
    play(&mut store, beats);
    assert_eq!(call.collect(&store).0, 0);
    assert_eq!(call.progress(&seat.id, &store), Progress::Silent);
}

fn said(id: &str, directory: &str, cells: [&str; 3]) -> Reading {
    Reading {
        id: id.into(),
        name: format!("Agent {id}"),
        directory: directory.into(),
        text: cells.join("\n"),
        took: 1.0,
        cells: cells.iter().map(|cell| Some((*cell).to_owned())).collect(),
    }
}

#[test]
fn agreement_links_blockers_by_words_and_spots_a_deadlock() {
    let columns = all(PRESETS[0].columns);
    let a = said("a", "/x", ["the invoice export", "waiting for the address migration schema", "nothing"]);
    let b = said("b", "/x", ["running the address schema migration", "none", "docs.md"]);
    let found = agreement(&columns, &[a.clone(), b.clone()]);
    let [Finding::Waits { waits, on, reason: Reason::Words(words) }] = &found[..] else { panic!("{found:?}") };
    assert_eq!((&**waits, &**on, words.len()), ("a", "b", 3));

    let elsewhere = Reading { directory: "/y".into(), ..b.clone() };
    assert!(agreement(&columns, &[a.clone(), elsewhere]).is_empty(), "other folders do not meet");

    let stuck = said("b", "/x", ["the address schema migration", "agent a must finish", "docs.md"]);
    assert_eq!(agreement(&columns, &[a, stuck]), [Finding::Deadlock { a: "a".into(), b: "b".into() }]);
}

#[test]
fn free_answers_only_count_files_about_the_future() {
    let free = |id: &str, text: &str| Reading { cells: Vec::new(), text: text.into(), ..said(id, "/x", ["", "", ""]) };
    let a = free("a", "I changed src/a.ts. Next I will change src/b.ts.");
    let b = free("b", "I am going to edit b.ts and src/c.ts");
    let c = free("c", "I read src/c.ts and src/a.ts before.");
    let found = agreement(&[], &[a, b, c]);
    assert_eq!(found, [Finding::SameFile { file: "src/b.ts".into(), agents: vec!["a".into(), "b".into()] }]);
}

#[test]
fn a_second_roll_call_says_what_did_not_move() {
    let store = at(30.0);
    let seats = room(&store);
    let seat = find(&seats, SEARCH);
    let call = |text: &str| {
        let mut call = RollCall::new(NOW, "Q", all(PRESETS[0].columns), &[seat]);
        call.asked[0].answer = Some(Answer { text: text.into(), ..Default::default() });
        call
    };
    let first = call("Doing: the limit\nIn the way: the order test still fails\nNext: rank first");
    let second = call("Doing: ranking rows\nIn the way: the order test fails still\nNext: commit");
    let third = call("Doing: ranking rows\nIn the way: nothing\nNext: write docs");
    assert_eq!(compare(&second, &first, &seat.id), Some(Since::Still("In the way".into())));
    assert_eq!(compare(&third, &first, &seat.id), Some(Since::Moved));
    let mut memory = Memory::default();
    for call in [first, second, third] {
        memory.add_call(call);
    }
    assert_eq!(
        memory.before(2).map(|call| call.asked[0].answer.clone()),
        Some(memory.calls[1].asked[0].answer.clone())
    );
    let kept: Memory = serde_json::from_str(&serde_json::to_string(&memory).expect("json")).expect("memory");
    assert_eq!(kept, memory);
}

#[test]
fn a_decision_reaches_those_told_and_finds_newcomers() {
    let mut store = at(30.0);
    let now = NOW + 30_000.0;
    let seats = room(&store);
    let told = [find(&seats, REFRESH_SERVER), find(&seats, REFRESH_CLIENT)];
    let mut decision = Decision::new("Tokens live 15 minutes, not 60", now, &told);
    assert_eq!((decision.told.len(), decision.heard()), (2, 0));
    assert!(!decision.listen(&store));

    play(&mut store, scripted::reply(&told[0].id, &decision.message(), now));
    assert!(decision.listen(&store));
    assert_eq!(decision.heard(), 1);

    assert!(decision.untold(&seats).iter().any(|seat| *seat.id == *SEARCH), "it works in harbor and was not told");
    assert!(decision.untold(&seats).iter().all(|seat| seat.project == "harbor"));
    assert!(decision.newcomers(&seats).is_empty(), "all started before the decision");

    let mut info = store.session(SEARCH).expect("session").info.clone();
    info.id = "ses_late".into();
    info.time.created = now + 5_000.0;
    store.put_session(info);
    store.set_active(&["ses_late".into()]);
    let later = room(&store);
    let new: Vec<_> = decision.newcomers(&later).iter().map(|seat| seat.id.to_string()).collect();
    assert_eq!(new, ["ses_late"]);
    decision.retired = Some(now);
    assert!(decision.newcomers(&later).is_empty());
}

#[test]
fn the_script_speaks_to_every_shipped_question() {
    let store = at(30.0);
    for preset in &PRESETS {
        let columns = all(preset.columns);
        for id in [REFRESH, REFRESH_SERVER, SEARCH, UPLOAD, ROUTER, WIZARD, MIGRATE] {
            let text = demo::answer(id, &columns).expect("answer");
            assert!(parse::split(&text, &columns)[0].is_some(), "{id}: {text}");
            assert!(store.session(id).is_some());
        }
        assert!(ask(preset.question, &columns).contains(&format!("{}: ...", columns[0])));
    }
    assert_eq!(demo::answer(SEARCH, &all(&["Mood"])), None);
    assert_eq!(super::columns(" Doing:, next,, doing ,Risk"), ["Doing", "next", "Risk"]);
}
