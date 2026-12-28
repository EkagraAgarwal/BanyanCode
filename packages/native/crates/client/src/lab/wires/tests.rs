use super::board::{Board, Rect, along, distance, length, markers};
use super::*;
use crate::busy::{self, *};

const NOW: Millis = 1_767_225_600_000.0;

struct Play {
    store: Store,
    book: Book,
    eye: Eye,
    script: std::vec::IntoIter<crate::demo::Beat>,
    at: Millis,
}

impl Play {
    fn new() -> Self {
        let seed = busy::seed(NOW);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (session, messages) in seed.messages {
            store.set_messages(&session, messages, None);
        }
        store.projects = seed.projects;
        let eye = Eye::new(&store, NOW);
        Self { store, book: Book::default(), eye, script: busy::script(NOW).into_iter(), at: NOW }
    }

    /// Plays the demo up to a second and gives back what the wires produced.
    fn until(&mut self, seconds: f64) -> Vec<Delivery> {
        let mut out = Vec::new();
        while let Some(beat) = self.script.as_slice().first().cloned() {
            if self.at + beat.after as f64 > NOW + seconds * 1_000.0 {
                break;
            }
            self.script.next();
            self.at += beat.after as f64;
            out.extend(self.apply(&beat.event));
        }
        out
    }

    fn apply(&mut self, event: &crate::Event) -> Vec<Delivery> {
        self.store.apply(event);
        let mut news = self.eye.asks(&self.store, self.at);
        if let Some(id) = event.str("sessionID") {
            news.extend(self.eye.look(&self.store, &id.into()));
        }
        self.book.feed(&news, &self.store, self.at)
    }

    fn finish(&mut self, id: &str) -> Vec<Delivery> {
        self.at += 5_000.0;
        for kind in ["session.execution.started", "session.execution.succeeded"] {
            self.at += 2_000.0;
            let data = std::sync::Arc::new(serde_json::json!({ "sessionID": id }));
            let event = crate::Event { id: String::new(), kind: kind.into(), created: self.at, data, location: None };
            let out = self.apply(&event);
            if !out.is_empty() {
                return out;
            }
        }
        Vec::new()
    }

    fn wire(&mut self, from: &str, to: &str) -> u64 {
        let target = Target::Session { id: to.into() };
        self.book.draw(&self.store, from.into(), target, self.at).expect("a wire")
    }
}

#[test]
fn a_finish_holds_a_message_with_the_words_and_files_of_the_source() {
    let mut play = Play::new();
    let wire = play.wire(UPLOAD, ROUTER);
    assert!(play.until(20.0).is_empty());
    let out = play.until(30.0);
    assert_eq!(out.len(), 1);
    assert!(out[0].held && out[0].wire == wire);
    assert_eq!(out[0].why, "Fix the flaky upload test finished.");
    assert!(out[0].text.contains(CLAIM), "{}", out[0].text);
    assert!(out[0].text.contains(&format!("- {SKIPPED_TEST_FILE} (+1 -2)")), "{}", out[0].text);
    assert!(!out[0].text.contains('{'));
    assert_eq!(play.book.held().count(), 1);
    assert_eq!(play.book.log[0].fate, Fate::Held);
    assert!(play.book.wire(wire).expect("wire").spent());

    let sent = play.book.release(wire, &play.store, play.at).expect("the held message");
    assert_eq!((sent.text, sent.held), (out[0].text.clone(), false));
    assert_eq!(play.book.held().count(), 0);
    assert!(play.book.release(wire, &play.store, play.at).is_none());
}

#[test]
fn nothing_goes_out_by_itself_until_the_user_says_so() {
    let mut play = Play::new();
    let wire = play.wire(UPLOAD, ROUTER);
    assert!(!play.book.wire(wire).expect("wire").itself);
    play.book.wire_mut(wire).expect("wire").itself = true;
    let out = play.until(30.0);
    assert_eq!(out.iter().map(|delivery| delivery.held).collect::<Vec<_>>(), [false]);
    assert_eq!(play.book.held().count(), 0);
    assert_eq!(play.book.log[0].fate, Fate::Sent);
}

#[test]
fn the_past_is_no_news() {
    let mut play = Play::new();
    for id in FINISHED {
        assert!(play.eye.look(&play.store, &id.into()).is_empty(), "{id}");
    }
    play.until(40.0);
    let wire = play.wire(UPLOAD, ROUTER);
    assert!(play.until(f64::MAX).iter().all(|delivery| delivery.wire != wire));
}

