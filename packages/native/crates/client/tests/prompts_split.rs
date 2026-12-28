//! Cutting a draft into tasks, and what is worth saying about them before they start.

use banyan_client::model::Project;
use banyan_client::prompts::split::*;

fn best(draft: &str) -> Plan {
    let plans = plans(draft);
    plans[guess(draft, &plans)].clone()
}

fn own(plan: &Plan) -> Vec<&str> {
    plan.items.iter().map(|item| item.own.as_str()).collect()
}

#[test]
fn a_list_gets_what_is_above_and_below_it() {
    let plan =
        best("We are cleaning up harbor.\nDo these:\n\n- Fix the login\n- Update the docs\n\nKeep changes small.");
    assert_eq!(plan.kind, Kind::List);
    assert_eq!(plan.label, "2 bullets");
    assert_eq!(own(&plan), ["Fix the login", "Update the docs"]);
    assert_eq!(plan.items[0].text, "We are cleaning up harbor.\nDo these:\n\nFix the login\n\nKeep changes small.");
}

#[test]
fn nested_lines_stay_with_their_parent() {
    let plan = best("1. Routes\n   - add login\n   - add logout\n\n   In src/auth.\n2) Sheet\ncontinued here\n3. Docs");
    assert_eq!(own(&plan), ["Routes\n- add login\n- add logout\n\nIn src/auth.", "Sheet\ncontinued here", "Docs"]);
    assert_eq!(plan.label, "3 numbered items");
    assert_eq!(plan.ending, "");
}

#[test]
fn nested_lines_keep_their_shape() {
    let plan = best("- One\n    - inner\n      - deeper\n- Two\n   ```\n   if x:\n     y\n   ```");
    assert_eq!(own(&plan), ["One\n- inner\n  - deeper", "Two\n```\nif x:\n  y\n```"]);
}

#[test]
fn tabs_and_windows_line_ends_nest_too() {
    let plan = best("- One\r\n\t- inner\r\n- Two\r\n");
    assert_eq!(own(&plan), ["One\n- inner", "Two"]);
}

#[test]
fn ticked_boxes_are_done() {
    let plan = best("- [ ] Write it\n- [x] Plan it\n- [X] Name it");
    assert_eq!(plan.label, "3 check boxes");
    assert_eq!(own(&plan), ["Write it", "Plan it", "Name it"]);
    assert_eq!(plan.items.iter().map(|item| item.done).collect::<Vec<_>>(), [false, true, true]);
}

#[test]
fn code_and_rules_are_not_items() {
    let plan = best("- Run this:\n```sh\n- not an item\n\n# not a heading\n```\n- Second\n\n---\n\n2026. A year");
    assert_eq!(own(&plan), ["Run this:\n```sh\n- not an item\n\n# not a heading\n```", "Second"]);
    assert_eq!(plan.ending, "---\n\n2026. A year");
    assert!(plans("- - -\n* * *").iter().all(|plan| plan.kind != Kind::List));
}

#[test]
fn headings_with_text_are_tasks() {
    let draft = "# Release\nShared words.\n\n## Server\n- routes\n- tests\n\n## Client\n- sheet\n- icon";
    let plan = best(draft);
    assert_eq!(plan.kind, Kind::Headings);
    assert_eq!(own(&plan), ["Server\n\n- routes\n- tests", "Client\n\n- sheet\n- icon"]);
    assert_eq!(plan.shared, "# Release\nShared words.");
    assert_eq!(plans(draft).len(), 3);
}

#[test]
fn every_level_of_headings_is_offered_and_the_biggest_is_the_guess() {
    let draft = "# Fix login\n## Why\nx\n## How\ny\n# Fix logout\nz";
    assert_eq!(own(&best(draft)), ["Fix login\n\n## Why\nx\n## How\ny", "Fix logout\n\nz"]);
    let inner = plans(draft).pop().unwrap();
    assert_eq!(own(&inner), ["Why\n\nx", "How\n\ny"]);
    assert_eq!(inner.ending, "# Fix logout\nz");
}

