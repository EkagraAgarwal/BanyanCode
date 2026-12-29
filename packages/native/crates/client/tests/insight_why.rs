use banyan_client::insight::case::{Case, Record};
use banyan_client::insight::sample;
use banyan_client::insight::why::{Fate, How, Origins, Row, State, Story, Trace, Verdict, is_check, origins};
use banyan_client::model::*;
use serde_json::{Value, json};

const NOW: f64 = 1_790_000_000_000.0;

fn record(id: &str, parent: Option<&str>, content: Vec<Part>) -> Record {
    let info: SessionInfo =
        serde_json::from_value(json!({"id": id, "parentID": parent, "agent": id, "location": {"directory": "/w"}}))
            .unwrap();
    let message = Message {
        id: format!("{id}_m").as_str().into(),
        time: MessageTime { created: 1.0, ..Default::default() },
        body: MessageBody::Assistant(Assistant { content, ..Default::default() }),
    };
    Record { info, messages: vec![message], partial: false }
}

fn call(at: f64, name: &str, input: Value, metadata: Value) -> Part {
    let state = ToolState::Completed { input, content: Vec::new(), metadata };
    let time = PartTime { created: at, ran: None, completed: Some(at + 0.5) };
    Part::Tool(Box::new(ToolPart { id: format!("call_{at}"), name: name.into(), state, time }))
}

fn edit(at: f64, file: &str, patch: &str) -> Part {
    call(at, "edit", json!({"path": file}), json!({"files": [{"file": file, "patch": patch}]}))
}

fn replay(patches: &[&str]) -> Origins {
    let edits = patches.iter().enumerate().map(|(ix, patch)| edit(ix as f64 + 1.0, "a.ts", patch)).collect();
    origins(&Case { records: vec![record("lead", None, edits)] })
}

/// The lines as "number text" with `+` for written, `-` for gone and a space for the rest.
fn drawn(story: &Story) -> Vec<String> {
    story
        .rows
        .iter()
        .map(|row| match row {
            Row::Region(Some((from, to))) => format!("@{from}-{to}"),
            Row::Region(None) => "@?".into(),
            Row::Line { number, text, state } => {
                let mark = match state {
                    State::Same => ' ',
                    State::Written(_) => '+',
                    State::Gone(_) => '-',
                };
                format!("{mark}{} {text}", number.map_or("?".into(), |number| number.to_string()))
            }
        })
        .collect()
}

fn trace<'a>(story: &'a Story, text: &str) -> &'a Trace {
    story
        .rows
        .iter()
        .find_map(|row| match row {
            Row::Line { text: own, state: State::Written(ix) | State::Gone(ix), .. } if own == text => {
                Some(&story.traces[*ix])
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{text} not in {:?}", drawn(story)))
}

fn story<'a>(found: &'a Origins, path: &str) -> &'a Story {
    found.files.iter().find(|file| file.path == path).unwrap()
}

#[test]
fn an_insert_above_moves_everything_below() {
    let found = replay(&[
        "@@ -20,3 +20,3 @@\n const before = 1;\n-const limit = 10;\n+const limit = 20;\n const after = 2;",
        "@@ -1,1 +1,3 @@\n import first;\n+import second;\n+import third;",
        "@@ -22,3 +22,3 @@\n const before = 1;\n-const limit = 20;\n+const limit = 30;\n const after = 2;",
    ]);
    let file = &found.files[0];
    assert_eq!(
        drawn(file),
        [
            "@1-3",
            " 1 import first;",
            "+2 import second;",
            "+3 import third;",
            "@22-24",
            " 22 const before = 1;",
            "+23 const limit = 30;",
            " 24 const after = 2;",
        ]
    );
    let limit = trace(file, "const limit = 30;");
    assert_eq!(limit.original.as_deref(), Some("const limit = 10;"));
    assert_eq!(limit.versions.iter().map(|version| version.edit).collect::<Vec<_>>(), [0, 2]);
    assert!(!limit.doubt());
    assert_eq!((file.written, file.rewritten, file.gone), (3, 1, 0));
}

