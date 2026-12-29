use banyan_client::insight::case::{Case, Record};
use banyan_client::insight::decisions::{Backing, Decision, Decisions, Kind, decisions, markdown};
use banyan_client::insight::sample;
use banyan_client::insight::why::Verdict;
use banyan_client::model::*;
use serde_json::{Value, json};

const NOW: f64 = 1_790_000_000_000.0;

fn thought(text: &str) -> Part {
    let time = PartTime { created: 10.0, ran: None, completed: Some(20.0) };
    Part::Reasoning { text: text.into(), time: Some(time) }
}

fn call(at: f64, name: &str, input: Value, metadata: Value, output: &str) -> Part {
    let content = vec![ToolContent::Text { text: output.into() }];
    let time = PartTime { created: at, ran: None, completed: Some(at + 5.0) };
    let state = ToolState::Completed { input, content, metadata };
    Part::Tool(Box::new(ToolPart { id: format!("call_{at}"), name: name.into(), state, time }))
}

fn case(content: Vec<Part>) -> Case {
    let info = serde_json::from_value(json!({"id": "lead", "agent": "coder", "location": {"directory": "/w"}}));
    let user = Message {
        id: "user".into(),
        time: MessageTime { created: 1.0, ..Default::default() },
        body: MessageBody::User {
            text: "I will use tabs instead of spaces, because I like them.".into(),
            files: vec![],
        },
    };
    let message = Message {
        id: "m".into(),
        time: MessageTime { created: 5.0, ..Default::default() },
        body: MessageBody::Assistant(Assistant { content, ..Default::default() }),
    };
    Case { records: vec![Record { info: info.unwrap(), messages: vec![user, message], partial: false }] }
}

fn read(text: &str) -> Vec<Decision> {
    decisions(&case(vec![thought(text)])).decisions
}

fn one(text: &str) -> (String, Vec<String>, String) {
    let found = read(text);
    assert_eq!(found.len(), 1, "{text}: {found:#?}");
    let decision = found.into_iter().next().unwrap();
    (decision.chosen.unwrap_or_default(), decision.rejected, decision.reason.unwrap_or_default())
}

fn like(text: &str, chosen: &str, rejected: &str, reason: &str) {
    assert_eq!(one(text), (chosen.into(), vec![rejected.into()], reason.into()), "{text}");
}

#[test]
fn reads_what_was_chosen_what_was_not_and_why() {
    like("Let me use a map instead of a vector because lookups dominate.", "use a map", "a vector", "lookups dominate");
    like(
        "I went with a queue rather than cron, because jobs must not overlap.",
        "a queue",
        "cron",
        "jobs must not overlap",
    );
    like(
        "Using a mutex is too slow here, so I will use an atomic counter instead.",
        "use an atomic counter",
        "Using a mutex",
        "Using a mutex is too slow here",
    );
    like(
        "There are two options: patch the parser or rewrite it from scratch. Patching keeps the diff small, so I'll patch the parser.",
        "patch the parser",
        "rewrite it from scratch",
        "Patching keeps the diff small",
    );
    like(
        "The retry alone won't work, so I need to hold the lock for the whole write.",
        "hold the lock for the whole write",
        "The retry alone",
        "",
    );
    like(
        "I decided not to cache the result since it changes every second.",
        "",
        "cache the result",
        "it changes every second",
    );
    like(
        "I could add a column, or keep a second table. A second table needs a join, so I\u{2019}ll add a column.",
        "add a column",
        "keep a second table",
        "A second table needs a join",
    );
}

#[test]
fn ordinary_sentences_are_not_decisions() {
    for text in [
        "Let me read this instead of guessing.",
        "The function returns null instead of throwing.",
        "I will update the test to expect null instead of an error.",
        "The report takes 0.3 seconds instead of 9.1.",
        "That file does not exist. Let me look at src/a.ts instead.",
        "I could not find the file, or it was moved. I will search again.",
        "I will run one or two more tests.",
        "I should confirm the fallback stays rather than assuming it.",
        "If that fails, I could try again or stop.",
        "The user asked for Postgres instead of SQLite.",
        "The comment says \"I will use tabs instead of spaces\".",
        "The note `I will use tabs instead of spaces` is wrong.",
        "```ts\n// I will use a map instead of a vector because lookups dominate.\n```",
        "> I will use a map instead of a vector.",
        "| I will use a map instead of a vector | yes |",
        "I will add the route and then the test.",
        "Should I use a map instead of a vector?",
        "",
    ] {
        assert_eq!(read(text), [], "{text}");
    }
}