#[test]
fn one_list_under_headings_is_the_list_of_tasks() {
    let plan =
        best("## Context\nHarbor is a marina app.\n\n## Tasks\n- a thing\n- b thing\n\n## Rules\nNo new packages.");
    assert_eq!(own(&plan), ["a thing", "b thing"]);
    assert_eq!(plan.ending, "## Rules\nNo new packages.");
}

#[test]
fn the_announced_list_wins_over_the_rules() {
    let plan = best("Rules:\n- small\n- tested\n\nTasks:\n- login\n- logout\n- docs");
    assert_eq!(own(&plan), ["login", "logout", "docs"]);
    assert!(plan.shared.starts_with("Rules:\n- small"));
}

#[test]
fn plain_lines_are_tasks_when_there_is_no_list() {
    let plan = best("In harbor, please:\nFix the login\nUpdate the docs\n\nAsk me when unsure.");
    assert_eq!(plan.kind, Kind::Lines);
    assert_eq!(own(&plan), ["Fix the login", "Update the docs"]);
    assert_eq!((plan.shared.as_str(), plan.ending.as_str()), ("In harbor, please:", "Ask me when unsure."));
    assert_eq!(own(&best("First\n\nSecond\n\nThird")), ["First", "Second", "Third"]);
}

#[test]
fn nothing_to_cut_gives_no_plan() {
    for draft in ["", "  \n", "One line", "- only one", "# One\ntext"] {
        assert!(plans(draft).iter().all(|plan| plan.items.len() > 1), "{draft:?}");
    }
    assert!(plans("One line").is_empty());
    assert!(plans("").is_empty());
}

#[test]
fn a_long_list_is_cut_and_says_so() {
    let draft = (0..70).map(|ix| format!("- task {ix}")).collect::<Vec<_>>().join("\n");
    let plan = best(&draft);
    assert_eq!((plan.items.len(), plan.over), (MOST, 20));
}

#[test]
fn titles_are_short_and_plain() {
    assert_eq!(title("**Login**: add `createSession`.\nmore"), "Login");
    assert_eq!(title("## Fix `a.ts`."), "Fix a.ts");
    let long = title(&"ü wörter ".repeat(20));
    assert!(long.chars().count() <= 63 && long.ends_with("..."), "{long}");
    assert_eq!(title("```\n"), "");
}

#[test]
fn finds_blanks_once_and_in_order() {
    assert_eq!(
        blanks("Port {{file}} to {{ language }}, then test {{file}}. {{}} {{a\nb}} {{{x}}}"),
        ["file", "language", "x"]
    );
    assert!(blanks("no {blank} here {{").is_empty());
}

#[test]
fn one_value_per_line_fills_one_blank() {
    let plan = table("Add tests for {{file}}. Keep {{file}} as it is.", "src/a.ts, and its helper\n\nsrc/b.ts\r\n");
    assert_eq!(plan.items.len(), 2);
    assert_eq!(plan.items[0].text, "Add tests for src/a.ts, and its helper. Keep src/a.ts, and its helper as it is.");
    assert_eq!(plan.items[1].title, "src/b.ts");
}

#[test]
fn pasted_columns_fill_several_blanks() {
    let draft = "Port {{file}} to {{language}}.";
    let tabs = table(draft, "a.py\tRust\nb.py\tGo");
    let commas = table(draft, "a.py, Rust\n\"b, c.py\",\"Go \"\"new\"\"\"");
    assert_eq!(tabs.items[1].text, "Port b.py to Go.");
    assert_eq!(commas.items[0].text, "Port a.py to Rust.");
    assert_eq!(commas.items[1].text, "Port b, c.py to Go \"new\".");
}

