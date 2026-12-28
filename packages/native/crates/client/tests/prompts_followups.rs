use banyan_client::RunState;
use banyan_client::model::*;
use banyan_client::prompts::followups::*;
use serde_json::{Value, json};

const DIR: &str = r"C:\work\app";

fn message(at: f64, value: Value) -> Message {
    let mut value = value;
    value["id"] = json!(format!("msg_{at}"));
    value["time"] = json!({ "created": at, "completed": at });
    serde_json::from_value(value).unwrap()
}

fn user(at: f64, text: &str) -> Message {
    message(at, json!({ "type": "user", "text": text }))
}

fn idle(at: f64, outcome: &str, error: Option<(&str, &str)>) -> Message {
    let error = error.map(|(kind, message)| json!({ "type": kind, "message": message }));
    message(at, json!({ "type": "idle", "outcome": outcome, "error": error }))
}

fn agent(at: f64, parts: Vec<Value>) -> Message {
    message(at, json!({ "type": "assistant", "finish": "stop", "content": parts }))
}

fn says(at: f64, text: &str) -> Message {
    agent(at, vec![json!({ "type": "text", "text": text })])
}

fn tool(at: f64, name: &str, input: Value, output: &str, metadata: Value) -> Value {
    json!({
        "type": "tool",
        "id": format!("call_{at}"),
        "name": name,
        "time": { "created": at, "completed": at },
        "state": {
            "status": "completed",
            "input": input,
            "content": [{ "type": "text", "text": output }],
            "metadata": metadata,
        },
    })
}

fn shell(at: f64, command: &str, exit: i64, output: &str) -> Message {
    agent(at, vec![tool(at, "shell", json!({ "command": command }), output, json!({ "exit": exit }))])
}

fn edit(at: f64, path: &str, patch: &str) -> Message {
    let files = json!({ "files": [{ "file": path, "patch": patch }] });
    agent(at, vec![tool(at, "edit", json!({ "path": path }), "Edited", files)])
}

const LINES: &str = "@@ -1,2 +1,8 @@\n a\n+1\n+2\n+3\n+4\n+5\n+6\n-b\n";

fn look(messages: &[Message]) -> Vec<Suggestion> {
    suggest(&[Told { title: "Lead", messages }], DIR, RunState::Idle)
}

fn kinds(messages: &[Message]) -> Vec<Kind> {
    look(messages).into_iter().map(|suggestion| suggestion.kind).collect()
}

fn only(messages: &[Message], kind: Kind) -> Suggestion {
    look(messages).into_iter().find(|suggestion| suggestion.kind == kind).unwrap_or_else(|| panic!("no {kind:?}"))
}

#[test]
fn clean_work_needs_nothing() {
    let done = [
        user(1., "Fix the date"),
        edit(2., r"C:\work\app\src\date.ts", LINES),
        edit(3., r"C:\work\app\src\date.test.ts", LINES),
        shell(4., "bun test src/date.test.ts", 0, "4 pass\n0 fail"),
        says(5., "The date is right now. I did not change the public API. All 4 tests pass."),
        idle(6., "succeeded", None),
    ];
    assert_eq!(look(&done), []);
}

#[test]
fn a_plain_answer_needs_nothing() {
    let answered =
        [user(1., "What does this do?"), says(2., "What is it for? It parses dates.\n\nIt also formats them.")];
    assert_eq!(look(&answered), []);
    assert_eq!(look(&[]), []);
    assert_eq!(look(&[user(1., "hello")]), []);
    assert_eq!(kinds(&[user(1., "hi"), says(2., "Hello. Is there anything else I can do?")]), []);
}

#[test]
fn nothing_is_suggested_while_it_works() {
    let messages = [user(1., "go"), shell(2., "bun test", 1, "1 fail")];
    assert_eq!(suggest(&[Told { title: "", messages: &messages }], DIR, RunState::Working), []);
}

