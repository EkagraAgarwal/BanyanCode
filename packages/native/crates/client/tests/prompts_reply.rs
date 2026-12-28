use banyan_client::demo;
use banyan_client::prompts::reply::{
    Answer, Answers, Block, Kind, Point, Verdict, asked_first, count, parse, placed, plain, points, said, take, write,
};

fn kinds(points: &[Point]) -> Vec<(Kind, &str)> {
    points.iter().map(|point| (point.kind, point.name.as_str())).collect()
}

fn key(points: &[Point], name: &str) -> u64 {
    points.iter().find(|point| point.name.contains(name)).unwrap_or_else(|| panic!("no point named {name}")).key
}

fn answer(verdict: Option<Verdict>, words: &str) -> Answer {
    Answer { verdict, taken: false, words: words.into() }
}

#[test]
fn reads_the_plan_of_the_demo() {
    let seed = demo::seed(1_000_000_000.0);
    let (_, messages) = seed.messages.iter().find(|(id, _)| *id == seed.active).unwrap();
    let said = said(messages, 1_000_000_000.0);
    assert_eq!(said.len(), 1);
    let points = points(&said[0].text);
    assert_eq!(points.iter().filter(|point| point.kind == Kind::Item).count(), 4);
    assert_eq!(points.iter().filter(|point| point.kind == Kind::Row).count(), 4);
    assert_eq!(points.iter().filter(|point| point.kind == Kind::Code).count(), 1);
    assert_eq!(points[0].name, "Plan: passkey sign-in");
    assert!(points[0].text.starts_with("I traced the current sign-in path."));
    assert_eq!(points[5].name, "`src/auth/passkey-routes.ts`");
    assert_eq!(points[5].section.as_deref(), Some("Plan: passkey sign-in"));
    assert!(points[5].text.ends_with("New routes for registration options and login assertions"));
    assert!(said_nothing(messages));
}

fn said_nothing(messages: &[banyan_client::Message]) -> bool {
    said(messages, 0.0).is_empty()
}

#[test]
fn keeps_nested_lists_in_order_with_their_depth() {
    let points = points(
        "1. Add the route\n   - with a test\n     - and a slow one\n   - behind a flag\n2. Remove the old one\n\n   It is not used any more.\n3) Tidy",
    );
    let shape: Vec<_> = points.iter().map(|p| (p.depth, p.mark.as_deref(), p.name.as_str())).collect();
    assert_eq!(
        shape,
        [
            (0, Some("1"), "Add the route"),
            (1, None, "with a test"),
            (2, None, "and a slow one"),
            (1, None, "behind a flag"),
            (0, Some("2"), "Remove the old one"),
            (1, None, "It is not used any more"),
            (0, Some("3"), "Tidy"),
        ]
    );
}

#[test]
fn leaves_fences_whole() {
    let text = "Before\n````md\n- not a point\n```js\nx?\n```\n# nor this\n````\nAfter";
    let blocks = parse(text);
    assert_eq!(blocks.len(), 3);
    assert_eq!(
        blocks[1],
        Block::Code { language: "md".into(), text: "- not a point\n```js\nx?\n```\n# nor this".into() }
    );
    let open = parse("```\n- a\n- b");
    assert_eq!(open, [Block::Code { language: String::new(), text: "- a\n- b".into() }]);
    let inside = parse("- item\n  ```ts\n  a\n    b\n  ```\n- next");
    let Block::List(items) = &inside[0] else { panic!("a list") };
    assert_eq!(items[0].children, [Block::Code { language: "ts".into(), text: "a\n  b".into() }]);
    assert_eq!(items[1].text, "next");
}

#[test]
fn reads_tables() {
    let table = "| File | Change | Risk |\n|:--|---|--:|\n| `a|b.rs` | x \\| y | low |\n| c.rs | | |\n\nDone.";
    let points = points(table);
    assert_eq!(points[0].text, "`a|b.rs`: Change: x | y, Risk: low");
    assert_eq!(points[0].name, "`a|b.rs`");
    assert_eq!(points[1].text, "c.rs");
    assert_eq!(kinds(&points)[2], (Kind::Text, "Done"));
    assert_eq!(kinds(&super_points("a | b\nnot a rule")), [(Kind::Text, "a | b not a rule")]);
}

fn super_points(text: &str) -> Vec<Point> {
    points(text)
}

