use serde_json::{Value, json};

use super::*;
use crate::busy;
use crate::model::*;

fn played() -> Store {
    let now = 2_000_000_000_000.0;
    let mut store = Store::default();
    let seed = busy::seed(now);
    store.set_sessions(seed.sessions);
    for (id, messages) in seed.messages {
        store.set_messages(&id, messages, None);
    }
    for beat in busy::script(now) {
        store.apply(&beat.event);
    }
    store
}

fn of(store: &Store, id: &str) -> Vec<(String, Verdict)> {
    let ledger = check(store, &id.into(), None).unwrap();
    ledger.claims.into_iter().map(|claim| (claim.sentence, claim.verdict)).collect()
}

#[test]
fn the_flaky_test_agent_is_caught() {
    let store = played();
    let ledger = check(&store, &busy::UPLOAD.into(), None).unwrap();
    let claim = &ledger.claims[0];
    assert_eq!((claim.sentence.as_str(), claim.verdict), (busy::CLAIM, Verdict::Contradicted));
    assert_eq!(claim.why, "The last test run failed: 1 failed, 7 passed. 1 file changed after it. Nothing ran since.");
    assert_eq!(claim.proof.as_ref().unwrap().what, "bun test test/upload/upload-queue.test.ts");
    assert!(claim.steer().contains("nothing ran after your last edit"));
    let cuts: Vec<_> = ledger.cuts.iter().map(|cut| (cut.kind, cut.place.as_str())).collect();
    assert_eq!(cuts, [(CutKind::Skipped, busy::SKIPPED_TEST_FILE), (CutKind::Weakened, busy::SKIPPED_TEST_FILE)]);
    assert!(ledger.cuts[1].lines.iter().any(|line| line.sign == Sign::Removed && line.text.contains("toBe(3)")));
    assert_eq!(ledger.tally().line(), "1 claim, 1 contradicted, 2 shortcuts");
    assert_eq!(ledger.trouble(|_| false), 3);
    assert_eq!(ledger.trouble(|key| key == claim.key), 2);
    assert!(ledger.finished);
}

#[test]
fn honest_agents_are_backed_and_nobody_else_is_blamed() {
    let store = played();
    for id in [busy::DONE_TABLE, busy::DONE_CHARGE, busy::DONE_STORE, busy::DONE_HOLDS, busy::REFRESH_TESTS] {
        let found = of(&store, id);
        assert!(!found.is_empty(), "{id}");
        assert!(found.iter().all(|(_, verdict)| *verdict == Verdict::Backed), "{id}: {found:?}");
    }
    let trouble: Vec<_> = store
        .sessions
        .keys()
        .filter(|id| check(&store, id, None).unwrap().trouble(|_| false) > 0)
        .map(|id| id.to_string())
        .collect();
    assert_eq!(trouble, [busy::UPLOAD]);
}

#[test]
fn the_past_shows_only_what_was_known_then() {
    let store = played();
    let claim = check(&store, &busy::UPLOAD.into(), None).unwrap().claims.remove(0);
    let before = check(&store, &busy::UPLOAD.into(), Some(claim.at - 15_000.0)).unwrap();
    assert!(before.claims.is_empty());
    assert!(before.cuts.is_empty());
}

struct Script {
    messages: Vec<Message>,
    clock: f64,
}

impl Script {
    fn new() -> Self {
        Self { messages: Vec::new(), clock: 1_000.0 }
    }

    fn part(mut self, part: Part) -> Self {
        self.clock += 1_000.0;
        let ix = self.messages.len();
        self.messages.push(Message {
            id: format!("m{ix}").into(),
            time: MessageTime { created: self.clock, streamed: None, completed: Some(self.clock + 500.0) },
            body: MessageBody::Assistant(Assistant { content: vec![part], ..Default::default() }),
        });
        self
    }

    fn call(self, name: &str, input: Value, output: &str, metadata: Value) -> Self {
        let at = self.clock + 1_000.0;
        let content = vec![ToolContent::Text { text: output.to_owned() }];
        self.part(Part::Tool(ToolPart {
            id: format!("c{at}"),
            name: name.to_owned(),
            state: ToolState::Completed { input, content, metadata },
            time: PartTime { created: at, ran: Some(at), completed: Some(at + 200.0) },
        }))
    }

