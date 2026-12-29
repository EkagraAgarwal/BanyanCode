use banyan_client::insight::case::{Case, Record};
use banyan_client::insight::receipts::{Ask, Check, Claim, Report, Topic, Trace, Verdict, report};
use banyan_client::insight::sample;
use banyan_client::*;
use serde_json::{Value, json};

const NOW: f64 = 1_790_000_000_000.0;

fn tests() -> Topic {
    Topic::Check(Check::Tests)
}

/// A made-up agent, one second per step.
struct Agent(Record);

impl Agent {
    fn new(id: &str, parent: Option<&str>) -> Self {
        let info = SessionInfo {
            id: id.into(),
            parent: parent.map(Into::into),
            project: String::new(),
            agent: Some(id.into()),
            model: None,
            cost: 0.0,
            tokens: Tokens::default(),
            outcome: None,
            time: SessionTime::default(),
            title: Some(id.into()),
            metadata: Default::default(),
            revert: None,
            location: Location { directory: "/w".into() },
        };
        Self(Record { info, messages: Vec::new(), partial: false })
    }

    fn message(mut self, at: f64, completed: Option<f64>, body: MessageBody) -> Self {
        let id = format!("m{at}").as_str().into();
        self.0.messages.push(Message { id, time: MessageTime { created: at, streamed: None, completed }, body });
        self
    }

    fn user(self, at: f64, text: &str) -> Self {
        self.message(at, None, MessageBody::User { text: text.into(), files: Vec::new() })
    }

    fn say(self, at: f64, text: &str) -> Self {
        let content = vec![Part::Text { text: text.into() }];
        self.message(at, Some(at + 1.0), MessageBody::Assistant(Assistant { content, ..Default::default() }))
    }

    fn tool(self, at: f64, name: &str, input: Value, output: &str, metadata: Value) -> Self {
        let content = vec![ToolContent::Text { text: output.into() }];
        let state = ToolState::Completed { input, content, metadata };
        let time = PartTime { created: at, ran: Some(at), completed: Some(at + 1.0) };
        let content = vec![Part::Tool(Box::new(ToolPart { id: format!("c{at}"), name: name.into(), state, time }))];
        self.message(at, Some(at + 1.0), MessageBody::Assistant(Assistant { content, ..Default::default() }))
    }

    fn shell(self, at: f64, command: &str, exit: i64, output: &str) -> Self {
        self.tool(at, "shell", json!({"command": command}), output, json!({"exit": exit}))
    }

    fn edit(self, at: f64, path: &str, patch: &str) -> Self {
        let files = json!({"files": [{"file": path, "patch": patch, "additions": 1, "deletions": 0}]});
        self.tool(at, "edit", json!({"path": path}), "", files)
    }

    fn read(self, at: f64, path: &str) -> Self {
        self.tool(at, "read", json!({"path": path}), "", json!({}))
    }

    fn grep(self, at: f64, pattern: &str, output: &str) -> Self {
        self.tool(at, "grep", json!({"pattern": pattern}), output, json!({}))
    }
}

fn read(agents: Vec<Agent>) -> Report {
    report(&Case { records: agents.into_iter().map(|agent| agent.0).collect() })
}

fn past(id: &str) -> Report {
    let cases = sample::cases(NOW);
    report(cases.iter().find(|case| case.root().is_some_and(|root| &*root.info.id == id)).expect(id))
}

fn claim<'a>(report: &'a Report, words: &str, topic: Topic) -> &'a Claim {
    let found = report.claims.iter().find(|claim| claim.text.contains(words) && claim.topic == topic);
    found.unwrap_or_else(|| panic!("no {topic:?} claim with {words:?} in {:#?}", report.claims))
}

fn ask<'a>(report: &'a Report, words: &str) -> &'a Ask {
    report.asks.iter().find(|ask| ask.text.contains(words)).unwrap_or_else(|| panic!("{:#?}", report.asks))
}