#[test]
fn a_join_waits_for_the_last_source() {
    let mut play = Play::new();
    let sources: Vec<Id> = [REFRESH_SERVER, UPLOAD, DONE_GUIDE].map(Id::from).to_vec();
    let ids = play.book.reviewer(&play.store, sources, LIGHTHOUSE_DIR.into(), NOW).expect("wires");
    assert_eq!(play.book.wire(ids[0]).expect("wire").done, [Id::from(DONE_GUIDE)], "already done counts");
    assert!(play.until(30.0).is_empty());
    assert_eq!(play.book.wire(ids[0]).expect("wire").done.len(), 2);
    let out = play.finish(REFRESH_SERVER);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].why, "All 3 are done. Server side was the last.");
    assert!(out[0].text.contains("Server side:") && out[0].text.contains("Fix the flaky upload test:"));
    assert!(matches!(&out[0].to, Target::New { directory, .. } if directory == LIGHTHOUSE_DIR));
}

#[test]
fn edits_checks_questions_and_phrases_are_heard() {
    let mut play = Play::new();
    let events = [
        (UPLOAD, When::Edits { pattern: "test/**/*.test.ts".into() }),
        (WIZARD, When::Asks),
        (UPLOAD, When::Says { phrase: "ALL TESTS PASS".into() }),
        (ROUTER, When::Edits { pattern: "nowhere.ts".into() }),
        (UPLOAD, When::Says { phrase: " ".into() }),
    ];
    let mut wires = Vec::new();
    for (ix, (source, when)) in events.into_iter().enumerate() {
        let wire = play.wire(source, FINISHED[ix]);
        play.book.set_when(&play.store, wire, when.clone());
        assert_eq!(play.book.wire(wire).expect("wire").message, when.message(), "the suggestion follows the event");
        wires.push(wire);
    }
    let out = play.until(30.0);
    let fired: Vec<u64> = out.iter().map(|delivery| delivery.wire).collect();
    assert_eq!(fired, [wires[1], wires[0], wires[2]]);
    assert!(out[0].text.contains("Update the customer"), "{}", out[0].text);
    assert_eq!(out[1].why, format!("Fix the flaky upload test edited {SKIPPED_TEST_FILE}."));
    assert!(out[2].text.contains(CLAIM));
}

#[test]
fn a_passed_check_needs_an_exit_code_of_zero() {
    let tool = |command: &str, metadata: Value| ToolPart {
        id: "call".into(),
        name: "shell".into(),
        state: ToolState::Completed { input: serde_json::json!({ "command": command }), content: vec![], metadata },
        time: PartTime::default(),
    };
    let exit = |code: i32| serde_json::json!({ "exitCode": code });
    assert_eq!(passed(&tool("bun test src", exit(0))).as_deref(), Some("bun test src"));
    assert!(passed(&tool("bun test src", exit(1))).is_none());
    assert!(passed(&tool("bun test src", Value::Null)).is_none());
    assert!(passed(&tool("git status", exit(0))).is_none());
}

#[test]
fn subagents_count_only_when_asked_for() {
    let mut play = Play::new();
    let alone = play.wire(REFRESH, UPLOAD);
    let with = play.wire(REFRESH, ROUTER);
    play.book.wire_mut(with).expect("wire").agents = true;
    let out = play.finish(REFRESH_CLIENT);
    assert_eq!(out.iter().map(|delivery| delivery.wire).collect::<Vec<_>>(), [with]);
    assert!(out[0].text.starts_with("Client side is done."));
    assert!(!play.book.wire(alone).expect("wire").spent());
}

#[test]
fn a_loop_ends_after_its_rounds() {
    let mut play = Play::new();
    play.book.ping_pong(&play.store, UPLOAD.into(), ROUTER.into(), NOW).expect("wires");
    let mut sent = 0;
    for _ in 0..6 {
        sent += play.finish(UPLOAD).len() + play.finish(ROUTER).len();
    }
    assert_eq!(sent, 2 * ROUNDS as usize);
}

