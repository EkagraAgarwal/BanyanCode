use std::collections::{BTreeSet, HashMap};

use banyan_client::prompts::check::{Around, Asks, Finding, Kind, Off, Seen, check, look, paths, searches};

fn run(text: &str) -> Vec<Finding> {
    check(text, &Around::default(), &BTreeSet::new()).findings
}

fn kinds(text: &str) -> Vec<Kind> {
    run(text).into_iter().map(|finding| finding.kind).collect()
}

fn one(text: &str, kind: Kind) -> Finding {
    let found = run(text);
    let kinds: Vec<_> = found.iter().map(|finding| finding.kind).collect();
    found.into_iter().find(|finding| finding.kind == kind).unwrap_or_else(|| panic!("{kind:?} in {text:?}: {kinds:?}"))
}

/// Presses the fix with this label.
fn press(text: &str, kind: Kind, label: &str) -> String {
    let finding = one(text, kind);
    let fix = finding.fixes.iter().find(|fix| fix.label == label).unwrap_or_else(|| panic!("{:?}", finding.fixes));
    fix.apply(text).expect("the fix fits its own text")
}

#[test]
fn prompts_that_say_enough_stay_quiet() {
    let fine = [
        "In src/auth/session.ts, rename `getUser` to `currentUser` and update the callers. Run bun test when done.",
        "Why does the booking test fail on Windows?",
        "Where is the session cookie set?",
        "How do I add a route?",
        "What's the difference between useMemo and useCallback here?",
        "Can you explain how hold-expiry works?",
        "Fix the typo in README.md: \"recieve\" should be \"receive\".",
        "Add a test for `parseDate` in src/lib/dates.ts that covers leap years.",
        "Remove the unused import in src/db/client.ts and run the linter.",
        "Run the tests and fix what fails.",
        "Commit this with the message \"fix: keep the cookie\" and push.",
        "Bump the version to 1.4.2 and update the changelog.",
        "Set the timeout in src/http/router.ts to 30 seconds and check that the router tests pass.",
        "Fix the login page: the submit button should stay disabled until both fields are filled. Check with bun test.",
        "Explain the build pipeline to me.",
        "Refactor src/lib/money.ts so that every amount is an integer number of cents. The money tests must still pass.",
        "It would be nice to have dark mode on the settings page. Test it in both themes, with the same colours as the header.",
        "Review the changes on this branch and list anything risky.",
        "Update the README with the new install command, `bun install`.",
        "Add better-sqlite3 to package.json and check that the tests still pass.",
        "Improve error handling in src/http/router.ts: every handler should return a JSON body with a code. Verify with curl.",
        "Move the /etc/hosts note from the docs to README.md.",
        "Some users report that the booking page loads twice. Find out why.",
        "In src/a.ts, use the API and the JSON and HTTP helpers from the SDK, then run the tests.",
        "ok go ahead",
        "yes",
        "thanks, that looks good",
        "Search results should be sorted by price in src/search/ranking.ts. Verify with the ranking test.",
        "Handle the case where `user` is null in src/users/user-profile.ts and add a test for it.",
    ];
    for text in fine {
        assert_eq!(kinds(text), [], "{text}");
    }
}

