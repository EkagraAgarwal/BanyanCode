//! Picking pieces for a prompt, and finding them in it again.

use banyan_client::demo;
use banyan_client::model::{Message, MessageBody, MessageTime, ShellOutput};
use banyan_client::prompts::context::*;
use banyan_client::prompts::joined;

fn file(path: &str, a: usize, b: usize) -> Source {
    Source::File { path: path.into(), span: Span::new(a, b) }
}

fn owned(lines: &[&str]) -> Vec<String> {
    lines.iter().map(ToString::to_string).collect()
}

#[test]
fn captions_read_back() {
    let part = |part| Source::output("bun test", part);
    for source in [
        file("src/a.ts", 12, 40),
        file("a b, c.rs", 3, 3),
        Source::file("x.py", Span::new(1, 9), 9),
        Source::Changes { path: r"C:\x\y: z.ts".into() },
        part(Part::All),
        part(Part::Errors),
        part(Part::Lines(Span::new(2, 5))),
    ] {
        assert_eq!(Source::parse(&source.caption()), Some(source.clone()), "{}", source.caption());
    }
    assert_eq!(file("src/auth/session.ts", 40, 12).caption(), "From src/auth/session.ts, lines 12 to 40:");
    for prose in ["From my terminal:", "From here, I mean:", "From a, lines 5 to 2:", "From a, lines 0 to 2:", "", ":"]
    {
        assert_eq!(Source::parse(prose), None, "{prose}");
    }
}

#[test]
fn commands_become_one_safe_line() {
    let source = Source::output("\n echo `date`\nrm x", Part::All);
    assert_eq!(source.caption(), "Output of `echo 'date'`:");
    let long = Source::output(&"é".repeat(300), Part::All);
    assert_eq!(Source::parse(&long.caption()), Some(long));
}

#[test]
fn a_fence_outlasts_what_is_inside() {
    let body = "text\n````md\n```ts\nx\n```\n````";
    assert_eq!(fence(body), "`````");
    let draft = joined("Look at this.", &file("README.md", 1, 6).block(body));
    let found = find(&draft);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].body, body);
    assert!(found[0].text.contains("`````markdown\n"));
}

#[test]
fn finds_only_its_own_blocks() {
    let own = file("a.rs", 2, 3).block("one\ntwo");
    let quoted = format!("Mine:\n`````\n{own}\n`````\n\nFrom my terminal:\n```\nx\n```");
    assert_eq!(find(&quoted), Vec::new());
    let draft = format!("{quoted}\n\n{own}\n\nPlease fix it.");
    let found = find(&draft);
    assert_eq!(found.len(), 1);
    assert_eq!(&draft[found[0].at..][..own.len()], own);
    assert_eq!(find("```\nnever closed\nFrom a.rs, line 1:\n"), Vec::new());
}

#[test]
fn removing_leaves_the_rest_alone() {
    let (a, b) = (file("a.rs", 1, 1).block("a"), Source::Changes { path: "b.rs".into() }.block("@@ -1 +1 @@\n-x\n+y"));
    let mut draft = "  Über alles, \n\n\nkeep me".to_owned();
    let before = draft.clone();
    draft = joined(&draft, &a);
    draft = joined(&draft, &b);
    draft = joined(&draft, "The end.  ");
    let pieces = find(&draft);
    assert_eq!(pieces.len(), 2);
    let less = without(&draft, &pieces[0]).unwrap();
    assert_eq!(less, format!("{before}\n\n{b}\n\nThe end."));
    let less = without(&less, &pieces[1]).unwrap();
    assert_eq!(less, format!("{before}\n\nThe end."));
    assert_eq!(without(&less, &pieces[1]), None);
    assert_eq!(without(&joined("x", &a), &pieces[0]).unwrap(), "x");
    assert_eq!(without(&a, &pieces[0]).unwrap(), "");
}

#[test]
fn of_two_equal_blocks_the_right_one_goes() {
    let a = file("a.rs", 1, 1).block("a");
    let draft = format!("one\n\n{a}\n\ntwo\n\n{a}");
    let pieces = find(&draft);
    assert_eq!(without(&draft, &pieces[1]).unwrap(), format!("one\n\n{a}\n\ntwo"));
    assert_eq!(without(&draft, &pieces[0]).unwrap(), format!("one\n\ntwo\n\n{a}"));
}

#[test]
fn an_empty_body_survives() {
    let block = file("a.rs", 4, 4).block("");
    let found = find(&block);
    assert_eq!((found[0].body.as_str(), found[0].text.as_str()), ("", block.as_str()));
}