#[test]
fn tool_output_and_prompts_are_not_read() {
    let text = "I will use a map instead of a vector because lookups dominate.";
    let found = decisions(&case(vec![
        call(30.0, "read", json!({"path": "a.md"}), json!({}), text),
        call(40.0, "edit", json!({"path": "a.md", "oldString": "x", "newString": text}), json!({}), ""),
    ]));
    assert_eq!((found.decisions.len(), found.assumptions.len(), found.read), (0, 0, 0));
}

#[test]
fn options_left_open_are_settled_by_the_edit_that_follows() {
    let text = "The recheck is not enough. It needs a serializable transaction, or a unique index.";
    let patch = "@@ -1 +1 @@\n-a\n+@@unique([berth]) // index";
    let found = decisions(&case(vec![
        thought(text),
        call(30.0, "edit", json!({}), json!({"files": [{"file": "a.prisma", "patch": patch, "additions": 1}]}), ""),
        call(40.0, "shell", json!({"command": "bun test"}), json!({"exit": 0}), "1 pass"),
    ]));
    let decision = &found.decisions[0];
    assert_eq!(decision.chosen.as_deref(), Some("a unique index"));
    assert_eq!(decision.rejected, ["The recheck", "a serializable transaction"]);
    assert!(decision.inferred);
    assert_eq!(decision.edits[0].path, "a.prisma");
    assert_eq!(decision.check.as_ref().map(|check| check.verdict), Some(Verdict::Passed));
    let open = &read(text)[0];
    assert_eq!(open.chosen.as_deref(), Some("a serializable transaction, or a unique index"));
    assert!(!open.inferred);
}

#[test]
fn assumptions_say_what_backed_them() {
    let pass = || call(50.0, "shell", json!({"command": "bun test"}), json!({"exit": 0}), "");
    let fail = || call(40.0, "shell", json!({"command": "bun test"}), json!({"exit": 1}), "");
    let backing = |text: &str, after: Vec<Part>| {
        let mut content = vec![thought(text)];
        content.extend(after);
        let mut found = decisions(&case(content)).assumptions;
        assert_eq!(found.len(), 1, "{text}");
        found.remove(0).backing
    };
    assert_eq!(backing("This should be fine.", vec![]), Backing::Nothing);
    assert!(matches!(backing("The key is probably unique.", vec![fail(), pass()]), Backing::Passed(_)));
    assert!(matches!(backing("The key is probably unique.", vec![fail()]), Backing::Failed(_)));
    let named = "I assume src/db/schema.prisma has the key.";
    let opened = call(30.0, "read", json!({"path": "/w/src/db/schema.prisma"}), json!({}), "");
    assert!(matches!(backing(named, vec![opened, pass()]), Backing::Read { .. }));
    let other = call(30.0, "read", json!({"path": "/w/src/other.prisma"}), json!({}), "");
    assert_eq!(backing(named, vec![other]), Backing::Nothing);
    for text in ["I will read it rather than assuming that it works.", "Would this probably work?", "Do not guess."] {
        assert!(decisions(&case(vec![thought(text)])).assumptions.is_empty(), "{text}");
    }
}

fn past(ix: usize) -> Decisions {
    decisions(&sample::history(NOW)[ix])
}