#[test]
fn several_pieces_in_one_diff_use_the_old_numbers() {
    let found = replay(&[
        "@@ -1,2 +1,4 @@\n alpha line one\n+alpha line two\n+alpha line three\n omega line one\n@@ -10,2 +12,1 @@\n tenth line here\n-eleventh line here\n@@ -30,1 +31,2 @@\n thirtieth line\n+thirty first line",
        "@@ -32,1 +32,1 @@\n-thirty first line\n+thirty first line again",
    ]);
    let file = &found.files[0];
    let last = trace(file, "thirty first line again");
    assert_eq!(last.versions.len(), 2);
    assert_eq!(last.original, None);
    let removed = trace(file, "eleventh line here");
    assert_eq!((removed.removed, removed.original.as_deref()), (Some(0), Some("eleventh line here")));
    assert!(drawn(file).contains(&"+32 thirty first line again".to_owned()), "{:?}", drawn(file));
}

#[test]
fn a_line_written_then_taken_out_keeps_its_story() {
    let found = replay(&[
        "@@ -5,1 +5,2 @@\n const base = 1;\n+const temporary = 2;",
        "@@ -5,2 +5,1 @@\n const base = 1;\n-const temporary = 2;",
    ]);
    let file = &found.files[0];
    let gone = trace(file, "const temporary = 2;");
    assert_eq!((gone.versions[0].edit, gone.removed), (0, Some(1)));
    assert_eq!((file.written, file.gone), (0, 1));

    let back = replay(&[
        "@@ -5,1 +5,2 @@\n const base = 1;\n+const temporary = 2;",
        "@@ -5,2 +5,1 @@\n const base = 1;\n-const temporary = 2;",
        "@@ -5,1 +5,2 @@\n const base = 1;\n+const temporary = 2;",
    ]);
    let again = trace(&back.files[0], "const temporary = 2;");
    assert_eq!(again.versions.iter().map(|version| version.how).collect::<Vec<_>>(), [How::Added, How::Restored]);
    assert_eq!((again.removed, back.files[0].gone), (None, 0));
}

#[test]
fn a_moved_line_is_still_the_same_line() {
    let found =
        replay(&["@@ -1,4 +1,4 @@\n-const price = quote();\n if (ready) {\n   start();\n }\n+const price = quote();"]);
    let moved = trace(&found.files[0], "const price = quote();");
    assert_eq!(moved.versions[0].how, How::Moved);
    assert_eq!(moved.original.as_deref(), Some("const price = quote();"));
    assert_eq!(found.files[0].gone, 0);
}

#[test]
fn headers_and_windows_line_ends_do_not_matter() {
    let found = replay(&[
        "Index: a.ts\r\n===================\r\n--- a.ts\t\r\n+++ a.ts\t\r\n@@ -3,2 +3,2 @@\r\n const same = 1;\r\n-const value = 2;\r\n+const value = 3;\r\n",
        "diff --git a/a.ts b/a.ts\nindex 1..2 100644\n--- a/a.ts\n+++ b/a.ts\n@@ -4 +4 @@ function x() {\n-const value = 3;\n+const value = 4;\n\\ No newline at end of file\n",
    ]);
    let value = trace(&found.files[0], "const value = 4;");
    assert_eq!(value.versions.len(), 2);
    assert_eq!(value.original.as_deref(), Some("const value = 2;"));
}

#[test]
fn dropped_lines_that_start_with_dashes_are_not_headers() {
    let found =
        replay(&["@@ -1,3 +1,2 @@\n--- old sql comment here\n+-- new sql comment here\n select one;\n-select two;"]);
    let file = &found.files[0];
    assert_eq!(trace(file, "-- new sql comment here").original.as_deref(), Some("-- old sql comment here"));
    assert_eq!(trace(file, "select two;").removed, Some(0));
}

#[test]
fn new_and_deleted_files_are_named_so() {
    let new = "--- /dev/null\n+++ b/a.ts\n@@ -0,0 +1,2 @@\n+const one = 1;\n+const two = 2;";
    let found = replay(&[new, "@@ -2,1 +2,1 @@\n-const two = 2;\n+const two = 22;"]);
    assert_eq!(found.files[0].fate, Fate::New);
    assert_eq!(found.files[0].written, 2);
    let gone = replay(&[new, "--- a/a.ts\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-const one = 1;\n-const two = 2;"]);
    assert_eq!((gone.files[0].fate, gone.files[0].written, gone.files[0].gone), (Fate::Deleted, 0, 2));
}