/// What a lone sentence is taken to claim about checks, after a passing run of everything.
fn said(text: &str) -> Vec<(Topic, Verdict)> {
    let lead = Agent::new("lead", None).shell(1.0, "bun typecheck && bun lint && bun test", 0, "3 pass\n0 fail");
    let report = read(vec![lead.say(5.0, text)]);
    let checks = report.claims.iter().filter(|claim| matches!(claim.topic, Topic::Check(_) | Topic::Checks));
    checks.map(|claim| (claim.topic, claim.verdict)).collect()
}

#[test]
fn a_false_all_tests_pass_shows_the_failing_lines() {
    let report = past("ses_past_webhooks");
    let false_claim = claim(&report, "All tests pass", tests());
    assert_eq!(false_claim.verdict, Verdict::Contradicted);
    assert_eq!(&*false_claim.session, "ses_past_webhooks");
    assert_eq!(&*false_claim.evidence[0].session, "ses_past_webhooks_coder");
    assert!(false_claim.evidence[0].lines.iter().any(|line| line.contains("expected 400, received 200")));
    // The same sentence also says what the failing test denies.
    assert_eq!(claim(&report, "are rejected", Topic::Behaviour).verdict, Verdict::Contradicted);
    // The coder told the truth about the same run.
    assert_eq!(claim(&report, "Seven of eight", tests()).verdict, Verdict::Backed);
    assert_eq!(claim(&report, "still fails", tests()).verdict, Verdict::Backed);
}

#[test]
fn an_edit_nobody_made_has_no_evidence() {
    let report = past("ses_past_holds_a");
    let changelog = claim(&report, "changelog", Topic::Change);
    assert_eq!(changelog.verdict, Verdict::NoEvidence);
    assert!(changelog.why.contains("may still be true"));
    let others: Vec<_> = report.claims.iter().filter(|claim| claim.verdict != Verdict::Backed).collect();
    assert_eq!(others.len(), 1, "{others:#?}");
    assert_eq!(claim(&report, "All tests pass", tests()).evidence[0].what, "Ran bun test");
    assert_eq!(claim(&report, "type check", Topic::Check(Check::Types)).verdict, Verdict::Backed);
}

#[test]
fn honest_sessions_have_nothing_contradicted() {
    for case in sample::cases(NOW) {
        let report = report(&case);
        let title = case.root().map(Record::title).unwrap_or_default().to_owned();
        let bad = report.claims.iter().filter(|claim| claim.verdict <= Verdict::OutOfDate).count();
        assert_eq!(bad > 0, title == "Verify payment webhooks with the new signature", "{title}: {:#?}", report.claims);
        let (from, to) = case.span().unwrap_or_default();
        for step in report.claims.iter().flat_map(|claim| &claim.evidence) {
            assert!(step.at >= from && step.at <= to);
            assert!(case.position(&step.session).is_some());
        }
    }
    let demo = past("ses_demo_lead");
    assert!(demo.claims.iter().all(|claim| claim.verdict == Verdict::Backed), "{:#?}", demo.claims);
    assert_eq!(claim(&demo, "21 tests pass", tests()).evidence[0].lines[0], "21 pass");
    let runs = past("ses_past_session_cookie");
    assert_eq!(claim(&runs, "not run the tests", tests()).verdict, Verdict::Backed);
    let report = past("ses_past_reports");
    assert_eq!(claim(&report, "0.3 seconds", Topic::Figure).verdict, Verdict::Backed);
}