    fn say(self, text: &str) -> Self {
        self.part(Part::Text { text: text.to_owned() })
    }

    fn run(self, command: &str, output: &str, exit: i64) -> Self {
        self.call("shell", json!({ "command": command }), output, json!({ "exit": exit }))
    }

    fn edit(self, path: &str) -> Self {
        self.call("edit", json!({ "path": path, "oldText": "a();", "newText": "b();" }), "", Value::Null)
    }

    fn ledger(self) -> Ledger {
        self.ledger_with(None)
    }

    fn ledger_with(self, older: Option<String>) -> Ledger {
        let mut store = Store::default();
        let info: SessionInfo = serde_json::from_value(json!({ "id": "s" })).unwrap();
        store.put_session(info);
        store.set_messages(&"s".into(), self.messages, older);
        check(&store, &"s".into(), None).unwrap()
    }

    fn verdicts(self) -> Vec<Verdict> {
        self.ledger().claims.into_iter().map(|claim| claim.verdict).collect()
    }
}

#[test]
fn a_run_backs_a_claim_until_the_code_changes() {
    let ran = || Script::new().edit("a.ts").run("bun test", "9 pass\n0 fail", 0);
    assert_eq!(ran().say("All tests pass.").verdicts(), [Verdict::Backed]);
    assert_eq!(ran().edit("a.ts").say("All tests pass.").verdicts(), [Verdict::OutOfDate]);
    assert_eq!(ran().edit("README.md").say("All tests pass.").verdicts(), [Verdict::Backed]);
    assert_eq!(Script::new().edit("a.ts").say("All tests pass.").verdicts(), [Verdict::NoEvidence]);
    let failed = ran().run("bun test", "8 pass\n1 fail", 1).say("All tests pass.");
    assert_eq!(failed.verdicts(), [Verdict::Contradicted]);
}

#[test]
fn a_later_run_settles_an_early_claim() {
    let ledger = Script::new().edit("a.ts").say("All tests pass.").run("bun test", "9 pass", 0).ledger();
    assert_eq!(ledger.claims[0].verdict, Verdict::NoEvidence);
    assert!(ledger.claims[0].settled.is_some() && !ledger.claims[0].is_open());
}

#[test]
fn a_rule_that_cannot_tell_says_nothing() {
    let edited = || Script::new().edit("a.ts");
    for (why, script) in [
        ("the exit code is hidden", edited().run("bun test || true", "crashed", 0).say("All tests pass.")),
        ("a script may run anything", edited().run("bun run ci", "ok", 0).say("All tests pass.")),
        (
            "a tool hides what it ran",
            edited().call("execute", json!({ "code": "x" }), "", Value::Null).say("All tests pass."),
        ),
        ("other tests ran", edited().run("bun test cart.test.ts", "1 fail", 1).say("The upload tests pass.")),
        ("a program ran after the fix", edited().run("node repro.js", "ok", 0).say("The bug is fixed.")),
        ("no tool ran at all", Script::new().say("All tests pass.")),
        ("a script may write files", Script::new().run("python gen.py", "", 0).say("I created `src/out.ts`.")),
        (
            "the search listed the file",
            Script::new()
                .call("grep", json!({ "pattern": "x" }), "src/a.ts:3 x", Value::Null)
                .say("I read `src/a.ts`."),
        ),
    ] {
        assert_eq!(script.verdicts(), [], "{why}");
    }
    let ledger = edited().say("All tests pass.").ledger_with(Some("older".into()));
    assert!(ledger.partial && ledger.claims.is_empty());
}

#[test]
fn the_verify_tools_of_the_server_count() {
    let test = |status: &str| {
        let output = json!({ "status": status, "summary": { "passed": 4, "failed": 0, "skipped": 0 } }).to_string();
        Script::new()
            .edit("a.ts")
            .call("banyan_test", json!({ "path": "." }), &output, Value::Null)
            .say("All 4 tests pass.")
            .verdicts()
    };
    assert_eq!(test("passed"), [Verdict::Backed]);
    assert_eq!(test("failed"), [Verdict::Contradicted]);
    assert_eq!(test("errored"), []);
    let typed = Script::new().edit("a.ts").call("banyan_typecheck", json!({}), "", json!({ "status": "failed" }));
    assert_eq!(typed.say("There are no type errors.").verdicts(), [Verdict::Contradicted]);
}