#[test]
fn lines_moved_by_something_unseen_are_found_by_their_text() {
    let found = replay(&[
        "@@ -10,2 +10,3 @@\n function first() {\n+  const counted = 1;\n   return counted;",
        // Ten lines came in above without an edit on record.
        "@@ -20,3 +20,3 @@\n function first() {\n-  const counted = 1;\n+  const counted = 2;\n   return counted;",
    ]);
    let file = &found.files[0];
    let counted = trace(file, "  const counted = 2;");
    assert_eq!(counted.versions.len(), 2);
    assert!(!counted.doubt());
    assert!(drawn(file).contains(&"+21   const counted = 2;".to_owned()));
}

#[test]
fn a_contradiction_is_said_to_be_one() {
    let found = replay(&[
        "@@ -10,1 +10,2 @@\n function first() {\n+  const counted = 1;",
        "@@ -10,2 +10,2 @@\n function first() {\n-  let changed = elsewhere();\n+  let changed = here();",
    ]);
    let file = &found.files[0];
    let line = trace(file, "  let changed = here();");
    assert!(line.doubt());
    assert_eq!(line.versions.len(), 1);
    assert!(trace(file, "  const counted = 1;").lost);
}

#[test]
fn edits_without_line_numbers_are_placed_by_text_or_kept_apart() {
    let plain = |at: f64, old: &str, new: &str| {
        call(at, "edit", json!({"path": "a.ts", "oldString": old, "newString": new}), json!({}))
    };
    let edits = vec![
        edit(1.0, "a.ts", "@@ -7,1 +7,2 @@\n const known = 1;\n+const written = 2;"),
        plain(2.0, "const known = 1;\nconst written = 2;", "const known = 1;\nconst written = 3;"),
        plain(3.0, "const nowhere = 1;", "const nowhere = 2;"),
        edit(4.0, "a.ts", "@@ -90,1 +90,1 @@\n-const nowhere = 2;\n+const nowhere = 3;"),
    ];
    let found = origins(&Case { records: vec![record("lead", None, edits)] });
    let file = &found.files[0];
    assert_eq!(trace(file, "const written = 3;").versions.len(), 2);
    let nowhere = trace(file, "const nowhere = 3;");
    assert_eq!(nowhere.versions.iter().map(|version| version.edit).collect::<Vec<_>>(), [2, 3]);
    assert!(!drawn(file).contains(&"@?".to_owned()));
}

#[test]
fn a_file_written_whole_keeps_the_lines_that_stayed() {
    let write = |at: f64, text: &str| call(at, "write", json!({"path": "a.ts", "content": text}), json!({}));
    let found = origins(&Case {
        records: vec![record(
            "lead",
            None,
            vec![write(1.0, "const one = 1;\nconst two = 2;"), write(2.0, "const one = 1;\nconst two = 22;\nlast();")],
        )],
    });
    let file = &found.files[0];
    assert_eq!(trace(file, "const one = 1;").versions.len(), 1);
    assert_eq!(trace(file, "const two = 22;").versions.len(), 2);
    assert_eq!((file.written, file.blind), (3, 2));
}

#[test]
fn failed_and_running_edits_change_nothing() {
    let mut bad = edit(1.0, "a.ts", "@@ -1 +1 @@\n-a\n+b");
    let mut live = edit(2.0, "a.ts", "@@ -1 +1 @@\n-a\n+b");
    if let (Part::Tool(bad), Part::Tool(live)) = (&mut bad, &mut live) {
        let (input, metadata) = (Value::Null, Value::Null);
        bad.state =
            ToolState::Error { input, error: Default::default(), content: Vec::new(), metadata: metadata.clone() };
        live.state = ToolState::Running { input: json!({"path": "a.ts"}), metadata };
    }
    let found = origins(&Case { records: vec![record("lead", None, vec![bad, live])] });
    assert!(found.files.is_empty());
    assert_eq!(found.open, 1);
    assert_eq!(origins(&Case::default()), Origins::default());
}