#[test]
fn the_past_sessions_give_their_decisions() {
    let holds = past(0);
    let [lead, tester] = &holds.decisions[..] else { panic!("{:#?}", holds.decisions) };
    assert_eq!(lead.kind, Kind::Weighed);
    assert_eq!(lead.chosen.as_deref(), Some("recheck inside the transaction"));
    assert_eq!(lead.rejected, ["lock the berth row"]);
    assert_eq!(lead.reason.as_deref(), Some("A row lock would block the map search"));
    assert_eq!(
        lead.edits.iter().map(|edit| edit.path.as_str()).collect::<Vec<_>>(),
        ["src/bookings/holds.ts", "src/bookings/availability.ts"]
    );
    assert_eq!(lead.check.as_ref().map(|check| check.verdict), Some(Verdict::Passed));
    assert_eq!(lead.revised, Some(1));
    assert_eq!(tester.kind, Kind::Corrected);
    assert_eq!(tester.chosen.as_deref(), Some("serializable"));
    assert_eq!(tester.rejected, ["the recheck", "a unique index on berth and night"]);
    assert_eq!(tester.reason.as_deref(), Some("The isolation level is read committed"));

    let index = &past(1).decisions;
    assert_eq!(index.len(), 1, "{index:#?}");
    assert_eq!(index[0].chosen.as_deref(), Some("A unique index on berth and night"));
    assert_eq!(index[0].rejected, ["a longer transaction"]);

    let secret = &past(2).decisions;
    assert_eq!(secret.len(), 1, "{secret:#?}");
    assert_eq!(secret[0].chosen.as_deref(), Some("drop it at once"));
    assert_eq!(secret[0].rejected, ["keep the old secret readable for a day"]);
    assert_eq!(secret[0].reason.as_deref(), Some("The request says reject"));

    let report = &past(3).decisions;
    assert_eq!(report.len(), 1, "{report:#?}");
    assert_eq!(report[0].chosen.as_deref(), Some("One grouped query replaces the loop"));
    assert_eq!(report[0].rejected, ["Caching"]);
    assert_eq!(report[0].edits.len(), 1);

    let cookie = past(4);
    assert!(cookie.decisions.is_empty(), "{:#?}", cookie.decisions);
    assert_eq!(cookie.assumptions.len(), 1);
    assert_eq!(cookie.assumptions[0].backing, Backing::Nothing);
}

#[test]
fn the_demo_gives_only_the_decision_it_holds() {
    let found = decisions(&sample::finished_case(NOW));
    let chosen: Vec<_> = found.decisions.iter().map(|decision| decision.chosen.as_deref()).collect();
    assert_eq!(chosen, [Some("keep the magic link fallback")], "{:#?}", found.decisions);
    for case in sample::cases(NOW).iter().skip(5) {
        for decision in decisions(case).decisions {
            assert!(!decision.quote.is_empty());
        }
    }
}

#[test]
fn odd_text_does_not_break_the_reader() {
    for text in [
        "`",
        "\"",
        "I could or",
        ", so I will",
        "I will use \u{201c}\u{00e9}\u{201d} instead of \u{65e5}\u{672c}.",
        "1. ",
        "\u{0130}stanbul, so I'll go instead",
        "I could \u{00e9}\u{00e9}, or \u{00fc}ber. I will.",
        "- \n- ",
        "...",
        "is not enough",
        "it needs",
        "I decided against it",
        "rather than",
        "\u{201d} \u{201c} instead of",
    ] {
        read(text);
    }
}

#[test]
fn the_record_is_tidy_markdown() {
    let text = markdown(&past(0), "Fix double booking", |ms| format!("{:.0}s", ms / 1000.0));
    assert!(text.starts_with("# Decisions: Fix double booking\n\n"));
    assert!(
        text.contains("\n## 1. Recheck inside the transaction\n\n- By: orchestrator, 15s into the session\n"),
        "{text}"
    );
    assert!(text.contains("- Turned down: lock the berth row\n- Reason: A row lock would block the map search\n"));
    assert!(text.contains("- Revised by decision 2\n"));
    assert!(text.contains("\n> The isolation level is read committed"));
    assert!(text.contains("\n## Assumptions\n"));
}

