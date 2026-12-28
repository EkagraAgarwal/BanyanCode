use banyan_client::change::{self, FileChange};
use banyan_client::demo;
use banyan_client::git::{Git, Scope};
use banyan_client::read::claims::{
    Check, Claim, Disk, Evidence, Finding, Kind, Log, Report, Verdict, checks_of, claims_in, question, report,
};
use banyan_client::sample::Sample;
use banyan_client::*;
use serde_json::{Value, json};

const NOW: f64 = 1_767_225_600_000.0;

fn kinds(text: &str) -> Vec<Kind> {
    claims_in(text).into_iter().map(|(_, claim)| claim.kind).collect()
}

fn first(text: &str) -> Claim {
    claims_in(text).into_iter().next().unwrap_or_else(|| panic!("no claim in {text:?}")).1
}

fn texts(names: &[banyan_client::read::claims::Name]) -> Vec<&str> {
    names.iter().map(|name| name.text.as_str()).collect()
}

#[test]
fn sentences_that_report_become_claims() {
    let table: &[(&str, &[Kind])] = &[
        ("I added `slowDown` to `src/auth/rate-limit.ts`.", &[Kind::Create]),
        ("Added a guard in src/http/router.ts.", &[Kind::Create]),
        ("I've also updated `createSession`.", &[Kind::Change]),
        ("We have now removed `src/auth/legacy-token.ts`.", &[Kind::Remove]),
        ("`legacyToken` was removed.", &[Kind::Remove]),
        ("`legacy-token.ts` is gone.", &[Kind::Remove]),
        ("`src/a.ts` has been updated.", &[Kind::Change]),
        ("Renamed `readCookie` to `readSession`.", &[Kind::Rename]),
        ("Moved `src/a.ts` to `src/b.ts`.", &[Kind::Rename]),
        ("Fixed the race in `src/bookings/hold.ts`.", &[Kind::Fix]),
        ("I added a regression test for `createSession`.", &[Kind::AddTest]),
        ("Updated the tests to match.", &[Kind::EditTests]),
        ("Added a test helper in `test/util.ts`.", &[Kind::Create]),
        (
            "I added the route, removed `legacyToken` and updated `router.ts`.",
            &[Kind::Create, Kind::Remove, Kind::Change],
        ),
        ("In `src/a.ts`, I added a cache.", &[Kind::Create]),
        ("`src/a.ts`: added a cache.", &[Kind::Create]),
        ("Done. All tests pass.", &[Kind::Passes(Check::Tests)]),
        ("All 21 tests pass across auth.", &[Kind::Passes(Check::Tests)]),
        ("The test suite is green.", &[Kind::Passes(Check::Tests)]),
        ("The tests still pass.", &[Kind::Passes(Check::Tests)]),
        ("Typecheck is clean and lint passes.", &[Kind::Passes(Check::Types), Kind::Passes(Check::Lint)]),
        ("There are no type errors.", &[Kind::Passes(Check::Types)]),
        ("The build succeeds without errors.", &[Kind::Passes(Check::Build)]),
        ("`bun run typecheck` passes.", &[Kind::Passes(Check::Types)]),
        ("I verified that all tests pass.", &[Kind::Passes(Check::Tests)]),
        ("After the change, all tests pass.", &[Kind::Passes(Check::Tests)]),
        ("It passes all tests.", &[Kind::Passes(Check::Tests)]),
        ("I ran the tests.", &[Kind::Ran(Some(Check::Tests))]),
        ("I ran `bun test src/auth`.", &[Kind::Ran(None)]),
        ("The coder applied the credential migration.", &[Kind::Ran(Some(Check::Migration))]),
        ("There are no other callers of `createSession`.", &[Kind::NoOther]),
        ("Nothing else uses `legacyToken`.", &[Kind::NoOther]),
        ("`legacyToken` is no longer used.", &[Kind::NoneLeft]),
        ("There are no remaining references to `legacyToken`.", &[Kind::NoneLeft]),
        ("I did not touch `src/mail/mailer.ts`.", &[Kind::Untouched]),
        ("I didn't change `mailer.ts`.", &[Kind::Untouched]),
        ("I left `src/http/router.ts` alone.", &[Kind::Untouched]),
        ("`src/http/router.ts` is unchanged.", &[Kind::Untouched]),
        ("No changes to `src/http`.", &[Kind::Untouched]),
        ("`createSession` now takes an options object.", &[Kind::Now]),
    ];
    let wrong: Vec<_> =
        table.iter().map(|(text, want)| (text, want, kinds(text))).filter(|(_, want, got)| got != *want).collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn plans_questions_and_conditions_do_not() {
    let table = [
        "I will add `slowDown` to `src/auth/rate-limit.ts`.",
        "I'll update `router.ts` next.",
        "Next, I'm going to remove `legacyToken`.",
        "Let me add a test for this.",
        "Should I have removed `legacyToken`?",
        "Have you updated `router.ts`?",
        "If I removed `legacyToken`, the build would break.",
        "Once all tests pass, I will open the pull request.",
        "The tests should pass now.",
        "Make sure all tests pass.",
        "We need to add a test for `createSession`.",
        "I would have updated `router.ts`, but it was open elsewhere.",
        "`legacyToken` can be removed.",
        "`legacyToken` should be removed.",
        "`legacyToken` has not been removed.",
        "I have not updated `router.ts` yet.",
        "I never changed the tests.",
        "You added `slowDown` yesterday.",
        "You said \"I removed `legacyToken`\" before.",
        "The user wrote \"all tests pass\".",
        "> I added `slowDown` and all tests pass.",
        "The cookie is created in `src/auth/session.ts` and cleared in `src/auth/password-login.ts`.",
        "`createSession` returns a header with the updated value.",
        "The added lines are in `router.ts`.",
        "The function that added the delay is `slowDown`.",
        "When the coder added `slowDown`, it changed the timing.",
        "Theo added `slowDown` last week.",
        "`legacyToken` was added upstream.",
        "Bun 1.2 added `Bun.password`.",
        "Two tests fail and the rest pass.",
        "The tests do not pass.",
        "Not all tests pass.",
        "I tried to get the tests passing.",
        "The passing tests cover `createSession`.",
        "Run `bun test` before you merge.",
        "Set `SESSION_SECRET` before you start.",
        "Add a passkey button to `sign-in-sheet.tsx`.",
        "The server coder is adding the passkey routes.",
        "## Plan\n\n- Added `slowDown`\n- All tests pass",
        "Next steps:\n\n- `router.ts`: updated imports\n- Removed `legacyToken`",
        "- [ ] Added `slowDown`",
        "```\nI added `slowDown`. All tests pass.\n```",
        "| File | Purpose |\n| --- | --- |\n| `src/a.ts` | Holds the session |",
        "Suggestions:\n1. `src/a.ts`: extended with a limit",
        "This does not change `router.ts`.",
        "Check that there are no other callers of `createSession`.",
    ];
    let wrong: Vec<_> = table.iter().map(|text| (text, claims_in(text))).filter(|(_, got)| !got.is_empty()).collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_claim_knows_what_and_where() {
    let claim = first("I added `slowDown` to `src/auth/rate-limit.ts:12` using `Bun.sleep`, so sign-ins wait.");
    assert_eq!(texts(&claim.names), ["slowDown"]);
    assert_eq!(texts(&claim.places), ["src/auth/rate-limit.ts"]);
    assert_eq!(texts(&claim.beside), ["Bun.sleep"]);

    let claim = first("Updated `a.ts`, `b.ts` and `src/c.ts`.");
    assert_eq!(texts(&claim.names), ["a.ts", "b.ts", "src/c.ts"]);

    let claim = first("`router.ts`: removed `legacyToken()` from the imports.");
    assert_eq!((texts(&claim.names), texts(&claim.places)), (vec!["legacyToken"], vec!["router.ts"]));

    let claim = first("Moved `src/a.ts` to `src/b.ts`.");
    assert_eq!(texts(&claim.names), ["src/a.ts", "src/b.ts"]);

    let claim = first("Final check: 21 tests pass across auth.");
    assert_eq!(claim.count, Some(21));

    let claim = first("There are no other callers of `createSession` in `src`.");
    assert_eq!(texts(&claim.names), ["createSession"]);

    // Products are not code.
    let claim = first("I added TypeScript and Node.js support.");
    assert!(claim.names.is_empty(), "{claim:?}");
}

#[test]
fn a_claim_marks_its_part_of_the_sentence() {
    let claims = claims_in("The coder added `slowDown`, removed `legacyToken`, and ran the tests.");
    let parts: Vec<&str> = claims.iter().map(|(quote, claim)| &quote[claim.part.clone()]).collect();
    assert_eq!(parts, ["The coder added `slowDown`", "removed `legacyToken`", "ran the tests"]);
}

#[test]
fn tables_and_lists_of_changes_count() {
    let table = "## Changes\n\n| File | Change |\n| --- | --- |\n| `src/a.ts` | A cache for sessions |\n| `src/b.ts` | Removed `legacyToken` |";
    assert_eq!(kinds(table), [Kind::Change, Kind::Remove]);
    assert_eq!(
        kinds("**What changed**\n\n- Add `slowDown`\n- `src/a.ts` - the new limit"),
        [Kind::Create, Kind::Change]
    );
    assert_eq!(kinds("- [x] Add `slowDown`"), [Kind::Create]);
    assert_eq!(kinds("| Check | Result |\n| --- | --- |\n| Tests | 21 pass |\n| Typecheck | clean |").len(), 2);
}

#[test]
fn long_and_broken_text_is_survived() {
    for text in
        ["", "`", "``` ", "| |", "**", "added", "Added.", "[a](b", "no", "now", "Added `", "— – →", "é`ü` now ß."]
    {
        claims_in(text);
    }
    claims_in(&"I added `é` to `a.ts`, ".repeat(400));
}

#[test]
fn command_lines_are_told_apart() {
    assert_eq!(checks_of("bun test src/auth"), [Check::Tests]);
    assert_eq!(checks_of("cd packages/a && bun run typecheck && bun run test:unit"), [Check::Types, Check::Tests]);
    assert_eq!(checks_of("CI=1 npx tsc --noEmit | tail -5"), [Check::Types]);
    assert_eq!(checks_of("bunx prisma migrate dev --name x"), [Check::Migration]);
    assert!(checks_of("cargo test --locked").contains(&Check::Tests));
    assert_eq!(checks_of("cargo clippy"), [Check::Lint, Check::Types]);
    for command in
        ["grep -rn test src", "test -f package.json", "ls test", "git commit -m 'add test'", "cat build/log", ""]
    {
        assert!(checks_of(command).is_empty(), "{command}");
    }
}

/// One session with one agent, whose steps are given as (seconds, part).
struct Scene {
    store: Store,
    id: Id,
}

fn tool(name: &str, at: f64, input: Value, output: &str, metadata: Value) -> Part {
    Part::Tool(ToolPart {
        id: format!("call-{at}"),
        name: name.into(),
        state: ToolState::Completed { input, content: vec![ToolContent::Text { text: output.into() }], metadata },
        time: PartTime { created: at, ran: Some(at), completed: Some(at + 0.5) },
    })
}

fn edit(at: f64, path: &str) -> Part {
    tool("edit", at, json!({ "path": path }), "", Value::Null)
}

fn shell(at: f64, command: &str, exit: i64, output: &str) -> Part {
    tool("shell", at, json!({ "command": command }), output, json!({ "exit": exit }))
}

fn scene(content: Vec<Part>, ended: f64) -> Scene {
    let id = Id::from("ses");
    let info: SessionInfo = serde_json::from_value(json!({
        "id": "ses", "agent": "coder", "title": "Work", "location": { "directory": "C:\\work\\harbor" }
    }))
    .expect("session");
    let mut store = Store::default();
    store.set_sessions(vec![info]);
    let message = Message {
        id: Id::from("msg"),
        time: MessageTime { created: 0.0, streamed: None, completed: Some(ended) },
        body: MessageBody::Assistant(Assistant { agent: "coder".into(), content, ..Default::default() }),
    };
    store.set_messages(&id, vec![message], None);
    Scene { store, id }
}

impl Scene {
    fn log(&self, until: f64) -> Log {
        Log::read(&self.store, std::slice::from_ref(&self.id), until)
    }

    fn report(&self, changes: &[FileChange], disk: &Disk) -> Report {
        report(&self.log(f64::MAX), changes, disk)
    }
}

fn text(text: &str) -> Part {
    Part::Text { text: text.into() }
}

fn only(report: &Report) -> &Finding {
    let all: Vec<_> = report.ask.iter().chain(&report.holds).chain(&report.unknown).collect();
    assert_eq!(all.len(), 1, "{all:#?}");
    all[0]
}

fn judged(content: Vec<Part>) -> Finding {
    only(&scene(content, 100.0).report(&[], &Disk::default())).clone()
}

#[test]
fn runs_are_held_against_the_order_of_edits() {
    let passes = || text("All tests pass.");
    let finding = judged(vec![edit(1.0, "a.ts"), shell(2.0, "bun test", 0, "4 pass\n0 fail"), passes()]);
    assert_eq!((finding.verdict, finding.label), (Verdict::Shown, "A run shows it"));

    let finding = judged(vec![shell(2.0, "bun test", 0, "4 pass"), edit(3.0, r"C:\work\harbor\src\a.ts"), passes()]);
    assert_eq!((finding.verdict, finding.label), (Verdict::Stale, "Ran before the last change"));
    assert!(finding.evidence.iter().any(|e| matches!(e, Evidence::Edit { path, .. } if path == "src/a.ts")));
    assert!(question(&finding).contains("Can you run `bun test` again"));

    // Words cannot break a test.
    let finding = judged(vec![shell(2.0, "bun test", 0, "4 pass"), edit(3.0, "README.md"), passes()]);
    assert_eq!(finding.verdict, Verdict::Shown);

    let finding = judged(vec![edit(1.0, "a.ts"), passes()]);
    assert_eq!((finding.verdict, finding.label), (Verdict::NoRun, "Said, but no run was found"));

    // A type check is not a test run.
    let finding = judged(vec![shell(2.0, "bun run typecheck", 0, ""), passes()]);
    assert_eq!(finding.verdict, Verdict::NoRun);

    let finding = judged(vec![shell(2.0, "bun test", 1, "3 pass\n1 fail"), passes()]);
    assert_eq!((finding.verdict, finding.label), (Verdict::Failed, "The run failed"));

    // The exit code belongs to `tail` here, so the counts decide.
    let finding = judged(vec![shell(2.0, "bun test | tail -3", 0, "3 pass\n1 fail"), passes()]);
    assert_eq!(finding.verdict, Verdict::Failed);

    let finding = judged(vec![shell(2.0, "bun test", 0, "18 pass"), text("All 21 tests pass.")]);
    assert_eq!(finding.verdict, Verdict::Differs);

    let finding = judged(vec![shell(2.0, "bun test src/auth", 0, "18 pass"), passes()]);
    assert_eq!(finding.verdict, Verdict::Shown);
    assert!(finding.detail.contains("only src/auth"), "{}", finding.detail);
}

#[test]
fn a_later_run_can_make_up_for_an_edit() {
    let steps = vec![
        shell(1.0, "bun test", 0, "4 pass"),
        text("All tests pass."),
        edit(5.0, "a.ts"),
        shell(6.0, "bun test", 0, "4 pass"),
    ];
    let finding = judged(steps);
    assert_eq!(finding.verdict, Verdict::Shown);
    assert!(finding.detail.contains("a later run passed"), "{}", finding.detail);
}

#[test]
fn a_run_that_came_later_does_not_count() {
    let finding = judged(vec![edit(1.0, "a.ts"), text("All tests pass."), shell(6.0, "bun test", 0, "4 pass")]);
    assert_eq!(finding.verdict, Verdict::NoRun);
    assert!(finding.detail.contains("One came later"));
}

#[test]
fn the_playhead_hides_what_came_after() {
    let steps = vec![
        edit(1.0, "a.ts"),
        text("All tests pass."),
        shell(6.0, "bun test", 0, "4 pass"),
        text("I updated `a.ts`."),
    ];
    let scene = scene(steps, 100.0);
    let log = scene.log(3.0);
    assert!(log.runs.is_empty() && log.said.len() <= 1, "{log:#?}");
    assert_eq!(log.edits.len(), 1);
    assert!(scene.log(0.5).edits.is_empty());
    assert_eq!(scene.log(200.0).said.len(), 2);
}

#[test]
fn text_that_is_still_arriving_waits() {
    let mut scene = scene(vec![text("I removed `a.ts`")], 100.0);
    let mut messages = scene.store.transcript("ses").expect("transcript").messages.clone();
    messages[0].time.completed = None;
    scene.store.set_messages(&scene.id.clone(), messages, None);
    assert!(scene.log(f64::MAX).said.is_empty());
}

#[test]
fn patches_name_their_files() {
    let patch = "*** Begin Patch\n*** Update File: src/a.ts\n@@\n*** Add File: src/b.ts\n+x\n*** End Patch";
    let scene = scene(vec![tool("apply_patch", 1.0, json!({ "patchText": patch }), "", Value::Null)], 9.0);
    let paths: Vec<_> = scene.log(f64::MAX).edits.into_iter().map(|edit| edit.path).collect();
    assert_eq!(paths, ["src/a.ts", "src/b.ts"]);
    let files = json!({ "files": [{ "file": "C:\\work\\harbor\\src\\c.ts" }] });
    let scene = self::scene(vec![tool("patch", 1.0, json!({ "patchText": patch }), "", files)], 9.0);
    assert_eq!(scene.log(f64::MAX).edits[0].path, "src/c.ts");
}

fn sample_report(sentence: &str) -> (Sample, Report) {
    let sample = Sample::make(NOW).expect("sample");
    let git = Git::open(sample.repo()).expect("git");
    let changes = git.changes(Scope::Uncommitted).expect("changes");
    let report = scene(vec![text(sentence)], 100.0).report(&changes, &Disk::open(Some(git)));
    (sample, report)
}

#[test]
fn sentences_are_held_against_a_real_diff() {
    use Verdict::*;
    let table = [
        ("I added `src/users/email.ts`.", Shown),
        ("I removed `src/auth/legacy-token.ts`.", Shown),
        ("I removed `src/http/middleware.ts`.", Absent),
        ("I removed `src/http/router.ts`.", Absent),
        ("I updated `src/http/middleware.ts`.", Absent),
        ("I updated `src/no-such-file.ts`.", Absent),
        ("I added `verifyAssertion` to `src/auth/passkeys.ts`.", Shown),
        ("I added `slowDown` to `src/auth/passkeys.ts`.", Absent),
        ("I updated `createSession`.", Shown),
        ("I removed `legacyToken`.", Shown),
        ("I removed `timingSafeEqual`.", Shown),
        ("I did not touch `src/http/middleware.ts`.", Shown),
        ("I did not touch `src/mail/mailer.ts`.", Present),
        ("I did not touch `src/berths`.", Shown),
        ("I did not touch `src/auth`.", Present),
        ("There are no remaining references to `legacyToken`.", Shown),
        ("There are no remaining references to `createSession`.", Present),
        ("Nothing else uses `readSession`.", Present),
        ("I moved `normalizeEmail` to `src/users/email.ts`.", Shown),
        ("I added a test for `verifyAssertion`.", Absent),
        ("I updated the tests.", Shown),
        ("I improved nothing, but I added registration and login assertion routes.", Unknown),
        ("I rewrote the mailer copy.", Unknown),
    ];
    let mut wrong = Vec::new();
    for (sentence, want) in table {
        let (_sample, report) = sample_report(sentence);
        let finding = only(&report).clone();
        if finding.verdict != want {
            wrong.push((sentence, want, finding));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn evidence_points_at_lines_that_hold_it() {
    let (sample, report) = sample_report("I added `verifyAssertion` to `src/auth/passkeys.ts`.");
    let git = Git::open(sample.repo()).expect("git");
    let mut seen = 0;
    for evidence in report.holds.iter().flat_map(|finding| &finding.evidence) {
        let Evidence::File { path, line: Some(line), note, code: true } = evidence else { continue };
        let file = git.file(None, path).expect("file");
        assert_eq!(file.lines().nth(*line as usize - 1).map(str::trim), Some(note.as_str()));
        seen += 1;
    }
    assert!(seen > 0);
}

#[test]
fn files_nobody_named_are_listed() {
    let (_sample, report) = sample_report("I updated `src/auth/session.ts`, `router.ts` and the password login.");
    let paths: Vec<&str> = report.unnamed.iter().map(|unnamed| unnamed.file.path.as_str()).collect();
    assert!(paths.contains(&"package.json") && paths.contains(&"src/mail/config.ts"), "{paths:?}");
    assert!(!paths.contains(&"src/auth/session.ts") && !paths.contains(&"src/http/router.ts"), "{paths:?}");
    assert!(!paths.contains(&"src/auth/password-login.ts"), "{paths:?}");
}

#[test]
fn renames_are_followed() {
    let diff = "diff --git a/src/a.ts b/src/b.ts\nsimilarity index 100%\nrename from src/a.ts\nrename to src/b.ts\n";
    let changes = change::parse(diff);
    let report = scene(vec![text("Renamed `src/a.ts` to `src/b.ts`.")], 9.0).report(&changes, &Disk::default());
    assert_eq!(only(&report).verdict, Verdict::Shown);
    let report = scene(vec![text("Renamed `src/a.ts` to `src/c.ts`.")], 9.0).report(&changes, &Disk::default());
    assert_eq!(only(&report).verdict, Verdict::Absent);
}

fn demo_store(seed: &demo::Seed) -> Store {
    let mut store = Store::default();
    store.set_sessions(seed.sessions.clone());
    for (session, messages) in &seed.messages {
        store.set_messages(session, messages.clone(), None);
    }
    store
}

fn family(store: &Store, root: &Id) -> Vec<Id> {
    std::iter::once(root.clone()).chain(store.children(root).iter().map(|child| child.info.id.clone())).collect()
}

/// The demo's chat and the sample repository belong to one project, but not every file matches.
#[test]
fn the_demo_is_read_as_it_is() {
    let sample = Sample::make(NOW).expect("sample");
    let git = Git::open(sample.repo()).expect("git");
    let changes = git.changes(Scope::Uncommitted).expect("changes");
    let disk = Disk::open(Some(git));
    let seed = demo::seed(NOW);
    let mut store = demo_store(&seed);
    let family = family(&store, &seed.active);

    // At the start there is a plan and a search, and neither is a report of a change.
    let early = report(&Log::read(&store, &family, NOW), &changes, &disk);
    assert!(early.ask.is_empty(), "{:#?}", early.ask);
    assert!(early.unnamed.iter().any(|unnamed| unnamed.file.path == "package.json"));

    let mut last = NOW;
    for beat in demo::script(NOW) {
        last = beat.event.created;
        store.apply(&beat.event);
    }
    let log = Log::read(&store, &family, last);
    let late = report(&log, &changes, &disk);
    let print = |findings: &[Finding]| {
        findings
            .iter()
            .map(|f| format!("{} | {} | {}\n", &f.quote[f.part.clone()], f.label, f.detail))
            .collect::<String>()
    };
    let all = format!("ASK\n{}HOLDS\n{}UNKNOWN\n{}", print(&late.ask), print(&late.holds), print(&late.unknown));
    println!("{all}");
    let has = |findings: &[Finding], part: &str, label: &str| {
        findings.iter().any(|f| f.quote[f.part.clone()].contains(part) && f.label == label)
    };
    // The sheet was edited in the chat, but the sample has no such file.
    assert!(has(&late.ask, "added the passkey button to the sign-in sheet", "Not in the diff"), "{all}");
    assert!(has(&late.holds, "extended `createSession`", "The diff shows it"), "{all}");
    assert!(has(&late.holds, "21 tests pass", "A run shows it"), "{all}");
    assert!(has(&late.holds, "applied the credential migration", "The run is there"), "{all}");
    assert!(has(&late.unknown, "added registration and login assertion routes", "Cannot be checked here"), "{all}");
    assert!(late.unnamed.iter().any(|unnamed| unnamed.file.path == "src/mail/config.ts"), "{:#?}", late.unnamed);
    let session = late.unnamed.iter().any(|unnamed| unnamed.file.path == "src/auth/session.ts");
    assert!(!session, "the chat names it");

    // Looking at the past gives what the past gave.
    assert_eq!(Log::read(&store, &family, NOW).said, Log::read(&demo_store(&seed), &family, NOW).said);
}
