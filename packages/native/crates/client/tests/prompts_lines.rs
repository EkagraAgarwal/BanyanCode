use banyan_client::prompts::lines::{Book, HEADER, Scope, When, conflicts, last_used, remember};

const PLAN: &str = "Plan first and wait for my yes.";
const SMALL: &str = "Keep the change small.";
const TESTS: &str = "Run the tests before you finish.";
const SILENT: &str = "Do not ask me anything. Decide yourself and tell me what you chose.";

fn on(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_owned()).collect()
}

#[test]
fn the_block_goes_to_the_end_in_working_order() {
    let book = Book::starter();
    let draft = book.put("Fix the login.", &on(&[TESTS, PLAN]));
    assert_eq!(draft, format!("Fix the login.\n\n{HEADER}\n- {PLAN}\n- {TESTS}"));
    assert_eq!(book.on(&draft), on(&[PLAN, TESTS]));
    assert_eq!(book.put("", &on(&[SMALL])), format!("{HEADER}\n- {SMALL}"));
    assert_eq!(book.put("Fix it.", &[]), "Fix it.");
}

#[test]
fn switching_updates_in_place_and_leaves_other_words_alone() {
    let book = Book::starter();
    let before = "  Fix é 世界.\r\n\r\n- Keep the change small.\r\n";
    let after = "\n\nOne more thing:\n- see the log  ";
    let with = |lines: &[&str]| {
        let list: String = lines.iter().map(|line| format!("\n- {line}")).collect();
        format!("{before}\n{HEADER}{list}{after}")
    };
    let draft = with(&[SMALL]);
    assert_eq!(book.on(&draft), on(&[SMALL]));
    let more = book.put(&draft, &on(&[SMALL, PLAN]));
    assert_eq!(more, with(&[PLAN, SMALL]));
    assert_eq!(book.put(&more, &on(&[SMALL])), draft);
    let none = book.put(&more, &[]);
    assert_eq!(none, "  Fix é 世界.\r\n\r\n- Keep the change small.\n\nOne more thing:\n- see the log  ");
    assert!(book.on(&none).is_empty());
}

#[test]
fn lines_the_user_put_in_the_block_stay() {
    let book = Book::starter();
    let draft = format!("Go.\n\n{HEADER}\n- {PLAN}\n- Speak plainly.");
    assert_eq!(book.on(&draft), on(&[PLAN]));
    assert_eq!(book.put(&draft, &on(&[SMALL])), format!("Go.\n\n{HEADER}\n- {SMALL}\n- Speak plainly."));
    assert_eq!(book.put(&draft, &[]), format!("Go.\n\n{HEADER}\n- Speak plainly."));
    let own = format!("{HEADER}\n- Speak plainly.");
    assert!(book.on(&own).is_empty());
    assert_eq!(book.put(&own, &on(&[SMALL])), format!("{own}\n\n{HEADER}\n- {SMALL}"));
}

#[test]
fn a_block_with_windows_line_ends_is_found() {
    let book = Book::starter();
    let draft = format!("Go.\r\n\r\n{HEADER}\r\n- {PLAN}\r\n- {SMALL}\r\nBye.");
    assert_eq!(book.on(&draft), on(&[PLAN, SMALL]));
    assert_eq!(book.put(&draft, &on(&[SMALL])), format!("Go.\r\n\r\n{HEADER}\n- {SMALL}\r\nBye."));
}

#[test]
fn files_read_back_and_keep_their_owner() {
    let mut book = Book::starter();
    book.add("  Use the   words of the design. ", When::While, Scope::Project).unwrap();
    book.save_set("Design", &on(&["Use the words of the design.", SMALL])).unwrap();
    let (shared, project) = (book.to_file(Scope::Shared), book.to_file(Scope::Project));
    assert!(!shared.contains("design"));
    assert!(project.contains("## Design"));
    let again = Book::open(Some(&shared.replace('\n', "\r\n")), Some(&project));
    assert_eq!(again, book);
    assert_eq!(Book::starter().to_file(Scope::Project), "");
    assert_eq!(Book::open(None, None), Book::starter());
    assert_eq!(Book::open(Some("# Standing lines\n"), None), Book::default());
    assert_eq!(Book::open(Some("# Sets\n- lost\n## \n- \n#\n-"), None).lines.len(), 0);
}