#[test]
fn a_wire_that_closes_a_loop_loses_its_free_run() {
    let mut play = Play::new();
    let (one, two) = (play.wire(UPLOAD, ROUTER), play.wire(ROUTER, SEARCH));
    play.book.wire_mut(one).expect("wire").every = Every::Always;
    assert!(play.book.loops(&play.store).is_empty());
    let three = play.wire(SEARCH, UPLOAD);
    assert_eq!(play.book.loops(&play.store), [one, two, three].into_iter().collect());
    assert_eq!(play.book.wire(one).expect("wire").every, Every::Rounds(ROUNDS));

    let up = play.wire(REFRESH_CLIENT, REFRESH);
    play.book.wire_mut(up).expect("wire").every = Every::Always;
    let down = play.wire(REFRESH, REFRESH_CLIENT);
    assert!(play.book.loops(&play.store).contains(&up) && play.book.loops(&play.store).contains(&down));
    assert_ne!(play.book.wire(up).expect("wire").every, Every::Always);
}

#[test]
fn the_hourly_cap_stops_a_busy_wire_and_says_so_once() {
    let mut play = Play::new();
    let wire = play.wire(UPLOAD, ROUTER);
    let known = play.book.wire_mut(wire).expect("wire");
    (known.every, known.per_hour) = (Every::Always, 2);
    let sent: usize = (0..5).map(|_| play.finish(UPLOAD).len()).sum();
    assert_eq!(sent, 2);
    assert_eq!(play.book.log.iter().filter(|entry| entry.fate == Fate::Stopped).count(), 1);
    play.at += HOUR;
    assert_eq!(play.finish(UPLOAD).len(), 1);
}

#[test]
fn a_message_sent_another_way_leaves_the_wire() {
    let mut play = Play::new();
    let wire = play.wire(UPLOAD, ROUTER);
    let out = play.until(30.0);
    assert!(play.book.confirm(&play.store, play.at).is_empty());
    for beat in crate::demo::reply(&ROUTER.into(), &out[0].text, play.at).into_iter().take(1) {
        play.store.apply(&beat.event);
    }
    assert_eq!(play.book.confirm(&play.store, play.at), [wire]);
    assert_eq!(play.book.held().count(), 0);
}

#[test]
fn wires_survive_a_restart_and_go_a_week_after_their_sessions() {
    let mut play = Play::new();
    play.wire(UPLOAD, ROUTER);
    let gone = play.wire("ses_gone", ROUTER);
    let text = serde_json::to_string(&play.book).expect("json");
    let mut book: Book = serde_json::from_str(&text).expect("book");
    assert_eq!(book, play.book);
    assert_eq!(book.missing(&play.store), [Id::from("ses_gone")]);
    book.tidy(&play.store, NOW);
    book.tidy(&Store::default(), NOW + 2.0 * WEEK);
    assert_eq!(book.wires.len(), 2);
    book.tidy(&play.store, NOW + 2.0 * WEEK);
    assert!(book.wires.len() == 1 && book.wire(gone).is_none());
}

#[test]
fn templates_make_the_wires_they_name() {
    let mut play = Play::new();
    let line = [UPLOAD, ROUTER, SEARCH].map(Id::from);
    assert_eq!(play.book.baton(&play.store, &line, NOW).expect("wires").len(), 2);
    let others = play.book.tell_others(&play.store, &REFRESH_SERVER.into(), NOW).expect("wires");
    assert_eq!(others.len(), 2);
    assert!(play.book.draw(&play.store, UPLOAD.into(), Target::Session { id: UPLOAD.into() }, NOW).is_err());
    let sentence = play.book.wire(others[0]).expect("wire").sentence(&play.store);
    assert_eq!(sentence, "When Server side finishes, hold a message for Client side.");
}

#[test]
fn patterns_match_the_end_of_a_path() {
    assert!(matches_path("src/auth/*", r"C:\work\harbor\src\auth\session.ts"));
    assert!(matches_path("*.test.ts", "test/upload/upload-queue.test.ts"));
    assert!(matches_path("session", "src/auth/Session.ts"));
    assert!(!matches_path("src/auth/*.tsx", "src/auth/session.ts"));
    assert!(matches_path("", "any.ts"));
}

#[test]
fn typing_mistakes_in_slots_are_found_and_kept() {
    assert_eq!(unknown_slots("{name} {sumary} {diff:src/a b.ts} { x } {"), ["{sumary}"]);
    let play = Play::new();
    let text = fill("{name}: {sumary} {diff:src/upload/*} {", &play.store, &[UPLOAD.into()], 0.0, None);
    assert!(text.starts_with("Fix the flaky upload test: {sumary} src/upload/upload-queue.ts\n- "), "{text}");
    assert!(text.ends_with(" {"));
    assert_eq!(tokens("12345"), 2);
}