#[test]
fn takes_questions_out_of_their_paragraph() {
    let points =
        points("I kept the table. Should old tokens expire? If so, when? Reading `a?.b` stays, see (why?) there.");
    assert_eq!(
        kinds(&points),
        [
            (Kind::Text, "I kept the table. Reading `a?.b` stays, see…"),
            (Kind::Question, "Should old tokens expire?"),
            (Kind::Question, "If so, when?"),
        ]
    );
}

#[test]
fn finds_options_only_where_a_choice_is_offered() {
    let plan = points("I will do this:\n1. Add a table\n2. Fill it");
    assert!(plan.iter().all(|point| point.kind == Kind::Item));
    let added = points("I added these options to the config:\n- quiet\n- verbose");
    assert!(added.iter().all(|point| point.kind == Kind::Item));

    let asked =
        points("Which store do you want?\n\n1. SQLite\n   - no server\n   - one file\n2. Postgres\n\nI will wait.");
    assert_eq!(
        kinds(&asked),
        [
            (Kind::Question, "Which store do you want?"),
            (Kind::Option, "SQLite"),
            (Kind::Option, "Postgres"),
            (Kind::Text, "I will wait"),
        ]
    );
    assert_eq!(asked[1].text, "SQLite no server. one file.");
    assert_eq!((asked[0].set, asked[2].set), (Some(0), Some(0)));

    let after = points("1. SQLite\n2. Postgres\n\nWhich one do you prefer?");
    assert_eq!(after[0].kind, Kind::Option);
    assert_eq!((after[2].kind, after[2].set), (Kind::Question, Some(0)));
}

#[test]
fn reads_named_options() {
    let list = points("- **Option A: SQLite** is small\n- **Option B:** Postgres");
    assert_eq!(kinds(&list), [(Kind::Option, "SQLite is small"), (Kind::Option, "Postgres")]);
    assert_eq!(list[1].mark.as_deref(), Some("B"));

    let headings =
        points("### Option 1: Keep it\n\nCheap.\n\n- slow\n\n### Option 2: Rewrite\n\nDear.\n\nWhich do you prefer?");
    assert_eq!(kinds(&headings)[..2], [(Kind::Option, "Keep it"), (Kind::Option, "Rewrite")]);
    assert_eq!(headings[0].text, "Keep it: Cheap. slow.");
    assert_eq!((headings[0].set, headings[1].set, headings[2].set), (Some(0), Some(0), Some(0)));

    let table = points("| Option | Cost |\n| --- | --- |\n| Cache | low |\n| Queue | high |");
    assert!(table.iter().all(|point| point.kind == Kind::Option && point.set == Some(0)));
}

#[test]
fn asks_come_first_with_their_options() {
    let points = points("## Plan\n\n- Add a table\n\nWhich store?\n\n1. SQLite\n2. Postgres\n\n- Is a week fine?");
    let order: Vec<&str> = asked_first(&points).into_iter().map(|ix| points[ix].name.as_str()).collect();
    assert_eq!(order, ["Which store?", "SQLite", "Postgres", "Is a week fine?", "Add a table"]);
    let mut answers = Answers::default();
    assert_eq!(count(&points, &answers).open, 2);
    take(&points, &mut answers, key(&points, "SQLite"));
    assert_eq!((count(&points, &answers).open, count(&points, &answers).answered), (1, 1));
    take(&points, &mut answers, key(&points, "Postgres"));
    assert_eq!(count(&points, &answers).answered, 1);
    take(&points, &mut answers, key(&points, "Postgres"));
    assert_eq!(count(&points, &answers).answered, 0);
}

#[test]
fn writes_one_reply() {
    let points = points(
        "1. Add routes\n2. Extend the session\n3. **Magic links.** Keep them for now\n4. Rename the table\n\n\
         Should tokens expire?\n\nWhich store?\n\n- SQLite\n- Postgres",
    );
    let mut answers = Answers::default();
    answers.insert(key(&points, "Add routes"), answer(Some(Verdict::Yes), ""));
    answers.insert(key(&points, "Magic"), answer(Some(Verdict::Yes), " "));
    answers.insert(key(&points, "Extend"), answer(Some(Verdict::Change), "use the old name\nand test it"));
    answers.insert(key(&points, "Rename"), answer(Some(Verdict::No), "too risky"));
    answers.insert(key(&points, "tokens"), answer(Some(Verdict::Yes), "After 30 days."));
    take(&points, &mut answers, key(&points, "Postgres"));
    assert_eq!(
        write(&points, &answers, true),
        "Yes to 1 (Add routes) and 3 (Magic links).\n\n\
         Changes:\n\
         - Change 2 (Extend the session): use the old name\n  and test it\n\
         - No to 4 (Rename the table): too risky\n\n\
         Answers:\n\
         - On \"Should tokens expire?\": Yes. After 30 days.\n\
         - Take \"Postgres\".\n\n\
         Leave the rest as you planned."
    );
}