#[test]
fn a_failed_check_comes_with_its_telling_lines() {
    let output = "$ cargo test\n\u{1b}[31mrunning 3 tests\u{1b}[0m\ntest a ... ok\ntest tëst ... FAILED\n\u{1b}[31mthread panicked at src/a.rs:4\u{1b}[0m\r\n0 failed in other\n";
    let failed = [user(1., "go"), shell(2., "cd crates && cargo test", 101, output), says(3., "Done.")];
    let fix = only(&failed, Kind::Failure);
    assert_eq!(fix.title, "Fix this failure");
    assert_eq!(fix.why, "`cd crates && cargo test` failed: test tëst ... FAILED");
    assert!(fix.prompt.contains("```\ntest tëst ... FAILED\nthread panicked at src/a.rs:4\n```"), "{}", fix.prompt);
    assert!(fix.prompt.contains("cd crates && cargo test"));
}

#[test]
fn a_failure_that_went_through_later_is_settled() {
    let fixed = [
        user(1., "go"),
        shell(2., "bun test src/a.test.ts", 1, "1 fail"),
        shell(3., "bunx prisma migrate dev --name x", 1, "Error: P1001"),
        shell(4., "bunx prisma migrate dev --name x --force", 0, ""),
        shell(5., "CI=1 bun test", 0, "9 pass"),
    ];
    assert_eq!(kinds(&fixed), []);
    let other = [user(1., "go"), shell(2., "bun test", 1, "1 fail"), shell(3., "bun run lint", 0, "")];
    assert_eq!(kinds(&other), [Kind::Failure]);
    let compose = [user(1., "go"), shell(2., "docker compose up", 1, "error"), shell(3., "docker compose ps", 0, "")];
    assert_eq!(kinds(&compose), [Kind::Failure]);
}

#[test]
fn naming_a_check_is_not_running_one() {
    let unchecked = [
        user(1., "go"),
        edit(2., "src/a.ts", "-a\n+b\n"),
        shell(3., "npm install jest", 0, ""),
        shell(4., "mkdir -p build && cat a.test.ts", 0, ""),
    ];
    assert_eq!(kinds(&unchecked), [Kind::Unchecked]);
}

#[test]
fn looking_around_does_not_fail() {
    let looked =
        [user(1., "go"), shell(2., "grep -rn foo src | head", 1, ""), shell(3., "cd src; ls nothere", 2, "ls: error")];
    assert_eq!(kinds(&looked), []);
    let broke = [user(1., "go"), shell(2., "docker compose up -d", 1, "no such service")];
    assert_eq!(only(&broke, Kind::Failure).title, "Sort out this command");
}

#[test]
fn edits_after_the_last_check_are_unchecked() {
    let late = [
        user(1., "go"),
        edit(2., "src/a.rs", LINES),
        edit(3., "tests/a.rs", LINES),
        shell(4., "cargo test --locked", 0, "ok"),
        edit(5., "src/b.rs", LINES),
        edit(6., "README.md", LINES),
    ];
    let check = only(&late, Kind::Unchecked);
    assert_eq!(check.why, "src/b.rs changed after the last check, `cargo test --locked`.");
    assert!(check.prompt.contains("- src/b.rs"));
    assert!(!check.prompt.contains("src/a.rs"));
    assert!(check.prompt.contains("Run `cargo test --locked` again"));
    assert_eq!(kinds(&[user(1., "go"), edit(2., "README.md", LINES)]), []);
    assert!(only(&late[..3], Kind::Unchecked).why.ends_with("no test or check ran."));
}

#[test]
fn code_without_tests_asks_for_some() {
    let untested = [user(1., "go"), edit(2., "src/a.rs", LINES), shell(3., "cargo test", 0, "")];
    let ask = only(&untested, Kind::Untested);
    assert!(ask.prompt.contains("- src/a.rs"));
    let small = [user(1., "go"), edit(2., "src/a.rs", "@@\n-a\n+b\n"), shell(3., "cargo test", 0, "")];
    assert_eq!(kinds(&small), []);
}

#[test]
fn what_it_left_is_quoted() {
    let left = [
        user(1., "go"),
        says(
            2.,
            "The export works.\n\n- **Not implemented:** the CSV header.\n- I did not touch the old route.\n\nYou may want to rotate the key.",
        ),
    ];
    let finish = only(&left, Kind::Leftover);
    assert_eq!(finish.why, "It said: \"Not implemented: the CSV header.\"");
    assert!(finish.prompt.contains("> Not implemented: the CSV header.\n>\n> You may want to rotate the key."));
    assert!(!finish.prompt.contains("old route"));
}