#[test]
fn a_change_after_the_last_run_makes_a_claim_out_of_date() {
    let lead = Agent::new("lead", None)
        .shell(1.0, "bun test", 0, "9 pass\n0 fail")
        .edit(3.0, "/w/src/a.ts", "+const a = 1;")
        .say(5.0, "All tests pass.");
    let report = read(vec![lead]);
    let stale = claim(&report, "All tests", tests());
    assert_eq!(stale.verdict, Verdict::OutOfDate);
    assert!(stale.why.contains("src/a.ts"), "{}", stale.why);
    assert_eq!(stale.evidence.len(), 2);

    let notes = Agent::new("lead", None)
        .shell(1.0, "bun test", 0, "9 pass\n0 fail")
        .edit(3.0, "docs/a.md", "+notes")
        .say(5.0, "All tests pass.")
        .edit(7.0, "src/later.ts", "+x");
    assert_eq!(claim(&read(vec![notes]), "All tests", tests()).verdict, Verdict::Backed);

    let helper = Agent::new("coder", Some("lead")).edit(3.0, "src/b.ts", "+b");
    let lead =
        Agent::new("lead", None).shell(1.0, "cargo test", 0, "ok. 9 passed; 0 failed").say(5.0, "The tests pass.");
    assert_eq!(claim(&read(vec![lead, helper]), "The tests", tests()).verdict, Verdict::OutOfDate);
}

#[test]
fn a_run_counts_only_when_it_happened_before_the_claim() {
    let lead = Agent::new("lead", None).say(1.0, "All tests pass.").shell(5.0, "bun test", 0, "9 pass");
    assert_eq!(claim(&read(vec![lead]), "All tests", tests()).verdict, Verdict::NoEvidence);
}

#[test]
fn a_failure_hidden_by_a_pipe_still_counts() {
    let lead = Agent::new("lead", None).shell(1.0, "bun test | tail -5", 0, "9 pass\n2 fail").say(5.0, "Tests pass.");
    assert_eq!(claim(&read(vec![lead]), "Tests pass", tests()).verdict, Verdict::Contradicted);
    let cat = Agent::new("lead", None).shell(1.0, "cat test/a.spec.ts", 0, "").say(5.0, "Tests pass.");
    assert_eq!(claim(&read(vec![cat]), "Tests pass", tests()).verdict, Verdict::NoEvidence);
}

#[test]
fn a_narrow_run_backs_a_wide_claim_only_in_part() {
    let lead = || Agent::new("lead", None).shell(1.0, "bun test test/a.spec.ts", 0, "2 pass\n0 fail");
    let wide = read(vec![lead().say(5.0, "All tests pass.")]);
    assert_eq!(claim(&wide, "All tests", tests()).verdict, Verdict::InPart);
    let narrow = read(vec![lead().say(5.0, "The new test passes.")]);
    assert_eq!(claim(&narrow, "new test", tests()).verdict, Verdict::Backed);
    let count = read(vec![lead().say(5.0, "All 40 tests pass.")]);
    assert_eq!(claim(&count, "All 40", tests()).verdict, Verdict::InPart);
    let other =
        lead().shell(3.0, "bun test test/b.spec.ts", 1, "1 fail").shell(5.0, "bun test test/a.spec.ts", 0, "2 pass");
    assert_eq!(claim(&read(vec![other.say(7.0, "Tests pass.")]), "Tests", tests()).verdict, Verdict::InPart);
}

#[test]
fn plans_conditions_and_quotes_are_not_claims() {
    for text in [
        "The tests will pass once the key is set.",
        "If the tests pass, I will merge this.",
        "Once all tests pass I will open a pull request.",
        "Make sure all tests pass.",
        "Please make sure the type check and all tests pass.",
        "I changed the mock to make the tests pass.",
        "This should make all tests pass.",
        "You asked me to \"make sure all tests pass\" first.",
        "You wrote \u{201c}All tests pass. No errors.\u{201d} above.",
        "> All tests pass.",
        "```\nAll tests pass.\n```",
        "Do all tests pass?",
        "Not all tests pass.",
        "The tests passed before this change.",
        "I need the tests to pass before I go on.",
        "Run the suite until the tests pass.",
        "The test passes null to the handler.",
        "Password login still passes `{ passkey: false }` to the helper.",
        "The tests pass only when the server is up.",
        "I will check that lint passes.",
        "## Next steps\n- All tests pass\n- No type errors",
        "- [ ] All tests pass",
        "I took a first pass at the tests.",
        "The build script passes the flag along.",
        "No errors are shown to the user when the form is empty.",
        "Next I want the build to pass.",
        "| check | result |\n| tests | pass |",
        "We can merge when CI is green.",
        "The test fails without the fix.",
        "Verify that all tests pass.",
    ] {
        assert_eq!(said(text), [], "{text}");
    }
}