#[test]
fn leaves_out_what_was_not_answered() {
    let points = points("- a point\n- another");
    let mut answers = Answers::default();
    assert_eq!(write(&points, &answers, true), "");
    answers.insert(points[0].key, answer(Some(Verdict::Change), ""));
    assert_eq!(write(&points, &answers, false), "");
    assert_eq!(count(&points, &answers).wordless, 1);
    answers.insert(points[1].key, answer(Some(Verdict::No), ""));
    assert_eq!(write(&points, &answers, false), "No to \"another\".");
}

#[test]
fn does_not_trust_numbers_that_appear_twice() {
    let points = points("1. One\n2. Two\n\nThen:\n\n1. Three");
    let mut answers = Answers::default();
    answers.insert(key(&points, "One"), answer(Some(Verdict::Yes), ""));
    answers.insert(key(&points, "Two"), answer(Some(Verdict::Yes), ""));
    assert_eq!(write(&points, &answers, false), "Yes to \"One\" and 2 (Two).");
}

#[test]
fn many_agreed_points_become_a_list() {
    let text: String = (0..9).map(|ix| format!("- Point number {ix} with some words behind it\n")).collect();
    let points = points(&text);
    let answers: Answers = points.iter().map(|point| (point.key, answer(Some(Verdict::Yes), ""))).collect();
    assert!(write(&points, &answers, false).starts_with("Yes to:\n- \"Point number 0 with some words behind it\"\n- "));
}

#[test]
fn keys_stay_while_the_message_grows() {
    let before = points("- same\n- same\n- last");
    let after = points("New start.\n\n- same\n- same\n- last\n- more");
    assert_ne!(before[0].key, before[1].key);
    assert_eq!(before.iter().map(|p| p.key).collect::<Vec<_>>(), after[1..4].iter().map(|p| p.key).collect::<Vec<_>>());
}

#[test]
fn strips_emphasis_but_not_code_or_names() {
    for (raw, wanted) in [
        ("**Bold** and *thin* and _low_", "Bold and thin and low"),
        ("snake_case_name and __init__.py", "snake_case_name and __init__.py"),
        ("`**kept**` and 2 * 3 * 4", "`**kept**` and 2 * 3 * 4"),
        ("see [the docs](https://a.b/c) and ![pic](x.png)", "see the docs and pic"),
        ("src/*.rs and lib/*.rs", "src/*.rs and lib/*.rs"),
        ("a \\* b \\_c", "a * b _c"),
        ("***all*** ~~gone~~ [not a link]", "all gone [not a link]"),
        ("**नमस्ते** दुनिया", "नमस्ते दुनिया"),
    ] {
        assert_eq!(plain(raw), wanted, "{raw}");
    }
}

#[test]
fn survives_hostile_text() {
    for text in [
        ">".repeat(20_000),
        "- ".repeat(5_000),
        "*a".repeat(20_000),
        "[".repeat(20_000),
        "|".repeat(5_000) + "\n" + &"|-".repeat(5_000),
        "  - é\n".repeat(3_000),
        "1.\n-\n\t*\n#\n#######\n```".to_owned(),
        "।".repeat(500) + "?",
        "Option".to_owned(),
        "Option A".to_owned(),
        "**Option é: x**".to_owned(),
    ] {
        assert!(points(&text).len() <= 200);
        assert!(points(&text.replace('\n', "\r\n")).len() <= 200);
    }
    let deep: String = (0..400).map(|depth| format!("{}- x\n", "  ".repeat(depth))).collect();
    assert!(!points(&deep).is_empty());
}

#[test]
fn replaces_the_reply_it_wrote_before() {
    let first = placed("Hello.\n", None, "Yes to 1.");
    assert_eq!(first, "Hello.\n\nYes to 1.");
    assert_eq!(placed(&format!("{first}\n\nBye."), Some("Yes to 1."), "No to 1."), "Hello.\n\nNo to 1.\n\nBye.");
    assert_eq!(placed("Hello.", Some("Yes to 1."), "No to 1."), "Hello.\n\nNo to 1.");
}