#[test]
fn a_mark_in_the_code_counts_until_it_is_taken_out() {
    let marked = [
        user(1., "go"),
        edit(2., "src/a.rs", "+++ b/src/a.rs\n+// TODO: handle leap years\n"),
        shell(3., "cargo test", 0, ""),
    ];
    let finish = only(&marked, Kind::Leftover);
    assert_eq!(finish.why, "It wrote this into src/a.rs: \"// TODO: handle leap years\"");
    let mut cleared = marked.to_vec();
    cleared.insert(2, edit(2.5, "src/a.rs", "-// TODO: handle leap years\n+leap();\n"));
    assert_eq!(kinds(&cleared), []);
}

#[test]
fn a_closing_question_is_offered_for_an_answer() {
    let asked = [
        user(1., "go"),
        says(
            2.,
            "I can do it two ways.\n\n1. Should old links keep working? 2. Which region is it for?\n\nTell me and I go on.",
        ),
    ];
    let answer = only(&asked, Kind::Question);
    assert_eq!(answer.title, "Answer its questions");
    assert!(answer.prompt.starts_with("On \"Should old links keep working?\": \n\nOn \""), "{}", answer.prompt);
    assert!(
        answer.prompt.ends_with("\"Which region is it for?\": ") || answer.prompt.contains("Which region is it for?")
    );
    let settled = [user(1., "go"), says(2., "Why was it slow? A loop.\n\nIt ran twice.\n\nNow it runs once.")];
    assert_eq!(kinds(&settled), []);
}

#[test]
fn stopped_work_goes_on_with_what_is_done() {
    let cut = [
        user(1., "Add the export"),
        edit(2., r"C:\work\app\src\export.ts", LINES),
        shell(3., "bun test", 0, ""),
        edit(4., "src/export.ts", LINES),
        idle(5., "interrupted", None),
    ];
    let next = only(&cut, Kind::Stopped);
    assert!(next.prompt.contains("> Add the export"));
    assert!(next.prompt.contains("- src/export.ts (+12 -2)"), "{}", next.prompt);
    assert!(next.prompt.contains("The last command was `bun test`, and it went through."));
    assert_eq!(kinds(&cut), [Kind::Stopped]);
}

#[test]
fn an_error_and_a_full_context_differ() {
    let failed = [user(1., "go"), says(2., "Starting."), idle(3., "failed", Some(("rate_limit", "Too many requests")))];
    let again = only(&failed, Kind::Stopped);
    assert_eq!(again.title, "Try again from here");
    assert!(again.why.contains("Too many requests"));
    let full = [user(1., "go"), idle(3., "failed", Some(("api", "maximum context length exceeded")))];
    assert_eq!(only(&full, Kind::Stopped).title, "Carry on in a new session");
}

#[test]
fn large_changes_are_worth_a_review() {
    let mut many = vec![user(1., "go")];
    many.extend((0..7).map(|ix| edit(2. + f64::from(ix), &format!("src/f{ix}.rs"), LINES)));
    many.push(edit(20., "tests/f.rs", LINES));
    many.push(shell(21., "cargo test", 0, ""));
    let review = only(&many, Kind::Review);
    assert_eq!(review.why, "8 files changed, with about 48 new lines.");
    assert!(review.prompt.contains("- src/f6.rs (+6 -1)"));
    assert_eq!(kinds(&many), [Kind::Review]);
}

#[test]
fn a_file_edited_again_and_again_gets_a_simpler_way() {
    let mut again = vec![user(1., "go"), edit(1.5, "src/a.test.ts", LINES)];
    again.extend((0..5).map(|ix| edit(2. + f64::from(ix), "./src/a.ts", LINES)));
    again.push(shell(20., "bun run typecheck", 0, ""));
    assert_eq!(kinds(&again), [Kind::Simpler]);
    assert!(only(&again, Kind::Simpler).prompt.starts_with("You edited src/a.ts 5 times."));
}