#[test]
fn the_booking_fix_reads_back_to_the_request() {
    let history = sample::history(NOW);
    let found = origins(&history[0]);
    let holds = story(&found, "src/bookings/holds.ts");
    assert_eq!(holds.agents.len(), 2);
    let end = trace(holds, "  }, { isolationLevel: \"Serializable\" });");
    assert_eq!(end.versions.len(), 2);
    let (first, last) = (&found.edits[end.versions[0].edit], &found.edits[end.versions[1].edit]);
    assert_eq!(found.agents[first.spot.agent].name, "coder");
    assert_eq!(found.agents[last.spot.agent].name, "tester");
    assert!(last.thought.as_ref().unwrap().text.contains("needs serializable"));
    assert!(last.request.as_ref().unwrap().text.starts_with("Two people can book"));
    assert_eq!(last.briefs.len(), 1);
    assert_eq!(last.briefs[0].title, "Prove the race with a test");
    let check = &found.checks[last.check.unwrap()];
    assert_eq!((check.verdict, check.output.lines().last()), (Verdict::Failed, Some("could not serialize access")));
    assert_eq!(found.checks[last.passed.unwrap()].verdict, Verdict::Passed);
    let hold = trace(holds, "    return tx.hold.create({ data: { berth, night, price } });");
    assert_eq!(hold.original.as_deref(), Some("  if (free) return db.hold.create({ data: { berth, night, price } });"));
    assert_eq!(holds.gone, 1);
    assert_eq!(story(&found, "test/bookings/holds.spec.ts").fate, Fate::New);
}

#[test]
fn every_sample_line_has_an_edit_and_no_doubt() {
    for case in sample::history(NOW) {
        let found = origins(&case);
        assert!(!found.files.is_empty());
        for file in &found.files {
            for trace in &file.traces {
                assert!(!trace.doubt(), "{} {:?}", file.path, trace);
                assert!(trace.last_edit().is_some());
            }
        }
    }
    let middleware = origins(&sample::history(NOW)[4]);
    let refresh = trace(story(&middleware, "src/http/middleware.ts"), "  if (ageOf(session) > HOUR) refresh(session);");
    assert_eq!(refresh.versions.len(), 2);
    assert_eq!(refresh.original, None);
}

#[test]
fn the_live_demo_reads_back_too() {
    let found = origins(&sample::finished_case(NOW));
    assert_eq!(found.files.len(), 5);
    let session = story(&found, "src/auth/session.ts");
    let edit = &found.edits[session.edits[0]];
    assert!(edit.briefs[0].text.starts_with("Add the passkey registration"));
    assert!(edit.thought.as_ref().unwrap().text.contains("set the cookie flags once"));
    assert!(edit.request.as_ref().unwrap().text.starts_with("Add passkey sign-in"));
    assert_eq!(story(&found, "src/components/passkey-client.ts").blind, 1);
}

#[test]
fn checks_are_told_from_other_commands() {
    for yes in
        ["bun test src/auth", "cd app && bun run typecheck", "CI=1 npm run test:unit", "cargo clippy -- -D", "tsc -b"]
    {
        assert!(is_check(yes), "{yes}");
    }
    for no in ["cat test/setup.ts", "bunx prisma migrate dev", "git diff test", "bun run script/profile.ts", "ls build"]
    {
        assert!(!is_check(no), "{no}");
    }
}

/// A small repeatable source of numbers.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % sides.max(1)
    }
}