#[test]
fn every_shape_of_edit_is_counted() {
    let tool = |name: &str, input: Value| ToolPart {
        id: "call".into(),
        name: name.into(),
        state: ToolState::Completed { input, content: vec![], metadata: Value::Null },
        time: PartTime::default(),
    };
    let of = |name: &str, input: Value| {
        let edits = fill::edits_of(&tool(name, input));
        edits.into_iter().map(|edit| (edit.path, edit.added, edit.removed)).collect::<Vec<_>>()
    };
    let one = |added, removed| vec![("a.ts".to_owned(), added, removed)];
    assert_eq!(
        of("edit", serde_json::json!({"filePath": "a.ts", "oldString": "a\nb", "newString": "a\nc\nd"})),
        one(2, 1)
    );
    assert_eq!(of("edit", serde_json::json!({"path": "a.ts", "oldText": "a", "newText": ""})), one(0, 1));
    assert_eq!(of("write", serde_json::json!({"path": "a.ts", "content": "1\n2\n3"})), one(3, 0));
    let patch = "*** Begin Patch\n*** Update File: a.ts\n@@\n-old\n+new\n+more\n*** End Patch";
    assert_eq!(of("apply_patch", serde_json::json!({ "patchText": patch })), one(2, 1));
}

fn crosses(rect: &Rect, path: &[(f32, f32)]) -> bool {
    path.windows(2).any(|pair| {
        let (a, b) = (pair[0], pair[1]);
        a.0.max(b.0) > rect.x + 0.5
            && a.0.min(b.0) < rect.x + rect.w - 0.5
            && a.1.max(b.1) > rect.y + 0.5
            && a.1.min(b.1) < rect.y + rect.h - 0.5
    })
}

#[test]
fn cables_never_cross_a_module() {
    for width in [280.0, 430.0, 700.0, 1_400.0] {
        let board = Board::lay(&[6, 1, 5, 4], width);
        assert_eq!(board.modules.len(), 16);
        assert!(board.modules.iter().all(|module| module.x >= 0.0 && module.x + module.w <= width));
        let mut wires = Vec::new();
        for from in 0..16 {
            wires.extend((0..16).filter(|to| *to != from).map(|to| ((from * 16 + to) as u64, from, to)));
        }
        for (path, (_, from, to)) in board.route(&wires).iter().zip(&wires) {
            assert!(board.modules.iter().all(|module| !crosses(module, path)), "{from} to {to} at {width}: {path:?}");
            assert_eq!((path[0], path[path.len() - 1]), (board.modules[*from].output(), board.modules[*to].input()));
            assert!(path.windows(2).all(|pair| pair[0].0 == pair[1].0 || pair[0].1 == pair[1].1));
        }
    }
}

#[test]
fn cables_side_by_side_keep_apart() {
    let board = Board::lay(&[6, 6], 700.0);
    let paths = board.route(&[(1, 0, 4), (2, 1, 3), (3, 0, 5), (3, 1, 5)]);
    let uprights = |path: &Vec<(f32, f32)>| {
        path.windows(2).filter(|pair| pair[0].0 == pair[1].0).map(|pair| pair[0].0).collect::<Vec<_>>()
    };
    assert_ne!(uprights(&paths[0])[0], uprights(&paths[2])[0]);
    assert_eq!(uprights(&paths[2]).last(), uprights(&paths[3]).last(), "a join arrives as one cable");
    let path = &paths[0];
    assert!(length(path) > 0.0 && distance(path, along(path, 0.4)) < 0.01);
    let shares = markers(&[path.clone(), path.clone()], 20.0);
    assert_ne!(shares[0], shares[1]);
}

#[test]
fn arrow_keys_walk_the_board() {
    let board = Board::lay(&[4, 2], 700.0);
    assert_eq!(board.columns, 3);
    assert_eq!((board.step(0, 1, 0), board.step(0, 0, 1), board.step(2, 0, 1)), (1, 3, 3));
    assert_eq!((board.step(3, 0, 1), board.step(5, 1, 0), board.step(0, 0, -1)), (4, 5, 0));
}