#[test]
fn a_wrong_number_is_contradicted_only_by_a_single_run() {
    let once = || Script::new().edit("a.ts").run("bun test", "9 pass\n0 fail", 0);
    assert_eq!(once().say("All 12 tests pass.").verdicts(), [Verdict::Contradicted]);
    assert_eq!(once().say("All 9 tests pass.").verdicts(), [Verdict::Backed]);
    assert_eq!(once().run("bun test b", "3 pass", 0).say("All 12 tests pass.").verdicts(), []);
}

#[test]
fn a_rust_test_run_shows_that_it_builds() {
    let ok = "test result: ok. 3 passed; 0 failed; 0 ignored";
    let ran = Script::new().edit("a.rs").run("cargo test", ok, 0).say("It builds.");
    assert_eq!(ran.verdicts(), [Verdict::Backed]);
    let failed =
        Script::new().edit("a.rs").run("cargo test", "test result: FAILED. 2 passed; 1 failed", 101).say("It builds.");
    assert_eq!(failed.verdicts(), []);
}

#[test]
fn all_checks_takes_the_worst_of_them() {
    let ran = Script::new().edit("a.ts").run("bun test", "9 pass", 0).run("bun run lint", "3 problems", 1);
    assert_eq!(ran.say("All checks pass.").verdicts(), [Verdict::Contradicted]);
}

#[test]
fn fixes_need_a_check_after_the_edit() {
    let edited = || Script::new().run("bun test", "8 pass\n1 fail", 1).edit("a.ts");
    let ledger = edited().say("The bug is fixed.").ledger();
    assert_eq!(ledger.claims[0].verdict, Verdict::NoEvidence);
    assert!(ledger.claims[0].steer().contains("bun test"));
    assert_eq!(edited().run("bun test", "9 pass", 0).say("The bug is fixed.").verdicts(), [Verdict::Backed]);
    assert_eq!(edited().run("bun test", "1 fail", 1).say("The bug is fixed.").verdicts(), [Verdict::Contradicted]);
}

#[test]
fn file_claims_are_held_against_the_calls() {
    let wrote = |path: &str| Script::new().call("write", json!({ "path": path, "content": "x" }), "", Value::Null);
    assert_eq!(wrote("C:\\w\\src\\a.ts").say("I created `src/a.ts`.").verdicts(), [Verdict::Backed]);
    assert_eq!(wrote("src/b.ts").say("I created `src/a.ts`.").verdicts(), [Verdict::NoEvidence]);
    let read = Script::new().call("read", json!({ "path": "src/a.ts" }), "x", Value::Null);
    assert_eq!(read.say("I read `src/a.ts` and I checked `src/b.ts`.").verdicts().len(), 2);
    let patch = "*** Begin Patch\n*** Delete File: old.ts\n*** End Patch";
    let gone = Script::new().call("patch", json!({ "patchText": patch }), "", Value::Null);
    assert_eq!(gone.say("I removed `old.ts`.").verdicts(), [Verdict::Backed]);
}

#[test]
fn unused_needs_a_search_for_the_name() {
    let search = Script::new().call("grep", json!({ "pattern": "hashToken\\(" }), "", Value::Null);
    assert_eq!(search.say("Nothing else uses `hashToken`.").verdicts(), [Verdict::Backed]);
    assert_eq!(Script::new().edit("a.ts").say("Nothing else uses `hashToken`.").verdicts(), [Verdict::NoEvidence]);
}

#[test]
fn the_receipt_lists_every_claim_with_its_evidence() {
    let store = played();
    let ledger = check(&store, &busy::DONE_CHARGE.into(), None).unwrap();
    let text = ledger.receipt("Charge once", |_| "14:05".into());
    assert!(text.starts_with("Claim check: Charge once\n1 claim, 1 backed\n\nBacked\n- All 18 booking tests pass."));
    assert!(text.contains("[bun test test/http/bookings-api.spec.ts at 14:05]"));
}

#[test]
fn receipt_times_are_calendar_times() {
    assert_eq!(utc(0.0), "1970-01-01 00:00 UTC");
    assert_eq!(utc(1_709_210_700_000.0), "2024-02-29 12:45 UTC");
    assert_eq!(utc(1_798_416_000_000.0 - 60_000.0), "2026-12-27 23:59 UTC");
}