#[test]
fn notices_moved_changed_and_missing_lines() {
    let now = owned(&["use a;", "", "fn first() {", "    one();", "}", "", "fn second() {", "    two();", "}"]);
    let check = |a, b, body: &str| against_file(&file("x.rs", a, b), body, &now);
    assert_eq!(check(3, 5, "fn first() {\n    one();\n}"), Fresh::Same);
    assert_eq!(
        check(5, 7, "fn second() {\n    two();\n}"),
        Fresh::Moved(file("x.rs", 7, 9), "fn second() {\n    two();\n}".into())
    );
    let Fresh::Changed(source, body) = check(5, 6, "fn first() {\n    zero();\n    one();") else { panic!() };
    assert_eq!((source, body.as_str()), (file("x.rs", 3, 4), "fn first() {\n    one();"));
    let Fresh::Changed(source, _) = check(8, 12, "gone entirely") else { panic!() };
    assert_eq!(source, file("x.rs", 8, 9));
    assert_eq!(check(40, 41, "gone entirely"), Fresh::Gone);
    assert_eq!(against_file(&file("x.rs", 1, 1), "a", &[]), Fresh::Gone);
}

#[test]
fn a_whole_file_stays_whole() {
    let source = Source::file("a.txt", Span::new(1, 2), 2);
    let now = owned(&["a", "b", "c"]);
    assert_eq!(against_file(&source, "a\nb\nc", &now), Fresh::Same);
    let fresh = Fresh::Changed(Source::WholeFile { path: "a.txt".into(), lines: 3 }, "a\nb\nc".into());
    assert_eq!(against_file(&source, "a\nb", &now), fresh);
}

#[test]
fn a_blanked_piece_is_not_stale() {
    let now = lines("port = 1\npassword = \"hunter22\"\nend");
    let text = Span::new(1, 2).of(&now).join("\n");
    assert_eq!(against_file(&file("c.toml", 1, 2), &blank(&text), &now), Fresh::Same);
}

#[test]
fn equal_lines_without_end_do_not_hang() {
    let now = vec!["x".to_owned(); 200_000];
    let old = format!("{}\nnot there", vec!["x"; 60_000].join("\n"));
    let started = std::time::Instant::now();
    assert!(matches!(against_file(&file("a", 500, 60_500), &old, &now), Fresh::Changed(..)));
    assert!(started.elapsed().as_secs() < 5);
}

#[test]
fn reads_hunks_and_refreshes_them() {
    let seed = demo::seed(0.0);
    let patch = &seed.diffs.iter().find(|diff| diff.file.ends_with("schema.prisma")).unwrap().patch;
    let now = hunks(patch);
    assert_eq!(now.len(), 2);
    assert_eq!((now[0].added, now[0].removed, now[0].span), (2, 1, Span::new(38, 45)));
    assert_eq!(now[1].first(), "+model PasskeyCredential {");
    let source = Source::Changes { path: "src/db/schema.prisma".into() };
    let body = chosen(now.iter().take(1));
    assert_eq!(hunks(&body), now[..1]);
    assert_eq!(against_changes(&source, &body, &now), Fresh::Same);
    let edited = body.replace("passkeys", "keys");
    assert_eq!(against_changes(&source, &edited, &now), Fresh::Changed(source.clone(), body));
    assert_eq!(against_changes(&source, &edited, &[]), Fresh::Gone);
    let odd = hunks("--- a\r\n+++ b\r\n@@ -1 +1 @@\r\n--- sql comment\r\n+++ x\r\n\\ No newline at end of file\r\n");
    assert_eq!((odd[0].added, odd[0].removed, odd[0].lines.len()), (1, 1, 3));
    assert_eq!(hunks("Binary files differ"), Vec::new());
}

#[test]
fn picks_out_errors_and_what_is_around() {
    let text = "\u{1b}[31ma\u{1b}[0m\nb\nTypeError: x is not a function\nc\nd\ne\nf\n0 failed, no errors\ng\nh\ntests failed\n";
    let lines = clean(text);
    assert_eq!(lines[0], "a");
    let spans = error_lines(&lines, 1);
    assert_eq!(spans, [Span::new(2, 4), Span::new(10, 11)]);
    assert_eq!(
        gather(&lines, &spans),
        "[1 line left out]\nb\nTypeError: x is not a function\nc\n[5 lines left out]\nh\ntests failed"
    );
    assert_eq!(error_lines(&clean("no errors\nwithout failures\nran 0 failed"), 2), Vec::new());
    assert_eq!(clean("10%\r50%\rdone\r\nnext"), ["done", "next"]);
}

#[test]
fn reads_output_from_a_transcript() {
    let seed = demo::seed(0.0);
    let messages = &seed.messages.iter().find(|(id, _)| *id == seed.active).unwrap().1;
    let found = outputs(messages);
    assert!(found.iter().any(|output| output.command == "bun test src/auth/session.test.ts" && !output.failed));
    let shell = Message {
        id: "m".into(),
        time: MessageTime::default(),
        body: MessageBody::Shell {
            command: "false".into(),
            status: "done".into(),
            exit: Some(1.0),
            output: Some(ShellOutput { output: "no".into(), truncated: false }),
            shell: String::new(),
        },
    };
    let mut messages = messages.clone();
    messages.push(shell);
    let found = outputs(&messages);
    assert_eq!((found[0].command.as_str(), found[0].failed), ("false", true));
    assert!(!touched(&messages, r"C:\work\harbor", 20).is_empty());
    assert!(touched(&messages, r"C:\work\harbor", 20).iter().all(|path| !path.contains(':')));
}

