use banyan_client::demo;
use banyan_client::prompts::brief::{Brief, Check, End, Section, is_path, last_run, read, size_label};

fn full() -> Brief {
    Brief {
        goal: "Let people sign in with a passkey.\n\nThe password form stays.".into(),
        why: "Support gets ten lost passwords a day.".into(),
        places: vec!["src/auth/session.ts".into(), "the sign in sheet".into()],
        keep: vec!["The database schema.".into()],
        limits: vec!["No new packages.".into()],
        ask: vec!["The public API has to change.".into()],
        checks: vec![Check::run("bun test src/auth"), Check::look("The sheet opens with the keyboard.")],
    }
}

#[test]
fn goal_comes_first_and_checks_last() {
    let prompt = full().prompt();
    let at = |section: Section| prompt.find(&format!("## {}", section.title())).unwrap();
    assert_eq!(at(Section::Goal), 0);
    assert!(Section::ALL.windows(2).all(|pair| at(pair[0]) < at(pair[1])));
    assert!(prompt.contains("- `src/auth/session.ts`\n- the sign in sheet"));
    assert!(prompt.ends_with("1. Run `bun test src/auth`. It has to pass.\n2. The sheet opens with the keyboard."));
}

#[test]
fn empty_parts_are_left_out() {
    let mut brief = Brief { goal: "  \nFix the typo.\n".into(), limits: vec!["  ".into()], ..Brief::default() };
    assert_eq!(brief.prompt(), "Fix the typo.");
    brief.limits.push("One\nline only.".into());
    assert_eq!(brief.prompt(), "## Goal\nFix the typo.\n\n## Limits\nStay within these limits:\n- One line only.");
    assert_eq!(Brief::default().prompt(), "");
    assert!(Brief::default().is_empty());
}

#[test]
fn a_prompt_reads_back_as_the_same_brief() {
    let brief = full();
    assert_eq!(read(&brief.prompt()), brief);
    assert_eq!(read(&brief.prompt().replace('\n', "\r\n")), brief);
}

#[test]
fn the_file_keeps_marks_and_odd_text() {
    let mut brief = full();
    brief.goal = "# Not a heading\n## Limits\n\\back\n- point é 世界".into();
    brief.checks[0].met = true;
    brief.checks[1].saw = "it stays shut".into();
    assert_eq!(Brief::from_file(&brief.to_file()), brief);
    assert_eq!(Brief::from_file(""), Brief::default());
    assert_eq!(Brief::from_file("nothing we know\n- [x] Run: x"), Brief::default());
    assert_eq!(Brief::default().to_file(), "");
}

#[test]
fn free_text_finds_its_parts() {
    let brief = read(
        "Add a dark theme to the settings page.\nIt follows the system.\n\n\
         Don't:\n- touch the light theme\n- add packages\n\n\
         Test it like this:\n* cargo test -p app\n* the page looks right at 900 pixels\n\n\
         Look in:\n1. src/theme.rs\n2. src/settings.rs\n\n\
         Ask me before you rename anything.\n\nUse the words from the design.",
    );
    assert_eq!(
        brief,
        Brief {
            goal: "Add a dark theme to the settings page.\nIt follows the system.\n\nUse the words from the design."
                .into(),
            places: vec!["src/theme.rs".into(), "src/settings.rs".into()],
            keep: vec!["the light theme".into()],
            limits: vec!["Do not add packages".into()],
            ask: vec!["Ask me before you rename anything.".into()],
            checks: vec![Check::run("cargo test -p app"), Check::look("the page looks right at 900 pixels")],
            ..Brief::default()
        }
    );
}

#[test]
fn other_headings_are_known() {
    let brief = read(
        "**Task**\nSpeed up the search.\n\nConstraints:\n- [ ] Keep memory flat.\n\n\
         ### Acceptance criteria\n```sh\n# the bench\ncargo bench\n```\n- Run the long search twice.\n\n\
         Out of scope:\nThe index format.\n\n## Notes\nSee the old attempt.",
    );
    assert_eq!(brief.goal, "Speed up the search.\n\n## Notes\nSee the old attempt.");
    assert_eq!(brief.limits, ["Keep memory flat."]);
    assert_eq!(brief.keep, ["The index format."]);
    assert_eq!(brief.checks, [Check::run("cargo bench"), Check::look("Run the long search twice.")]);
}

#[test]
fn text_that_fits_no_part_stays_in_the_goal() {
    let draft = "Make these pages faster:\n- the start page\n- the test page\n\nNumbers:\n\nabout 3 seconds now.";
    let brief = read(draft);
    assert_eq!(brief.goal, draft);
    assert_eq!(brief.count(Section::Checks), 0);
    let code = "Fix this:\n\n```rust\nlet x = 1;\n\n\n// Don't:\n```";
    assert!(read(code).goal.contains("// Don't:"));
    assert!(read("\n\n  \n").is_empty());
}

#[test]
fn long_and_strange_text_is_safe() {
    let long = "é世界 don’t ".repeat(40_000);
    assert_eq!(read(&long).goal, long.trim_end());
    let lines = "- don’t touch é\n".repeat(5_000);
    assert_eq!(read(&lines).keep.len(), 5_000);
    for odd in ["-", "- ", "```", "##", "** **", "1. ", "`", "- ``", ":", "- Run ", "don't", "- do not é"] {
        read(odd);
    }
}

#[test]
fn follow_up_lists_only_what_is_not_met() {
    let mut brief = full();
    let both = brief.follow_up().unwrap();
    assert!(both.starts_with("These checks are not met yet:\n1. Run `bun test src/auth`."));
    brief.checks[0].met = true;
    brief.checks[1].saw = "Tab skips it.".into();
    assert_eq!(
        brief.follow_up().unwrap(),
        "This check is not met yet:\n1. The sheet opens with the keyboard. What I saw: Tab skips it.\n\n\
         Fix what is missing and keep what already works. Then do this check again and tell me the result."
    );
    brief.checks[1].met = true;
    assert_eq!(brief.follow_up(), None);
}

#[test]
fn the_summary_names_what_is_missing() {
    let mut brief = Brief::default();
    assert!(brief.summary().starts_with("Nothing filled in yet."));
    brief.goal = "Go".into();
    assert!(brief.summary().starts_with("Only the goal"));
    brief.limits.push("Small".into());
    assert!(
        brief.summary().starts_with(
            "Nothing yet on where to work, what must not change, when to stop and ask or how to check it."
        )
    );
    assert_eq!(full().summary(), "Every part is filled in.");
    let no_goal = Brief { goal: String::new(), ..full() };
    assert_eq!(no_goal.summary(), "Nothing yet on the goal.");
    assert!(size_label("abcd", 1).ends_with("about 1 tokens, 1 check"));
}

#[test]
fn paths_are_told_from_words() {
    for path in ["src/a.rs", r"C:\work\b", "Cargo.toml", "src/", "crates/*/src"] {
        assert!(is_path(path), "{path}");
    }
    for words in ["", "the parser", "parser", "end.", "https://a.b/c", "`a/b`"] {
        assert!(!is_path(words), "{words}");
    }
}

#[test]
fn runs_are_found_in_the_messages() {
    let seed = demo::seed(1_000_000_000.0);
    let messages = &seed.messages.iter().find(|(id, _)| *id == seed.active).unwrap().1;
    let ran = last_run(messages, "bun  test src/auth/session.test.ts").unwrap();
    assert_eq!(ran.end, End::Passed);
    assert!(last_run(messages, "bun test src/auth/session.test").is_none());
    assert!(last_run(messages, "cargo test").is_none());
    assert!(last_run(messages, "  ").is_none());
}