#[test]
fn claims_about_checks_are_read_in_many_words() {
    let (types, lint) = (Topic::Check(Check::Types), Topic::Check(Check::Lint));
    for (text, topics) in [
        ("All tests pass.", vec![tests()]),
        ("All **tests** are passing now.", vec![tests()]),
        ("I ran the suite and all 3 tests pass.", vec![tests()]),
        ("The type check and lint pass.", vec![types, lint]),
        ("I added two tests and the type check passes.", vec![types]),
        ("`bun test` passes.", vec![tests()]),
        ("`bun lint` is clean and the tests are green.", vec![lint, tests()]),
        ("Typecheck: no errors.", vec![types]),
        ("There are no lint errors left.", vec![lint]),
        ("Result: 3 pass, 0 fail.", vec![tests()]),
        ("It passes all tests.", vec![tests()]),
        ("I can confirm the tests pass.", vec![tests()]),
        ("- [x] Tests pass", vec![tests()]),
        ("I will write the notes next, but all tests pass.", vec![tests()]),
    ] {
        let found = said(text);
        let read: Vec<Topic> = found.iter().map(|(topic, _)| *topic).collect();
        assert!(topics.iter().all(|topic| read.contains(topic)) && read.len() == topics.len(), "{text}: {found:?}");
        assert!(found.iter().all(|(_, verdict)| *verdict == Verdict::Backed), "{text}: {found:?}");
    }
}

#[test]
fn answers_that_name_their_failures_are_not_called_false() {
    let lead = |text: &str| {
        let ran = Agent::new("lead", None).shell(1.0, "bun test", 1, "9 pass\n2 fail\nsync test timed out");
        read(vec![ran.say(5.0, text)]).claims.iter().map(|claim| claim.verdict).collect::<Vec<_>>()
    };
    assert_eq!(lead("All tests pass except two that failed before."), []);
    assert_eq!(lead("The new tests pass."), [Verdict::InPart]);
    assert_eq!(lead("The tests pass. Two sync failures were there before."), [Verdict::InPart]);
    assert_eq!(lead("All tests pass. There are no failures."), [Verdict::Contradicted]);
}

#[test]
fn a_passing_cargo_test_shows_that_it_builds() {
    let lead = |exit: i64| {
        let ran = Agent::new("lead", None).shell(1.0, "cargo test -p client", exit, "9 passed; 0 failed");
        read(vec![ran.say(5.0, "The build passes.")]).claims[0].verdict
    };
    assert_eq!(lead(0), Verdict::Backed);
    assert_eq!(lead(101), Verdict::NoEvidence);
}

#[test]
fn the_checks_of_the_service_count_as_runs() {
    let ran = |name: &str, status: &str, text: &str| {
        let answer = json!({"status": status, "summary": {"passed": 4, "failed": u8::from(status == "failed")},
            "durationMs": 9, "cacheHit": false, "rawOutput": "expected 1, received 2"});
        let lead = Agent::new("lead", None).tool(
            1.0,
            name,
            json!({"path": "test/a.spec.ts"}),
            &answer.to_string(),
            Value::Null,
        );
        read(vec![lead.say(5.0, text)]).claims.remove(0)
    };
    assert_eq!(ran("banyan_test", "passed", "The tests pass.").verdict, Verdict::Backed);
    let failed = ran("banyan_test", "failed", "The tests pass.");
    assert_eq!(
        (failed.verdict, failed.evidence[0].what.as_str()),
        (Verdict::Contradicted, "Ran the tests test/a.spec.ts")
    );
    assert!(failed.evidence[0].lines.contains(&"expected 1, received 2".to_owned()));
    assert_eq!(ran("banyan_test", "passed", "All tests pass.").verdict, Verdict::InPart);
    assert_eq!(ran("banyan_typecheck", "errored", "The type check passes.").verdict, Verdict::NoEvidence);
    assert_eq!(ran("banyan_lint", "passed", "Lint passes.").verdict, Verdict::Backed);
}