#[test]
fn prompts_that_leave_something_open_are_told_so() {
    let open: &[(&str, Kind, &str)] = &[
        ("Fix it", Kind::Pointer, "it"),
        ("This is broken", Kind::Pointer, "This"),
        ("make it faster please", Kind::Pointer, "it"),
        ("Why does it fail?", Kind::Pointer, "it"),
        ("Add a rate limit to login, 5 tries a minute.", Kind::Place, "Add a rate limit to login, 5 tries a minute"),
        ("Improve performance", Kind::Place, "Improve performance"),
        ("Refactor src/auth/session.ts", Kind::Done, "Refactor src/auth/session.ts"),
        ("Clean up the booking service", Kind::Done, "Clean up the booking service"),
        ("Make the search page better", Kind::Vague, "better"),
        (
            "Implement passkeys in src/auth/passkey-routes.ts",
            Kind::Test,
            "Implement passkeys in src/auth/passkey-routes.ts",
        ),
        ("Refactor src/auth/tokens.ts but don't change tokens.ts", Kind::Contradiction, "don't change tokens.ts"),
        ("Refactor the parser. Don't touch the parser.", Kind::Contradiction, "Don't touch the parser"),
        ("Do a quick fix of the router and a thorough review of it", Kind::Contradiction, "quick fix"),
        ("I get an error on the login page, fix it", Kind::ErrorText, "an error"),
        ("The checkout page doesn't work", Kind::ErrorText, "doesn't work"),
        ("Set the timeout to 30 in the router", Kind::Unit, "timeout to 30"),
        ("Set the sidebar width to 240", Kind::Unit, "width to 240"),
        ("Support png, jpg etc. in the upload form", Kind::Vague, "etc"),
        ("Add some tests for the router", Kind::Vague, "some"),
        ("Handle edge cases in the date parser", Kind::Vague, "edge cases"),
        ("Add an export button to the bookings page", Kind::Look, "Add an export button to the bookings page"),
        ("Why is the cache cold? Add a warm-up job to the worker.", Kind::Mixed, "Why is the cache cold?"),
        ("The search page broke last week, find the commit and fix the ranking", Kind::Date, "last week"),
        (
            "DO NOT EVER CHANGE THE PUBLIC API of the parser. Rename the parser's fields.",
            Kind::Capitals,
            "DO NOT EVER CHANGE THE PUBLIC API",
        ),
    ];
    for (text, kind, quote) in open {
        assert_eq!(one(text, *kind).quote, *quote, "{text}");
    }
}

#[test]
fn a_talk_that_is_under_way_may_say_it() {
    let around = Around { talking: true, ..Default::default() };
    for text in ["fix it", "now do the same for logout", "add a rate limit too", "why does it fail?"] {
        assert_eq!(check(text, &around, &BTreeSet::new()).findings, [], "{text}");
    }
}

#[test]
fn secrets_are_found_and_blanked_and_never_shown_whole() {
    let key = format!("sk-ant-api03-{}", "a1B2c3D4e5".repeat(4));
    let text = format!("Use {key} to call the API in src/lib/config.ts\npassword: hunter42x");
    let finding = one(&text, Kind::Secret);
    assert!(!finding.quote.contains(&key) && finding.quote.starts_with("sk-ant"), "{}", finding.quote);
    let fixed = press(&text, Kind::Secret, "Blank them all out");
    assert_eq!(fixed, "Use <removed> to call the API in src/lib/config.ts\npassword: <removed>");
    assert!(!kinds(&fixed).contains(&Kind::Secret));

    let real = [
        "token = \"9f8a7b6c5d4e3f2a1b0c\"".to_owned(),
        "DATABASE_URL=postgres://admin:s3cr3tPw9@db.internal:5432/app".to_owned(),
        "AWS_ACCESS_KEY_ID=AKIAIOSFODNN7QWERTYU".to_owned(),
        format!("Authorization: Bearer eyJ{}.eyJ{}.c2ln", "hbGciOiJIUzI1NiJ9", "zdWIiOiIxMjM0In0"),
        "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk\n-----END OPENSSH PRIVATE KEY-----".to_owned(),
        format!("```\nGITHUB_TOKEN=ghp_{}\n```", "16C7e42F292c6912E7710c838347Ae178B4a"),
    ];
    for text in &real {
        assert_eq!(kinds(text).first(), Some(&Kind::Secret), "{text}");
    }
    let harmless = [
        "Why is `password: string` not checked?",
        "const token = getToken(user1);",
        "API_KEY=process.env.API_KEY1",
        "password = \"your-password1\"",
        "token: Uint8Array",
        "What does the sk-learn-pipeline-with-scaler step do?",
        "postgres://postgres:postgres@localhost:5432/test",
        "Look at commit 09dd635fb1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6 for the secret sauce",
        "SECRET_KEY=$SECRET_KEY_2",
        "Is the token expiry 3600s?",
    ];
    for text in harmless {
        assert!(!kinds(text).contains(&Kind::Secret), "{text}");
    }
}