#[test]
fn a_first_row_with_names_orders_the_columns() {
    let plan = table("Port {{file}} to {{language}}.", "Language\tOwner\tFile\nRust\tMia\ta.py");
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].text, "Port a.py to Rust.");
}

#[test]
fn a_short_row_keeps_its_blank_and_says_so() {
    let plan = table("Port {{file}} to {{language}}.", "a.py");
    assert_eq!(plan.items[0].text, "Port a.py to {{language}}.");
    assert_eq!(plan.items[0].problem.as_deref(), Some("No value for \"language\""));
}

#[test]
fn values_are_not_filled_again() {
    assert_eq!(table("{{a}} {{b}}", "{{b}}\tx").items[0].text, "{{b}} x");
}

#[test]
fn finds_files_in_words() {
    let text = r"See @src/auth/session.ts:12, `.\src\db.rs` and (README.md). Also src/http/ and e.g. and/or v1.2 https://a.io/b.js 3.5 node.js";
    assert_eq!(files(text), ["src/auth/session.ts", "src/db.rs", "README.md", "src/http/", "node.js"]);
}

#[test]
fn points_out_files_two_tasks_name() {
    let found = overlaps(
        &["Change src/auth/session.ts", "Read session.ts and src/ui/a.tsx", "Tidy src/ui/", "Write docs/a.md"],
        "Read AGENTS.md",
    );
    assert_eq!(
        found,
        [
            Overlap { file: "src/auth/session.ts".into(), tasks: vec![0, 1] },
            Overlap { file: "src/ui/a.tsx".into(), tasks: vec![1, 2] },
        ]
    );
    assert!(overlaps(&["AGENTS.md first", "AGENTS.md too"], "Read AGENTS.md").is_empty());
}

#[test]
fn notices_tasks_that_wait() {
    assert_eq!(waits("Once the routes exist, add the button", 1).as_deref(), Some("Once the routes exist"));
    assert_eq!(waits("Then run the tests.", 2).as_deref(), Some("Then run the tests"));
    assert_eq!(waits("Then run the tests.", 0), None);
    assert_eq!(waits("Write docs from task 1", 2).as_deref(), Some("from task 1"));
    assert_eq!(waits("Use the result of the previous task", 1).as_deref(), Some("the previous task"));
    assert_eq!(waits("Fix the login, then test it", 1), None);
    assert_eq!(waits("Thenable values in once()", 1), None);
}

#[test]
fn finds_the_git_project() {
    let project_at = |id: &str, at: &str, vcs: Option<&str>| Project {
        id: id.into(),
        canonical: at.into(),
        vcs: vcs.map(Into::into),
        ..Default::default()
    };
    let known = [project_at("a", r"C:\work\harbor", Some("git")), project_at("b", "/notes", None)];
    assert_eq!(project(&known, None, "C:/work/harbor/src").map(|project| project.id.as_str()), Ok("a"));
    assert_eq!(project(&known, Some("a"), "/elsewhere").map(|project| project.id.as_str()), Ok("a"));
    assert!(project(&known, None, "/notes").is_err());
    assert!(project(&known, None, r"C:\work\harbor-two").is_err());
}

#[test]
fn folder_names_are_short_and_plain() {
    assert_eq!(folder_name("Fix the login: src/auth"), "fix-the-login-src-auth");
    assert_eq!(folder_name("修正"), "task");
    assert!(folder_name(&"word ".repeat(30)).len() <= 40);
}

#[test]
fn choices_follow_their_task_when_the_draft_changes() {
    let items = |draft: &str| best(draft).items;
    let old = items("- a\n- b\n- c");
    assert_eq!(carried(&old, &items("- c\n- a")), [Some(2), Some(0)]);
    assert_eq!(carried(&old, &items("- a\n- b changed\n- c")), [Some(0), Some(1), Some(2)]);
    assert_eq!(carried(&old, &items("- a\n- new\n- b\n- c")), [Some(0), None, Some(1), Some(2)]);
}
