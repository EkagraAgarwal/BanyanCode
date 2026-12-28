use std::fs;
use std::path::PathBuf;

use banyan_client::prompts::rules::{Roots, Source, Why, compare, demo, gather, mentioned, outline, without};

/// A folder of its own for one test, gone afterwards.
struct Folder(tempfile::TempDir);

impl Folder {
    fn with(files: &[(&str, &str)]) -> Self {
        let folder = Self(tempfile::tempdir().unwrap());
        for (path, text) in files {
            let path = folder.at(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        folder
    }

    fn at(&self, path: &str) -> PathBuf {
        path.split('/').fold(self.0.path().to_path_buf(), |at, part| at.join(part))
    }

    fn roots(&self, directory: &str) -> Roots {
        Roots {
            directory: self.at(directory),
            home: Some(self.at("home")),
            config: Some(self.at("home/.config/banyancode")),
        }
    }
}

fn names(sources: &[Source]) -> Vec<(&str, Why)> {
    sources.iter().map(|source| (source.name.as_str(), source.why)).collect()
}

fn rules(text: &str) -> Vec<Source> {
    vec![Source { name: "AGENTS.md".into(), why: Why::Folder, text: text.into(), problem: None }]
}

#[test]
fn files_come_in_the_order_the_service_sends_them() {
    let folder = Folder::with(&[
        ("home/.config/banyancode/AGENTS.md", "- Mine"),
        (
            "home/.config/banyancode/banyancode.jsonc",
            "{\n  // mine\n  \"instructions\": [\"~/notes.md\", \"https://a.dev/x//y.md\",],\n}",
        ),
        ("home/notes.md", "- Notes"),
        ("home/work/AGENTS.md", "- Above the repository"),
        ("home/work/shop/.git/HEAD", ""),
        ("home/work/shop/AGENTS.md", "- Root"),
        ("home/work/shop/banyancode.json", r#"{"instructions": ["docs/*.md", "missing.md"]}"#),
        ("home/work/shop/docs/b.md", "- B"),
        ("home/work/shop/docs/a.md", "- A"),
        ("home/work/shop/docs/c.txt", "- C"),
        ("home/work/shop/web/AGENTS.md", "- Web"),
        ("home/work/shop/web/src/cart/AGENTS.md", "- Cart"),
        ("home/work/shop/web/src/cart/total.ts", ""),
        ("home/work/shop/web/CLAUDE.md", "- Claude"),
    ]);
    let found = gather(&folder.roots("home/work/shop/web"), &["src/cart/total.ts".into(), "../../x.ts".into()]);
    let slash = |name: &str| name.replace('\\', "/");
    let found: Vec<_> = names(&found).into_iter().map(|(name, why)| (slash(name), why)).collect();
    let expected = [
        ("~/.config/banyancode/AGENTS.md", Why::Everywhere),
        ("AGENTS.md", Why::Folder),
        ("~/work/shop/AGENTS.md", Why::Folder),
        ("~/work/AGENTS.md", Why::Folder),
        ("~/notes.md", Why::Settings),
        ("https://a.dev/x//y.md", Why::Settings),
        ("~/work/shop/docs/a.md", Why::Settings),
        ("~/work/shop/docs/b.md", Why::Settings),
        ("missing.md", Why::Settings),
        ("src/cart/AGENTS.md", Why::Nearby),
        ("CLAUDE.md", Why::Other),
    ];
    assert_eq!(found, expected.map(|(name, why)| (name.to_owned(), why)));
}

#[test]
fn outside_the_home_folder_the_repository_is_the_end() {
    let folder = Folder::with(&[
        ("srv/AGENTS.md", "- Not ours"),
        ("srv/shop/.git/HEAD", ""),
        ("srv/shop/AGENTS.md", "- Root"),
        ("srv/shop/web/AGENTS.md", " \n"),
        ("srv/shop/web/x.ts", ""),
    ]);
    let found = gather(&folder.roots("srv/shop/web"), &[]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].text, "- Root");
    assert_eq!(gather(&folder.roots("srv/nowhere"), &["a/b.ts".into()]), []);
    assert_eq!(gather(&Roots::default(), &[]), []);
}

#[test]
fn long_and_broken_files_are_told() {
    let folder = Folder::with(&[("p/AGENTS.md", &"é".repeat(300_000)), ("p/banyancode.json", "{ broken")]);
    fs::write(folder.at("p/CLAUDE.md"), [0xff, 0xfe, b'a']).unwrap();
    let found = gather(&folder.roots("p"), &[]);
    assert_eq!(found.len(), 2);
    assert!(found[0].problem.is_some() && found[0].text.len() <= 400_000);
}

#[test]
fn an_outline_has_one_entry_for_each_rule() {
    let text = "---\nname: x\n---\nIntro line\ngoes on.\n\n# One\n\n- First rule\n  that wraps\n- Second\n\n## Two ##\n1. Step\n2) Next\n\n```sh\n# not a heading\nrun it\n```\n\n| a | b |\n| - | - |\n\nLast.\n\n### Empty\n";
    let sections = outline(text);
    let flat: Vec<_> = sections
        .iter()
        .map(|section| {
            (
                section.title.as_str(),
                section.depth,
                section.rules.iter().map(|rule| rule.text.as_str()).collect::<Vec<_>>(),
            )
        })
        .collect();
    assert_eq!(
        flat,
        [
            ("", 0, vec!["Intro line goes on."]),
            ("One", 1, vec!["First rule that wraps", "Second"]),
            ("Two", 2, vec!["Step", "Next", "# not a heading\nrun it", "| a | b |\n| - | - |", "Last."]),
            ("Empty", 3, vec![]),
        ]
    );
    assert_eq!(sections[1].rules[0].line, 9);
    for odd in ["", "```", "---", "---\n", "#", "|", "- ", "1.", "é\n- é"] {
        outline(odd);
    }
}

#[test]
fn lines_that_repeat_a_rule_are_found() {
    let sources = demo(&[]);
    let repeats = [
        "Run the tests with bun test.",
        "Never edit a migration that is already merged.",
        "Money is always an integer number of cents.",
        "Every schema change needs a migration.",
        "- Keep answers short",
        "Don't add comments that repeat the code",
    ];
    for draft in repeats {
        let reading = compare(draft, &sources);
        assert_eq!(reading.repeats.len(), 1, "{draft}: {reading:?}");
        assert_eq!(reading.clashes, [], "{draft}");
    }
    let fine = [
        "Run the tests in src/auth/session.ts with bun test 5 times.",
        "Add a migration for the berth table.",
        "Why do the tests use the real database?",
        "Fix the money rounding in the invoice.",
        "Run it.",
        "Show dates in the booking list.",
        "Every page should load in under a second.",
    ];
    for draft in fine {
        let reading = compare(draft, &sources);
        assert_eq!((reading.repeats, reading.clashes), (vec![], vec![]), "{draft}");
    }
}

#[test]
fn lines_that_go_against_a_rule_are_found() {
    let sources = demo(&["src/auth/session.ts".into()]);
    let clashes = [
        ("Install zod with npm install.", "never npm"),
        ("Use a default export for the page.", "default exports"),
        ("Log the token when the login fails.", "Never log a token"),
        ("Fix the rounding bug, no tests.", "starts with a test"),
        ("Skip the tests for this one.", "starts with a test"),
        ("Edit the merged migration that is already there.", "Never edit a migration"),
    ];
    for (draft, rule) in clashes {
        let reading = compare(draft, &sources);
        assert_eq!(reading.clashes.len(), 1, "{draft}: {reading:?}");
        assert!(reading.clashes[0].rule.contains(rule), "{draft}: {}", reading.clashes[0].rule);
    }
    let fine = [
        // Naming it is the asking that the rule wants.
        "Commit when you are done.",
        "Add the zod dependency.",
        "Don't use default exports here.",
        "Add a CSV export to the bookings page.",
        "Use bun, not npm.",
        "Throw away the old layout.",
        "Edit the berth page.",
        "Don't change the tests.",
        "Is npm still used anywhere?",
        "Explain how the migration works.",
        "Add a test with the real database.",
    ];
    for draft in fine {
        assert_eq!(compare(draft, &sources).clashes, [], "{draft}");
    }
}

#[test]
fn rules_near_the_draft_come_first() {
    let sources = demo(&["src/auth/session.ts".into()]);
    let near = compare("Show the booking dates in the marina's time zone on the page.", &sources).near;
    assert!(near[0].rule.starts_with("Dates are stored in UTC"), "{near:?}");
    let near = compare("Read the session cookies in src/auth/session.ts once.", &sources).near;
    assert_eq!((near[0].source.as_str(), near[0].sent), ("src/auth/AGENTS.md", false));
    assert_eq!(compare("Hello", &sources).near, []);
}

#[test]
fn standing_rules_can_be_taken_out_of_a_draft() {
    let draft = "Add a filter to the list. Always sort lists by name\n- from now on, use tabs in this project";
    let standing = compare(draft, &[]).standing;
    let found: Vec<_> = standing.iter().map(|standing| standing.rule.as_str()).collect();
    assert_eq!(found, ["- Always sort lists by name.", "- Use tabs in this project."]);
    for fine in ["The login always fails.", "It never returns.", "Should we always sort?", "Fix the list.", "Always?"] {
        assert_eq!(compare(fine, &[]).standing, [], "{fine}");
    }
    assert_eq!(compare("Always run the tests with bun test.", &demo(&[])).standing, []);
}

#[test]
fn cutting_a_line_leaves_the_rest_tidy() {
    let cut = |draft: &str, ix: usize| {
        let reading = compare(draft, &rules("- Run the tests with bun test"));
        without(draft, &reading.repeats[ix].range).unwrap()
    };
    assert_eq!(cut("Fix it. Run the tests with bun test. Then stop.", 0), "Fix it. Then stop.");
    assert_eq!(cut("Fix it:\n- a\n- run the tests with bun test\n- b", 0), "Fix it:\n- a\n- b");
    assert_eq!(cut("Fix é.\n\nRun the tests with bun test.\n\nBye", 0), "Fix é.\n\nBye");
    assert_eq!(cut("Run the tests with bun test.", 0), "");
    assert_eq!(without("é", &(0..1)), None);
    assert_eq!(without("a", &(0..9)), None);
}

#[test]
fn paths_in_a_draft_are_found() {
    let text = r"Fix @src/auth/session.ts:12, (src\db\client.ts) and `web/`, see https://a.dev/b/c, /etc/hosts and ../x/y.ts. src/auth/session.ts";
    assert_eq!(mentioned(text), ["src/auth/session.ts", "src/db/client.ts"]);
}

#[test]
fn any_text_is_survived() {
    let sources = demo(&[]);
    for odd in [
        "",
        "```",
        "é",
        "never",
        "don't",
        "- ",
        "no",
        "not",
        "instead of",
        "修复 npm。",
        "İ never İ",
        "a\r\nb\r\n",
        "? . !",
        "-",
        "- - ,",
    ] {
        compare(odd, &sources);
        compare("Never use é. Always test.", &rules(odd));
    }
    let long = "Never use the big é thing, run the tests. ".repeat(20_000);
    let started = std::time::Instant::now();
    compare(&long, &rules(&"- Never use the small thing without a test\n".repeat(5000)));
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}