/// Sentences of the kind real agents write, right and wrong ones mixed.
#[test]
fn a_mixed_bag_of_real_wording() {
    like("Rather than adding a new crate, I'll extend the parser.", "extend the parser", "adding a new crate", "");
    like("Instead of polling, I will subscribe to the events.", "subscribe to the events", "polling", "");
    like("I considered a debounce, but I'll throttle it instead.", "throttle it", "a debounce", "");
    like(
        "We could store this in Redis or keep it in memory. Memory is enough for one process, so let's keep it in memory.",
        "keep it in memory",
        "store this in Redis",
        "Memory is enough for one process",
    );
    like("I opted for a flag rather than a new build target.", "a flag", "a new build target", "");
    like("I ruled out a regex because brackets nest.", "", "a regex", "brackets nest");
    let guard = one("The cleanest option is to move the guard down because every caller goes through it.");
    assert_eq!(guard, ("move the guard down".into(), vec![], "every caller goes through it".into()));
    assert_eq!(one("**Decision:** store the hash, not the token.").0, "store the hash, not the token");
    like(
        "Two approaches: (1) debounce the input, or (2) cancel stale requests. Cancelling is more correct, so I'll cancel stale requests.",
        "cancel stale requests",
        "debounce the input",
        "Cancelling is more correct",
    );
    like(
        "Option 1: rewrite the module. Option 2: patch it in place. I'll go with option 2 because it is safer.",
        "patch it in place",
        "rewrite the module",
        "it is safer",
    );
    like("I'll skip the migration since the table is empty.", "", "the migration", "the table is empty");
    like(
        "This approach does not work because the type is private. I'll make it public.",
        "make it public",
        "This approach",
        "the type is private",
    );
    like(
        "Actually, wait. The event fires twice, so a counter won't work. We need a set keyed by id.",
        "a set keyed by id",
        "a counter",
        "The event fires twice",
    );
    like(
        "I'll use `useMemo` instead of `useEffect` because the value is derived.",
        "use `useMemo`",
        "`useEffect`",
        "the value is derived",
    );
    let no = [
        "I could use grep or the code index. I'll use grep.",
        "Let me use the Edit tool instead of sed.",
        "The old test does not work anymore, I need to update it.",
        "The function should be called with an id instead of a name, so I'll fix the caller.",
        "Tests should use real implementations rather than mocks. I'll follow that.",
        "We could also add caching here, but that's out of scope.",
        "The simplest approach is to reuse the existing hook.",
        "The command failed. Instead of retrying, let me read the logs.",
        "I will wait for the scout instead of searching myself.",
        "Instead, I'll write the file by hand.",
        "Now I will run the tests and either fix the failures or report them.",
        "The test uses a mock rather than the real client.",
        "Let me check whether it uses fetch or axios.",
        "I need to see how this is built. Let me look at the config first, then the entry point.",
        "This is used instead of the old helper in three places.",
        "I could reproduce the bug. Now I will write a failing test.",
        "The old approach does not work on Windows.",
        "It needs Node 20 or later.",
        "I should be careful here.",
        "The build is green, so I will commit.",
        "Do you want tabs or spaces?",
        "Done. I will now wait for the review rather than guessing at more changes.",
    ];
    for text in no {
        assert_eq!(read(text), [], "{text}");
    }
}

#[test]
fn no_mix_of_the_known_words_breaks_the_reader() {
    const BITS: &[&str] = &[
        "I could",
        "I will",
        "I'll",
        ", so ",
        ", or ",
        " or ",
        "instead",
        "instead of",
        "rather than",
        "because",
        ", since",
        "is not enough",
        "won't work",
        "It needs",
        "The simplest fix is to",
        "I decided against",
        "it",
        "option 1",
        "Option 1: ",
        "Option 2 is ",
        "I'll go with option 1",
        ". ",
        "? ",
        "`",
        "\"",
        "\u{201c}",
        "\u{201d}",
        "caf\u{e9}",
        "\u{65e5}\u{672c}",
        "lock the row",
        "cache",
        "(1) ",
        ":",
        ";",
        ",",
        "\n",
        "- ",
        "```\n",
        "I'll skip",
        "probably",
        "src/a.ts",
        "I considered",
        "approaches:",
        "\u{2019}",
        "\u{130}",
    ];
    let mut state = 11u64;
    for _ in 0..20_000 {
        let mut text = String::new();
        for _ in 0..12 {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            text.push_str(BITS[(state >> 33) as usize % BITS.len()]);
            text.push(' ');
        }
        read(&text);
    }
}