#[test]
fn a_background_command_runs_until_it_reports() {
    let started =
        tool(2., "shell", json!({ "command": "bun dev", "background": true }), "", json!({ "status": "running" }));
    let mut going = vec![user(1., "go"), agent(2., vec![started])];
    let tidy = only(&going, Kind::Running);
    assert_eq!(tidy.why, "`bun dev` was started in the background and did not end.");
    going.push(message(3., json!({ "type": "synthetic", "text": "done", "description": "bun dev" })));
    assert_eq!(kinds(&going), []);
}

#[test]
fn new_functions_without_a_description() {
    let patch = "@@\n+/// Says hello.\n+#[must_use]\n+pub fn told() {}\n+\n+pub fn one() {}\n+pub async fn two() {}\n+fn private() {}\n-pub fn old(a) {}\n+pub fn old(a, b) {}\n+    pub fn three(&self) {}\n";
    let bare =
        [user(1., "go"), edit(2., "src/a.rs", patch), edit(3., "tests/a.rs", LINES), shell(4., "cargo clippy", 0, "")];
    let describe = only(&bare, Kind::Undocumented);
    assert_eq!(describe.why, "3 new public functions have no description: one, two and three.");
    assert!(describe.prompt.contains("- `three` in src/a.rs"));
}

#[test]
fn only_the_last_piece_of_work_counts() {
    let messages = [
        user(1., "first"),
        shell(2., "bun test", 1, "1 fail"),
        idle(3., "succeeded", None),
        user(4., "never mind, say hi"),
        says(5., "Hi."),
        user(6., "and bye"),
        says(7., "Bye."),
        idle(8., "succeeded", None),
    ];
    assert_eq!(kinds(&messages), []);
    // A message sent while it worked does not hide what came before it.
    let steered = [user(1., "go"), idle(0.5, "succeeded", None)];
    let steered = [
        steered[1].clone(),
        steered[0].clone(),
        shell(2., "bun test", 1, "1 fail"),
        user(3., "also the docs"),
        says(4., "Both done."),
        idle(5., "succeeded", None),
    ];
    assert_eq!(kinds(&steered), [Kind::Failure]);
}

#[test]
fn subagents_count_from_the_last_prompt_on() {
    let lead = [user(10., "go"), says(20., "Done.")];
    let old = [shell(5., "bun run lint", 1, "error old")];
    let new = [edit(12., "src/a.ts", LINES), shell(13., "bun test", 1, "error: expected 1")];
    let told = [
        Told { title: "Lead", messages: &lead },
        Told { title: "Old", messages: &old },
        Told { title: "Server: routes", messages: &new },
    ];
    let found = suggest(&told, DIR, RunState::Idle);
    assert_eq!(found[0].why, "`bun test` failed in \"Server: routes\": error: expected 1");
    assert_eq!(found.iter().map(|suggestion| suggestion.kind).collect::<Vec<_>>(), [Kind::Failure, Kind::Untested]);
}

#[test]
fn hidden_kinds_are_kept_as_plain_lines() {
    let kept = hidden("question\r\nnobody knows this\nreview\n");
    assert_eq!(hidden_file(&kept), "question\nreview\n");
    assert!(Kind::ALL.iter().all(|kind| hidden(&format!("{}\n", kind.id())).contains(kind)));
}

#[test]
fn odd_input_does_not_break_it() {
    let long = "é".repeat(5_000);
    let odd = [
        user(1., &long),
        agent(
            2.,
            vec![
                tool(2., "edit", Value::Null, "", json!({ "files": [1, null, {}] })),
                tool(3., "shell", json!({ "command": 4 }), "", Value::Null),
                tool(4., "shell", json!({ "command": "é && ünit test" }), &long, json!({ "exit": 1 })),
                json!({ "type": "tool", "id": "x", "name": "write", "state": { "status": "streaming", "input": "{" } }),
            ],
        ),
        says(5., &format!("{long}? \u{1b}[ ```\n>\n**")),
        idle(6., "failed", None),
    ];
    let found = look(&odd);
    assert!(found.iter().any(|suggestion| suggestion.kind == Kind::Failure));
    assert!(found.iter().all(|suggestion| suggestion.prompt.chars().count() < 6_000));
}