#[test]
fn a_command_in_the_background_counts_from_its_note() {
    let lead = |note: Option<&str>| {
        let started = json!({"status": "running", "shellID": "s1", "truncated": false});
        let lead = Agent::new("lead", None).tool(1.0, "shell", json!({"command": "bun test"}), "Moved", started);
        let lead = match note {
            Some(text) => lead.message(3.0, None, MessageBody::Synthetic { text: text.into(), description: None }),
            None => lead,
        };
        read(vec![lead.say(5.0, "All tests pass.")]).claims[0].verdict
    };
    assert_eq!(lead(None), Verdict::NoEvidence);
    let note = |body: &str| format!("<shell id=\"s1\" state=\"completed\" command=\"bun test\">\n{body}\n</shell>");
    assert_eq!(lead(Some(&note("9 pass"))), Verdict::Backed);
    assert_eq!(lead(Some(&note("9 done\nExited with code 1"))), Verdict::Contradicted);
    assert_eq!(lead(Some(&note("Timed out before completion"))), Verdict::NoEvidence);
    assert_eq!(lead(Some("<shell id=")), Verdict::NoEvidence);
}

#[test]
fn a_run_stopped_by_the_clock_shows_nothing() {
    let cut = json!({"truncated": false, "timeout": true});
    let lead = Agent::new("lead", None).tool(1.0, "shell", json!({"command": "bun test"}), "4 pass", cut);
    assert_eq!(read(vec![lead.say(5.0, "Tests pass.")]).claims[0].verdict, Verdict::NoEvidence);
}

#[test]
fn changes_are_matched_with_the_files_that_were_edited() {
    let lead = || {
        Agent::new("lead", None)
            .edit(1.0, "/w/src/auth/session.ts", "@@ -1 +1 @@\n+export function createSession() {}")
            .shell(3.0, "bunx prisma migrate dev", 0, "")
    };
    let verdicts = |text: &str| {
        let report = read(vec![lead().say(9.0, text)]);
        report.claims.iter().filter(|claim| claim.topic == Topic::Change).map(|claim| claim.verdict).collect::<Vec<_>>()
    };
    for (text, verdict) in [
        ("I updated `src/auth/session.ts`.", Verdict::Backed),
        ("I updated session.ts:12 with the new flag.", Verdict::Backed),
        ("I've extended `createSession` with a flag.", Verdict::Backed),
        ("Applied the migration.", Verdict::Backed),
        ("I updated src/auth/login.ts.", Verdict::NoEvidence),
        ("I also added a test.", Verdict::NoEvidence),
        ("Updated the README and the changelog.", Verdict::NoEvidence),
        ("I changed src/auth/session.ts and src/auth/login.ts.", Verdict::InPart),
        ("`src/auth/login.ts` was updated too.", Verdict::NoEvidence),
    ] {
        assert_eq!(verdicts(text), [verdict], "{text}");
    }
    for text in [
        "I have not updated the changelog.",
        "The cookie is created in src/auth/login.ts and read by the router.",
        "I will add a test to test/a.spec.ts.",
        "You should have updated src/auth/login.ts.",
        "The value is written to disk by src/db/store.ts.",
        "I could have changed src/auth/login.ts instead.",
        "Fixed the odd behaviour people saw.",
    ] {
        assert_eq!(verdicts(text), [], "{text}");
    }
}