#[test]
fn adding_and_editing_says_what_is_wrong() {
    let mut book = Book::starter();
    assert!(book.add(" \n ", When::Before, Scope::Shared).is_err());
    assert!(book.add(PLAN, When::Before, Scope::Shared).is_err());
    assert!(book.edit(PLAN, SMALL, When::Before, Scope::Shared).is_err());
    assert!(book.edit("Gone.", "New.", When::Before, Scope::Shared).is_err());
    let draft = book.put("Go.", &on(&[PLAN, SMALL]));
    let new = book.edit(PLAN, "Show me a plan first.", When::Before, Scope::Shared).unwrap();
    let draft = book.renamed(&draft, PLAN, &new);
    assert_eq!(book.on(&draft), on(&["Show me a plan first.", SMALL]));
    let careful = book.sets.iter().find(|set| set.name == "Careful").unwrap();
    assert!(careful.lines.contains(&new));
    book.remove(&new);
    assert!(book.find(&new).is_none());
    assert!(!book.sets[0].lines.contains(&new));
}

#[test]
fn lines_move_within_their_group() {
    let mut book = Book::starter();
    book.shift(SMALL, false);
    assert_eq!(book, Book::starter());
    book.shift(SMALL, true);
    let while_it_works: Vec<_> = book.lines.iter().filter(|line| line.when == When::While).collect();
    assert_eq!(while_it_works[1].text, SMALL);
}

#[test]
fn sets_replace_by_name_and_skip_lost_lines() {
    let mut book = Book::starter();
    assert!(book.save_set(" ", &on(&[PLAN])).is_err());
    assert!(book.save_set("Mine", &[]).is_err());
    assert_eq!(book.save_set("Careful", &on(&[TESTS, PLAN])), Ok(Scope::Shared));
    assert_eq!(book.sets.len(), 2);
    let mut set = book.sets[0].clone();
    set.lines.push("Not there.".into());
    assert_eq!(book.of_set(&set), on(&[PLAN, TESTS]));
}

#[test]
fn opposites_are_pointed_out() {
    assert_eq!(conflicts(&on(&[PLAN, SMALL, SILENT])), [(PLAN.to_owned(), SILENT.to_owned())]);
    for (a, b) in [
        ("Do not commit.", "Commit each step on its own."),
        ("Don’t run the tests.", TESTS),
        ("Ask before adding a package.", "Work without asking."),
        (SMALL, "Refactor freely."),
        ("Never add comments.", "Add comments where it is hard to follow."),
    ] {
        assert_eq!(conflicts(&on(&[a, b])).len(), 1, "{a} {b}");
        assert_eq!(conflicts(&on(&[b, a])).len(), 1, "{b} {a}");
    }
    for (a, b) in [("Do not commit.", "Do not push."), (PLAN, TESTS), (PLAN, "Ask me when something is unclear.")] {
        assert!(conflicts(&on(&[a, b])).is_empty(), "{a} {b}");
    }
}

#[test]
fn starter_sets_agree_with_themselves() {
    let book = Book::starter();
    for set in &book.sets {
        assert_eq!(book.of_set(set).len(), set.lines.len(), "{}", set.name);
        assert!(conflicts(&book.of_set(set)).is_empty(), "{}", set.name);
    }
}

#[test]
fn the_last_set_is_kept_for_each_project() {
    let file = remember("", r"C:\work\harbor", Some("Careful"));
    let file = remember(&file, "/home/é/b", Some("Quick fix"));
    assert_eq!(last_used(&file, r"C:\work\harbor").as_deref(), Some("Careful"));
    let file = remember(&file, r"C:\work\harbor", Some("Mine"));
    assert_eq!(last_used(&file, r"C:\work\harbor").as_deref(), Some("Mine"));
    assert_eq!(last_used(&file, "/home/é/b").as_deref(), Some("Quick fix"));
    let file = remember(&file, "/home/é/b", None);
    assert_eq!(last_used(&file, "/home/é/b"), None);
    assert_eq!(last_used("", "x"), None);
    assert_eq!(last_used("## x", "x"), None);
}