#[test]
fn files_are_looked_up_in_the_project() {
    let project: Vec<String> =
        ["src/auth/session.ts", "src/http/index.ts", "src/db/index.ts", "src/auth/tokens.ts"].map(Into::into).into();
    assert_eq!(look("src/auth/session.ts", &project), Seen::There);
    assert_eq!(look("session.ts", &project), Seen::There);
    assert_eq!(look("SRC/Auth/Session.ts", &project), Seen::There);
    assert_eq!(look("index.ts", &project), Seen::Several(vec!["src/db/index.ts".into(), "src/http/index.ts".into()]));
    assert_eq!(look("src/auth/sesion.ts", &project), Seen::Missing(Some("src/auth/session.ts".into())));
    assert_eq!(look("src/user/session.ts", &project), Seen::Missing(Some("src/auth/session.ts".into())));
    assert_eq!(look("banana.py", &project), Seen::Missing(None));
    assert_eq!(look(r"session.ts", &[r"src\auth\session.ts".into()]), Seen::There);
    assert_eq!(searches("src/auth/pass-key-route.ts"), ["pass-key-route.ts", "pass-key-route", "route", "rout"]);

    let text = r"Fix @src/auth/sesion.ts:42 and src\db\index.ts, then create src/auth/new.ts. See https://a.dev/x.js and node.js or @scope/pkg.";
    let named = paths(text);
    let found: Vec<_> = named.iter().map(|named| (named.path.as_str(), named.new)).collect();
    assert_eq!(found, [("src/auth/sesion.ts", false), ("src/db/index.ts", false), ("src/auth/new.ts", true)]);

    let files = HashMap::from([
        ("src/auth/sesion.ts".to_owned(), look("src/auth/sesion.ts", &project)),
        ("src/auth/new.ts".to_owned(), Seen::Missing(None)),
    ]);
    let report = check(text, &Around { files, ..Default::default() }, &BTreeSet::new());
    let missing: Vec<_> = report.findings.iter().filter(|finding| finding.kind == Kind::MissingFile).collect();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].fixes[0].label, "Use src/auth/session.ts");
    assert!(missing[0].fixes[0].apply(text).unwrap().starts_with("Fix @src/auth/session.ts and"));
}

#[test]
fn fixes_change_only_what_they_say() {
    assert_eq!(press("Fix it", Kind::Pointer, "Name it"), "Fix [name it]");
    assert_eq!(
        press("Refactor src/a.ts\n", Kind::Done, "Name a check"),
        "Refactor src/a.ts\n\nCheck: run [command] and fix what it reports."
    );
    assert_eq!(
        press("Set the timeout to 30 in the router", Kind::Unit, "Seconds"),
        "Set the timeout to 30 seconds in the router"
    );
    assert_eq!(
        press(
            "Refactor the parser. Don't touch the parser. Run the tests.",
            Kind::Contradiction,
            "Drop \"Don't touch the parser\""
        ),
        "Refactor the parser. Run the tests."
    );
    assert_eq!(
        press("Support png, jpg etc. in the upload form", Kind::Vague, "Write out the rest"),
        "Support png, jpg [what else] in the upload form"
    );
    let calm = press(
        "NEVER EVER TOUCH THE PUBLIC API or the parser. Add a field to the parser.",
        Kind::Capitals,
        "Use small letters",
    );
    assert!(calm.starts_with("Never ever touch the public API or the parser."), "{calm}");
}

#[test]
fn a_blank_left_open_is_told_and_can_go_again() {
    let text = "Refactor src/a.ts\n\nCheck: run [command] and fix what it reports.";
    assert_eq!(kinds(text), [Kind::Blank]);
    assert_eq!(press(text, Kind::Blank, "Take the line out"), "Refactor src/a.ts");
    assert_eq!(press("Fix [name it]", Kind::Blank, "Take it out"), "Fix");
}

#[test]
fn several_jobs_are_numbered() {
    let text =
        "Add CSV export to the bookings page. Upgrade the date library to version 4. Rename the harbor logo to anchor.";
    assert_eq!(
        press(text, Kind::ManyJobs, "Number the jobs"),
        "Job 1: Add CSV export to the bookings page.\n\nJob 2: Upgrade the date library to version 4.\n\nJob 3: Rename the harbor logo to anchor."
    );
    let steps = [
        "Add a cache to the search service, invalidate the cache when a berth changes, and show the cache age in the admin page.",
        "Build passkey sign-in:\n- add the routes to src/auth/passkey-routes.ts\n- store the credential in the schema\n- write a test for the login",
        "Extract the price code from the booking service, move it to src/lib/money.ts and update its callers.",
    ];
    for text in steps {
        assert!(!kinds(text).contains(&Kind::ManyJobs), "{text}");
    }
}