/// Changes `file` in one to three places and returns the diff.
fn shuffle(file: &mut Vec<String>, dice: &mut Dice, names: &mut usize) -> String {
    let old = file.clone();
    let mut patch = String::from("--- a/a.ts\n+++ b/a.ts\n");
    let (mut at, mut shift) = (0usize, 0i64);
    for _ in 0..1 + dice.roll(3) {
        let start = at + dice.roll(12);
        if start + 8 >= old.len() {
            break;
        }
        let (drop, add) = (dice.roll(4), dice.roll(5));
        let from = start.saturating_sub(3).max(at);
        let to = (start + drop + 3).min(old.len());
        let fresh: Vec<String> = (0..add)
            .map(|_| {
                *names += 1;
                if dice.roll(6) == 0 { "}".to_owned() } else { format!("written line {names:05}") }
            })
            .collect();
        let (before, after) = (to - from, to - from - drop + add);
        patch.push_str(&format!("@@ -{},{before} +{},{after} @@\n", from + 1, from as i64 + 1 + shift));
        old[from..start].iter().for_each(|line| patch.push_str(&format!(" {line}\n")));
        old[start..start + drop].iter().for_each(|line| patch.push_str(&format!("-{line}\n")));
        fresh.iter().for_each(|line| patch.push_str(&format!("+{line}\n")));
        old[start + drop..to].iter().for_each(|line| patch.push_str(&format!(" {line}\n")));
        let place = (start as i64 + shift) as usize;
        file.splice(place..place + drop, fresh);
        shift += add as i64 - drop as i64;
        at = to;
    }
    patch
}

#[test]
fn any_run_of_edits_ends_with_the_real_file() {
    for seed in 0..300 {
        let mut dice = Dice(seed);
        let mut file: Vec<String> = (0..60).map(|ix| format!("original line {ix:05}")).collect();
        let mut names = 0;
        let patches: Vec<String> = (0..12).map(|_| shuffle(&mut file, &mut dice, &mut names)).collect();
        let found = replay(&patches.iter().map(String::as_str).collect::<Vec<_>>());
        let story = &found.files[0];
        let mut written = 0;
        for row in &story.rows {
            let Row::Line { number: Some(number), text, state } = row else { continue };
            assert_eq!(&file[*number as usize - 1], text, "seed {seed}, line {number}");
            if text != "}" {
                assert_eq!(text.starts_with("written"), matches!(state, State::Written(_)), "seed {seed}: {text}");
            }
            written += usize::from(matches!(state, State::Written(_)));
        }
        let real = file.iter().filter(|line| !line.starts_with("original")).count();
        assert_eq!(written, real, "seed {seed}");
        assert!(story.traces.iter().all(|trace| !trace.doubt()), "seed {seed}");
    }
}

#[test]
fn unseen_changes_never_break_the_replay() {
    for seed in 0..300 {
        let mut dice = Dice(seed);
        let mut file: Vec<String> = (0..80).map(|ix| format!("original line {ix:05}")).collect();
        let mut names = 0;
        let mut patches = Vec::new();
        for _ in 0..12 {
            if dice.roll(3) == 0 {
                shuffle(&mut file, &mut dice, &mut names);
            }
            patches.push(shuffle(&mut file, &mut dice, &mut names));
        }
        let story = &replay(&patches.iter().map(String::as_str).collect::<Vec<_>>()).files[0];
        let mut last = 0;
        let mut right = 0;
        for row in &story.rows {
            let Row::Line { number: Some(number), text, .. } = row else { continue };
            assert!(*number > last, "seed {seed}: {number} after {last}");
            last = *number;
            right += usize::from(file.get(*number as usize - 1) == Some(text));
        }
        assert!(right > 0, "seed {seed}");
    }
}

#[test]
fn garbled_diffs_never_break_the_replay() {
    const BITS: &[&str] = &[
        "@@ -1,3 +1,4 @@",
        "@@ -0,0 +1,2 @@",
        "@@ -5 +5 @@",
        "@@",
        "@@ -4294967295,2 +4294967295,2 @@",
        "@@ -2,1 +9,1 @@",
        "--- a/a.ts",
        "+++ b/a.ts",
        "--- /dev/null",
        "+++ /dev/null",
        " const shared = 1;",
        "-const shared = 1;",
        "+const shared = 1;",
        "+const second = 2;",
        "-const second = 2;",
        " const second = 2;",
        "",
        "+",
        "-",
        " }",
        "\\ No newline at end of file",
        "+caf\u{e9}\u{301}",
        "\u{65e5}\u{672c}",
        "Index: a.ts",
        "*** End Patch",
    ];
    let mut dice = Dice(3);
    for _ in 0..4_000 {
        let patches: Vec<String> =
            (0..4).map(|_| (0..8).map(|_| BITS[dice.roll(BITS.len())]).collect::<Vec<_>>().join("\n")).collect();
        replay(&patches.iter().map(String::as_str).collect::<Vec<_>>());
    }
}