#[test]
fn spots_secrets_and_blanks_only_them() {
    let cases = [
        ("API_KEY=abcdefgh", "API_KEY=[blanked]"),
        ("  password: \"hunter2\",", "  password: \"[blanked]\","),
        ("+const dbPassword = 'correct-horse';", "+const dbPassword = '[blanked]';"),
        ("url = postgres://bob:s3cret@db/x", "url = postgres://bob:[blanked]@db/x"),
        ("\"client_secret\": \"a1b2c3d4e5\"", "\"client_secret\": \"[blanked]\""),
        ("Authorization: Bearer abc123def456ghi789", "Authorization: Bearer [blanked]"),
        ("key ghp_abcdefghij0123456789ab here", "key [blanked] here"),
        ("AKIAIOSFODNN7EXAMPLE", "[blanked]"),
        ("über token = \"ß1234567\"", "über token = \"[blanked]\""),
    ];
    for (line, wanted) in cases {
        assert_eq!(blank(line), wanted);
        assert_eq!(secrets(line).len(), 1, "{line}");
        assert_eq!(blank(wanted), wanted, "blanking twice changes nothing");
    }
}

#[test]
fn ordinary_code_is_no_secret() {
    for line in [
        "function login(email: string, password: string) {",
        "const token = await createToken(user.id);",
        "apiKey: process.env.MAIL_API_KEY,",
        "password: ${DB_PASSWORD}",
        "<input type=\"password\" placeholder=\"Your password\" />",
        "let secret = String::new();",
        "token: Option<String>,",
        "throw new Error(\"token_expired: sign in again\")",
        "https://example.com/a:b@c",
        "const TOKENS = 12;",
        "export function resetPassword() {",
        "tokens: tokens(284_000.0, 9_600.0)",
        "password",
    ] {
        assert_eq!(secrets(line), Vec::new(), "{line}");
    }
    for path in ["src/auth/session.ts", "src/http/middleware.ts"] {
        assert_eq!(secrets(sample(path).unwrap()), Vec::new());
    }
    assert_eq!(secrets(sample("src/lib/config.ts").unwrap()).len(), 2);
}

#[test]
fn a_private_key_is_blanked_whole() {
    let text = "a\n+-----BEGIN RSA PRIVATE KEY-----\n+MIIEabc\n+QUJD\n+-----END RSA PRIVATE KEY-----\nb";
    let wanted = "a\n+-----BEGIN RSA PRIVATE KEY-----\n+[blanked]\n+[blanked]\n+-----END RSA PRIVATE KEY-----\nb";
    assert_eq!(blank(text), wanted);
    assert_eq!(blank("Bearer é🦀\nsecret: 'é"), "Bearer é🦀\nsecret: 'é");
}

#[test]
fn a_query_can_name_lines() {
    let ask = |text| {
        let (path, span) = query(text);
        (path.to_owned(), span)
    };
    assert_eq!(ask(" session.ts:12-40 "), ("session.ts".into(), Some(Span::new(12, 40))));
    assert_eq!(ask("a.rs:7:3"), ("a.rs".into(), Some(Span::new(7, 7))));
    assert_eq!(ask("a.rs:7"), ("a.rs".into(), Some(Span::new(7, 7))));
    assert_eq!(ask(r"C:\a.rs"), (r"C:\a.rs".into(), None));
    assert_eq!(ask("a:0"), ("a:0".into(), None));
}

#[test]
fn search_prefers_names() {
    let paths = ["session/readme.md", "src/auth/session.ts", "test/auth/session.spec.ts", "src/x.ts"];
    let found = search(paths.into_iter(), "Session", 9);
    assert_eq!(found, ["src/auth/session.ts", "test/auth/session.spec.ts", "session/readme.md"]);
    assert_eq!(search(paths.into_iter(), "auth spec", 9), ["test/auth/session.spec.ts"]);
}

#[test]
fn samples_fit_the_demo() {
    let seed = demo::seed(0.0);
    for path in SAMPLED {
        assert!(sample(path).is_some() && seed.files.iter().any(|file| file.path == path), "{path}");
    }
    let session = lines(sample("src/auth/session.ts").unwrap());
    let diff = seed.diffs.iter().find(|diff| diff.file == "src/auth/session.ts").unwrap();
    let hunk = &hunks(&diff.patch)[0];
    let new: Vec<String> =
        hunk.lines.iter().filter(|line| !line.starts_with('-')).map(|line| line[1..].to_owned()).collect();
    assert_eq!(Span::new(hunk.span.first, hunk.span.last).of(&session), new);
    assert_eq!(share(100, 200_000.0).as_deref(), Some("less than 1%"));
    assert_eq!(share(24_000, 200_000.0).as_deref(), Some("about 12%"));
    assert_eq!(share(1, 0.0), None);
}

#[test]
fn languages_come_from_the_name() {
    let names = ["a/b.rs", "Dockerfile", ".env.local", "x", "a.tsx", r"c:\d\e.PY", "a.b c"];
    assert_eq!(names.map(language), ["rust", "dockerfile", "dotenv", "text", "tsx", "python", "text"]);
}