#[test]
fn an_error_with_its_text_is_enough() {
    let told = [
        "I get an error on the login page: Cannot read properties of undefined. Fix the page.",
        "The router throws \"cannot find module foo\", fix the router",
        "The login route returns a 500 error, fix the route",
        "The build is broken, fix the script:\n```\nerror[E0308]: mismatched types\n```",
        "Show an error when the form is empty in the login page",
        "Add an error message to the login form",
    ];
    for text in told {
        assert!(!kinds(text).contains(&Kind::ErrorText), "{text}: {:?}", kinds(text));
    }
}

#[test]
fn no_change_and_change_live_together_when_they_differ() {
    let fine = [
        "Refactor the parser but don't change its tests. The tests must pass.",
        "Change the login page without changing the signup page.",
        "Don't commit yet. Rename the parser field.",
        "Refactor src/auth/session.ts. Don't change the public API.",
        "Add a column to the table, don't add an index.",
        "Rename the field in the parser and don't change anything else in the parser.",
    ];
    for text in fine {
        assert!(!kinds(text).contains(&Kind::Contradiction), "{text}");
    }
}

#[test]
fn long_pastes_can_be_cut_around_their_errors() {
    let mut log = String::from("The build is broken, fix the script.\n```\n");
    for ix in 0..400 {
        log += &if ix == 200 { "error: missing field\r\n".to_owned() } else { format!("step {ix} é ok\r\n") };
    }
    log += "```\n";
    let finding = one(&log, Kind::Paste);
    assert!(finding.says.starts_with("402 pasted lines"), "{}", finding.says);
    let short = press(&log, Kind::Paste, "Keep the start, the end and the errors");
    assert!(short.contains("error: missing field") && short.contains("lines left out]"));
    assert!(short.lines().count() < 60 && !kinds(&short).contains(&Kind::Paste), "{}", short.lines().count());
}

#[test]
fn any_text_is_survived() {
    let odd = [
        "",
        " ",
        "\n\n",
        "```",
        "é",
        "“",
        "\"",
        "修复登录页面的错误",
        "Почини это, пожалуйста",
        "it",
        "It.",
        "- ",
        "1. ",
        "@",
        "/",
        "\\",
        "@/",
        "a.ts:",
        ":3:4",
        "password=",
        "password is ",
        "eyJ",
        "://",
        "x://@",
        "://:@",
        "-----BEGIN ",
        "sk-",
        "İ don't change İ. Change İ",
        "🙂🙂 fix 🙂 it 🙂",
        "\u{feff}Fix it",
        "don't",
        "without changing",
        "add and then also",
        "fix\r\nit\r\n",
        "\t- \t",
        "Token: é1é2é3é4é5",
        "don’t touch the parser. Refactor the parser.",
    ];
    for text in odd {
        for finding in run(text) {
            assert!(text.get(finding.range.clone()).is_some(), "{text:?}");
            for fix in &finding.fixes {
                assert!(fix.apply(text).is_some(), "{text:?}: {fix:?}");
            }
        }
        // A fix from an older draft must not panic on a newer one.
        for finding in run("Set the timeout to 30 in the router. Fix it, etc.") {
            for fix in &finding.fixes {
                let _ = fix.apply(text);
            }
        }
    }
    let long = "Fix the ünit of thé parser and add some tests, don't change the parser. ".repeat(4000);
    let started = std::time::Instant::now();
    run(&long);
    assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
}

#[test]
fn checks_can_be_switched_off_and_kept() {
    let off = Off { off: BTreeSet::from([Kind::Pointer, Kind::ManyJobs]) };
    assert_eq!(Off::parse(&off.text()).unwrap(), off);
    assert_eq!(Off::parse(r#"{"off":["pointer","from-the-future",3]}"#).unwrap().off, BTreeSet::from([Kind::Pointer]));
    assert!(Off::parse("{").is_err());
    let report = check("Fix it", &Around::default(), &off.off);
    assert!(report.findings.iter().all(|finding| finding.kind != Kind::Pointer));
}

#[test]
fn questions_are_judged_as_questions() {
    let asks = |text: &str| check(text, &Around::default(), &BTreeSet::new()).asks;
    assert_eq!(asks("Why is the login slow?"), Asks::Answer);
    assert_eq!(asks("why is the login slow"), Asks::Answer);
    assert_eq!(asks("Should we add a cache?"), Asks::Answer);
    assert_eq!(asks("Can you add a cache?"), Asks::Change);
    assert_eq!(asks("I want you to add a cache to the router"), Asks::Change);
    assert_eq!(asks(""), Asks::Nothing);
}