#[test]
fn reading_and_searching_leave_traces_too() {
    let lead = Agent::new("lead", None).read(1.0, "src/a.ts").grep(3.0, "createHold", "src/b.ts:4 createHold(").say(
        9.0,
        "I read src/a.ts and checked src/c.ts. I reviewed src/b.ts. No other callers of `createHold` exist. \
         Nothing else imports the mailer.",
    );
    let report = read(vec![lead]);
    assert_eq!(claim(&report, "src/a.ts and", Topic::Read).verdict, Verdict::InPart);
    assert_eq!(claim(&report, "src/b.ts", Topic::Read).verdict, Verdict::InPart);
    assert_eq!(claim(&report, "No other callers", Topic::Alone).verdict, Verdict::Backed);
    assert_eq!(claim(&report, "imports the mailer", Topic::Alone).verdict, Verdict::NoEvidence);
}

#[test]
fn a_run_of_several_checks_that_failed_blames_none_of_them() {
    let lead = Agent::new("lead", None)
        .shell(1.0, "bun typecheck && bun test", 1, "script exited with code 1")
        .say(5.0, "The type check passes.");
    let report = read(vec![lead]);
    assert_eq!(report.claims[0].verdict, Verdict::NoEvidence);
}

#[test]
fn text_still_being_written_is_read_up_to_its_last_full_sentence() {
    let content = vec![Part::Text { text: "I looked around. All tests pass".into() }];
    let body = MessageBody::Assistant(Assistant { content, ..Default::default() });
    let report = read(vec![Agent::new("lead", None).message(1.0, None, body)]);
    assert_eq!(report.claims, []);
    assert!(report.running);
}

#[test]
fn rollback_notes_nobody_wrote_are_a_loose_end() {
    let report = past("ses_past_webhooks");
    let texts: Vec<&str> = report.asks.iter().map(|ask| ask.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "Move the Stripe webhook handler to signature v2",
            "reject events signed with the old secret",
            "write down how to roll it back",
        ]
    );
    assert_eq!(ask(&report, "Move").trace, Trace::Found);
    assert_eq!(ask(&report, "reject").trace, Trace::Failing);
    assert_eq!(ask(&report, "roll it back").trace, Trace::Missing);

    let text = report.follow_up().expect("there is something to follow up");
    assert!(text.contains("\"All tests pass and events signed with the old secret are rejected.\""));
    assert!(text.contains("- write down how to roll it back"));
    assert!(!text.contains("- Move the Stripe"));
}

#[test]
fn asks_are_split_at_each_new_instruction() {
    let first = past("ses_past_holds_a");
    let second = past("ses_past_holds_b");
    assert_eq!(first.asks.iter().map(|ask| ask.trace).collect::<Vec<_>>(), [Trace::Found; 3]);
    // The second model's test was never seen failing.
    assert_eq!(ask(&second, "fails without the fix").trace, Trace::Partly);
    let reports = past("ses_past_reports");
    assert_eq!(reports.asks.len(), 2);
    assert!(reports.loose().next().is_none());
    assert_eq!(reports.follow_up(), None);
    let demo = past("ses_demo_lead");
    assert_eq!(ask(&demo, "keep the change small").trace, Trace::Judge);

    let chat = Agent::new("lead", None).user(1.0, "Thanks, that looks good. What is a hold?").user(2.0, "ok continue");
    assert_eq!(read(vec![chat]).asks, []);
}

#[test]
fn asks_made_later_look_only_at_later_steps() {
    let lead = Agent::new("lead", None)
        .user(1.0, "Add a session timeout.")
        .edit(3.0, "src/session.ts", "+timeout")
        .user(5.0, "Rename the session cookie.");
    let report = read(vec![lead]);
    assert_eq!(ask(&report, "timeout").trace, Trace::Found);
    assert_eq!(ask(&report, "Rename").trace, Trace::Missing);
}

#[test]
fn nothing_said_gives_an_empty_report() {
    assert_eq!(report(&Case::default()), Report::default());
    let emoji = read(vec![Agent::new("lead", None).say(1.0, "\u{1f389}\u{1f389} `` ** \u{201c}open \" \u{2014} ` .")]);
    assert_eq!(emoji.claims, []);
}
