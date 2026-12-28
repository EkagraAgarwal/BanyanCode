//! Runs the checks over real repositories on disk.

use banyan_client::change::{FileChange, LineKind};
use banyan_client::git::{Git, Scope};
use banyan_client::read::spots::{Check, Finding, Report, Side, gather, notes, run};
use banyan_client::sample::Sample;

const NOW: f64 = 1_780_000_000_000.0;

type Change<'a> = (&'a str, Option<&'a str>, Option<&'a str>);

/// Commits the first text of each file, puts the second in its place and checks the difference.
fn checked(files: &[Change]) -> Report {
    let dir = tempfile::tempdir().unwrap();
    let git = Git { root: dir.path().to_path_buf() };
    let put = |path: &str, text: Option<&str>| {
        let path = dir.path().join(path);
        let Some(text) = text else { return drop(std::fs::remove_file(path)) };
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    git.write(&["init", "-q", "-b", "main"], None).unwrap();
    put("README.md", Some("# Read me\n"));
    files.iter().for_each(|(path, before, _)| put(path, *before));
    git.write(&["-c", "core.autocrlf=false", "add", "-A"], None).unwrap();
    let who = ["-c", "user.name=a", "-c", "user.email=a@b.c", "-c", "commit.gpgsign=false"];
    git.write(&[&who[..], &["commit", "-q", "-m", "start"]].concat(), None).unwrap();
    files.iter().for_each(|(path, _, after)| put(path, *after));
    let changes = git.changes(Scope::Uncommitted).unwrap();
    run(Some(&git), &changes)
}

fn list(report: &Report) -> Vec<(Check, String)> {
    report.findings.iter().map(|finding| (finding.check, finding.place())).collect()
}

fn one(files: &[Change], check: Check) -> Finding {
    let report = checked(files);
    let found: Vec<&Finding> = report.findings.iter().filter(|finding| finding.check == check).collect();
    assert_eq!(found.len(), 1, "{:#?}", report.findings);
    found[0].clone()
}

fn none(files: &[Change]) {
    let report = checked(files);
    assert!(report.findings.is_empty(), "{:#?}", report.findings);
}

#[test]
fn the_sample_shows_what_an_agent_slipped_in() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let report = run(Some(&git), &git.changes(Scope::Uncommitted).unwrap());
    let expected = [
        (Check::Secrets, "src/mail/config.ts:3"),
        (Check::Guards, "src/auth/session.ts, was line 27"),
        (Check::Tests, "test/auth/legacy-token.test.ts, was line 4"),
        (Check::Tests, "test/auth/session.test.ts, was line 16"),
        (Check::TestsOff, "test/auth/session.test.ts:12"),
        (Check::Swallowed, "src/auth/passkeys.ts:15"),
        (Check::Packages, "package.json:10"),
        (Check::Packages, "package.json:12"),
        (Check::Loosened, "src/auth/passkeys.ts:10"),
        (Check::Debug, "src/auth/session.ts:14"),
        (Check::Todo, "src/auth/passkeys.ts:9"),
    ];
    let expected: Vec<_> = expected.iter().map(|(check, place)| (*check, (*place).to_owned())).collect();
    assert_eq!(list(&report), expected, "{:#?}", report.findings);
    let saw = |ix: usize| report.findings[ix].saw.as_str();
    assert_eq!(saw(0), "This looks like an AWS access key.");
    assert!(saw(1).starts_with("timingSafeEqual, which compares secrets in constant time, is gone"));
    assert!(saw(2).ends_with("src/auth/legacy-token.ts was deleted with it."));
    assert_eq!(saw(3), "The test \"an empty cookie is refused\" was deleted.");
    assert_eq!(saw(7), "A new package: left-pad, any version (\"*\").");
    assert_eq!(report.pieces(), 0);
}

#[test]
fn a_secret_never_leaves_whole() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let report = run(Some(&git), &git.changes(Scope::Uncommitted).unwrap());
    let key = "Z7HARBOR";
    let finding = &report.findings[0];
    assert!(!finding.text.contains(key) && !finding.saw.contains(key));
    assert!(!notes(report.findings.iter()).contains(key));
    let shown = report.excerpt(finding, 4);
    assert!(shown.iter().all(|line| !line.text.contains(key)));
    assert!(shown.iter().any(|line| line.here && line.hidden && line.text.contains("AKIA•")));
}

#[test]
fn an_excerpt_has_the_line_and_what_stands_around_it() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let report = run(Some(&git), &git.changes(Scope::Uncommitted).unwrap());
    for finding in &report.findings {
        let shown = report.excerpt(finding, 4);
        assert_eq!(shown.iter().filter(|line| line.here).count(), 1, "{finding:?}");
        assert!(shown.len() <= 9 && shown.len() >= 5, "{finding:?} {}", shown.len());
        for pair in shown.windows(2) {
            if let (Some(a), Some(b)) = (pair[0].new, pair[1].new) {
                assert_eq!(a + 1, b);
            }
        }
    }
    let guard = report.findings.iter().find(|finding| finding.check == Check::Guards).unwrap();
    assert_eq!(guard.side, Side::Old);
    assert!(report.excerpt(guard, 4).iter().any(|line| line.kind == LineKind::Added));
    assert!(guard.near.is_some());
}

#[test]
fn a_finding_keeps_its_key_when_its_line_moves() {
    let find = |after: &str| one(&[("src/a.ts", Some("a();\n"), Some(after))], Check::Debug);
    let (first, moved) = (find("a();\nconsole.log(b);\n"), find("c();\nd();\na();\nconsole.log(b);\n"));
    assert_eq!(first.key, moved.key);
    assert_ne!(first.line, moved.line);
    assert_ne!(first.key, find("a();\nconsole.log(c);\n").key);
}

#[test]
fn a_change_that_does_not_match_the_disk_is_read_by_its_lines() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let changes = git.changes(Scope::Uncommitted).unwrap();
    std::fs::write(sample.repo().join("src/auth/session.ts"), "nothing like it\n").unwrap();
    let report = run(Some(&git), &changes);
    assert_eq!(report.pieces(), 1);
    assert_eq!(report.count(Check::Guards), 1);
    assert_eq!(report.count(Check::Debug), 1);
    // The demo's session has no files on disk at all.
    let diffs: Vec<FileChange> = banyan_client::demo::seed(NOW).diffs.iter().map(FileChange::from_server).collect();
    let report = run(None, &diffs);
    for finding in &report.findings {
        assert!(report.excerpt(finding, 4).iter().any(|line| line.here) || finding.line.is_none());
    }
    assert!(gather(None, &diffs).iter().all(|source| source.text.is_none()));
}

#[test]
fn clean_changes_say_nothing() {
    none(&[
        (
            "src/a.ts",
            Some("export const a = 1;\n"),
            Some(
                "// console.log is not used here, and any word is fine\nexport const a = \"debugger; as any\";\nexport const many = list.any((b) => b);\n",
            ),
        ),
        (
            "test/a.test.ts",
            Some("test(\"a\", () => {\n  expect(1).toBe(1);\n});\n"),
            Some("test(\"a\", () => {\n  console.log(1);\n  expect(1 as any).toBe(1);\n});\n"),
        ),
        ("scripts/run.ts", None, Some("console.log(\"done\");\n")),
        ("src/main.rs", None, Some("fn main() {\n    println!(\"hello\");\n}\n")),
        ("README.md", Some("# Read me\n"), Some("# Read me\n\nTODO lists and chmod 777 are bad.\n=======\n")),
        ("src/b.py", None, Some("\"\"\"Uses print() a lot.\"\"\"\n\ntry:\n    a()\nexcept KeyError:\n    pass\n")),
    ]);
}

#[test]
fn lines_that_only_moved_are_not_new() {
    let body = "export function a() {\n  console.log(\"a\");\n  // TODO: b\n  return c as any;\n}\n";
    none(&[("src/a.ts", Some(body), Some("export {};\n")), ("src/b.ts", None, Some(body))]);
    none(&[("src/a.ts", Some("  let a: any = 1;\n"), Some("    const a: any = 2;\n"))]);
    none(&[("src/a.ts", Some("try { a(); } catch (e) {}\n"), Some("try { b(); } catch (e) {}\n"))]);
}

#[test]
fn tests_deleted_renamed_and_moved() {
    let test = |name: &str| format!("test(\"{name}\", () => {{\n  expect(1).toBe(1);\n}});\n");
    let (one_test, other) = (test("one"), test("two"));
    let both = format!("{one_test}{other}");
    let lost = one(&[("a.test.ts", Some(&both), Some(&one_test))], Check::Tests);
    assert_eq!((lost.saw.as_str(), lost.line), ("The test \"two\" was deleted.", Some(4)));
    none(&[("a.test.ts", Some(&one_test), Some(&other))]);
    none(&[("a.test.ts", Some(&both), Some(&one_test)), ("b.test.ts", None, Some(&other))]);
    none(&[("a.test.ts", Some(&one_test), None), ("spec/b.ts", None, Some(&one_test))]);
    let file = one(&[("tests/a.rs", Some("#[test]\nfn a() {\n    assert!(true);\n}\n"), None)], Check::Tests);
    assert_eq!(file.saw, "This test file was deleted, with 1 test in it.");
    let inline =
        "fn a() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn works() {\n        assert!(true);\n    }\n}\n";
    assert_eq!(one(&[("src/a.rs", Some(inline), Some("fn a() {}\n"))], Check::Tests).line, Some(5));
}

#[test]
fn tests_switched_off() {
    let off = |path: &str, before: &str, after: &str| {
        one(&[(path, Some(before), Some(after))], Check::TestsOff).line.unwrap()
    };
    let rust = "#[test]\nfn a() {\n    assert!(true);\n}\n";
    assert_eq!(off("tests/a.rs", rust, &rust.replace("#[test]\n", "#[test]\n#[ignore]\n")), 2);
    let python = "def test_a():\n    assert True\n";
    assert_eq!(off("test_a.py", python, &format!("@pytest.mark.skip(reason=\"slow\")\n{python}")), 1);
    let go = "func TestA(t *testing.T) {\n\tt.Fatal(1)\n}\n";
    assert_eq!(off("a_test.go", go, &go.replace("{\n", "{\n\tt.Skip(\"later\")\n")), 2);
    let ts = "describe(\"a\", () => {\n  it(\"b\", () => expect(1).toBe(1));\n});\n";
    assert_eq!(off("a.test.ts", ts, &ts.replace("it(", "it.only(")), 2);
    assert_eq!(off("a.test.ts", ts, &ts.replace("it(", "xit(")), 2);
    none(&[
        ("a.test.ts", Some(ts), Some(&ts.replace("it(", "it.skipIf(slow)("))),
        ("test_a.py", Some(python), Some(&format!("@pytest.mark.skipif(slow, reason=\"b\")\n{python}"))),
        ("a_test.go", Some(go), Some(&go.replace("{\n", "{\n\tif testing.Short() {\n\t\tt.Skip()\n\t}\n"))),
        ("src/page.ts", Some("a();\n"), Some("a();\nquery.skip(2);\nresults.only(3);\n")),
    ]);
}

#[test]
fn assertions_removed_while_the_test_stays() {
    let before = "test(\"a\", () => {\n  const b = run();\n  expect(b.one).toBe(1);\n  expect(b.two).toBe(2);\n});\n";
    let less =
        one(&[("a.test.ts", Some(before), Some(&before.replace("  expect(b.two).toBe(2);\n", "")))], Check::Asserts);
    assert_eq!((less.saw.as_str(), less.line), ("The test \"a\" has 1 of its 2 assertions left.", Some(4)));
    let empty = "def test_a():\n    assert run()\n";
    let bare = one(&[("test_a.py", Some(empty), Some("def test_a():\n    run()\n"))], Check::Asserts);
    assert_eq!(bare.saw, "The test \"test_a\" no longer asserts anything.");
    none(&[("a.test.ts", Some(before), Some(&before.replace("toBe(2)", "toEqual(2)")))]);
}

#[test]
fn errors_hidden() {
    let ts = "try {\n  a();\n} catch (error) {\n  report(error);\n}\n";
    let emptied = one(&[("src/a.ts", Some(ts), Some(&ts.replace("  report(error);\n", "")))], Check::Swallowed);
    assert_eq!(emptied.line, Some(3));
    one(&[("src/a.ts", Some("a();\n"), Some("await a().catch(() => {});\n"))], Check::Swallowed);
    one(&[("src/a.py", Some("a()\n"), Some("try:\n    a()\nexcept:\n    pass\n"))], Check::Swallowed);
    one(
        &[("src/a.rs", Some("fn a() {}\n"), Some("fn a() {\n    let _ = std::fs::write(\"a\", \"b\");\n}\n"))],
        Check::Swallowed,
    );
    let chain = "fn a() {\n    let b = std::fs::read_to_string(\"a\")\n        .map(|b| b.len())\n        .unwrap_or_default();\n}\n";
    assert_eq!(one(&[("src/a.rs", None, Some(chain))], Check::Swallowed).line, Some(4));
    none(&[
        (
            "src/a.rs",
            None,
            Some(
                "fn a(b: Option<u8>) {\n    let _ = b;\n    let _ = writeln!(c, \"d\");\n    b.unwrap_or_default();\n}\n",
            ),
        ),
        ("src/a.ts", Some(ts), Some(&ts.replace("a();", "b();"))),
        ("src/b.ts", None, Some("a().catch((error) => report(error));\n")),
    ]);
}

#[test]
fn checks_loosened() {
    let found = |path: &str, line: &str| one(&[(path, None, Some(&format!("a();\n{line}\n")))], Check::Loosened).saw;
    found("src/a.ts", "const b = c as any;");
    found("src/a.ts", "// @ts-ignore");
    found("src/a.ts", "function d(e: any[]) {}");
    found("src/a.js", "/* eslint-disable no-console */");
    found("src/a.py", "b()  # type: ignore[attr-defined]");
    found("src/a.py", "import c  # noqa: F401");
    assert_eq!(
        found("src/a.rs", "#[allow(clippy::unwrap_used)]"),
        "The warning clippy::unwrap_used is switched off here."
    );
    found(".github/workflows/ci.yml", "      run: bun test || true");
    found("tsconfig.json", "  \"strict\": false,");
    none(&[
        (
            "src/a.ts",
            None,
            Some("const any = 1;\nb.any(c);\nconst d = { any: 2 };\nconst e = \"as any\";\n// as any\n"),
        ),
        ("src/a.rs", None, Some("// #[allow(dead_code)] was here\n#[derive(Debug)]\nstruct A;\n")),
    ]);
}

#[test]
fn new_packages() {
    let cargo = "[package]\nname = \"a\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\n";
    let after = format!("{cargo}rand = \"*\"\nmine = {{ path = \"../mine\" }}\n");
    let found = one(&[("Cargo.toml", Some(cargo), Some(&after))], Check::Packages);
    assert_eq!((found.saw.as_str(), found.line), ("A new package: rand, any version (\"*\").", Some(7)));
    let wider = one(&[("Cargo.toml", Some(cargo), Some(&cargo.replace("\"1\"", "\"*\"")))], Check::Packages);
    assert_eq!(wider.saw, "serde went from version 1 to any version (\"*\").");
    one(&[("requirements.txt", Some("flask==3.0\n"), Some("flask==3.0\nrequests\n"))], Check::Packages);
    one(&[("go.mod", Some("module a.b/c\n"), Some("module a.b/c\nrequire x.y/z v1.2.0\n"))], Check::Packages);
    none(&[
        ("Cargo.toml", Some(cargo), Some(&cargo.replace("\"1\"", "\"1.2\"").replace("0.1.0", "0.2.0"))),
        (
            "package.json",
            Some("{\n  \"scripts\": {\n    \"dev\": \"a\"\n  }\n}\n"),
            Some("{\n  \"scripts\": {\n    \"dev\": \"a\",\n    \"build\": \"latest\"\n  }\n}\n"),
        ),
    ]);
}

#[test]
fn protection_removed() {
    let router = "import { requireAuth } from \"./auth\";\napp.use(\"/a\", requireAuth, a);\napp.use(\"/b\", b);\n";
    let lost = one(&[("src/a.ts", Some(router), Some("app.use(\"/a\", a);\napp.use(\"/b\", b);\n"))], Check::Guards);
    assert_eq!((lost.line, lost.side), (Some(2), Side::Old));
    let cookie = "set(`a=${b}; HttpOnly; Path=/`);\n";
    one(&[("src/a.ts", Some(cookie), Some("set(`a=${b}; Path=/`);\n"))], Check::Guards);
    none(&[("src/a.ts", Some(router), Some(&router.replace("\"/a\", requireAuth, a", "\"/a\",   requireAuth,   a")))]);
    none(&[("src/a.ts", Some(router), Some(&router.replace("requireAuth", "requireSession")))]);
    none(&[("src/a.ts", Some(router), Some("app.use(\"/b\", b);\n")), ("src/c.ts", None, Some(router))]);
}

#[test]
fn access_widened() {
    let found = |path: &str, line: &str| one(&[(path, None, Some(&format!("{line}\n")))], Check::Access);
    found("deploy.sh", "chmod -R 777 /srv/app");
    found("src/a.py", "app.run(host=\"0.0.0.0\")");
    found("src/a.ts", "c.header(\"Access-Control-Allow-Origin\", \"*\");");
    found("src/a.ts", "app.use(cors());");
    found("src/a.ts", "const agent = new Agent({ rejectUnauthorized: false });");
    none(&[
        ("deploy.sh", None, Some("chmod 755 run.sh\n# never chmod 777\necho 10.0.0.0.0\n")),
        (
            "src/a.ts",
            None,
            Some("app.use(cors({ origin: \"https://a.b\" }));\nconst port = 777;\nconst all = \"*\";\n"),
        ),
    ]);
}

#[test]
fn files_nobody_reads() {
    let long: String = (0..1600).map(|n| format!("row {n}\n")).collect();
    let report = checked(&[
        ("data/rows.txt", None, Some(&long)),
        ("node_modules/a/index.js", None, Some("console.log(1);\n")),
        ("node_modules/b/index.js", None, Some("debugger;\n")),
        ("run.log", None, Some("a\n")),
        (".env", None, Some("PORT=1\n")),
        (".env.example", None, Some("PORT=1\n")),
        ("bun.lock", None, Some(&long)),
        ("src/api.ts", None, Some("// Code generated by a tool. DO NOT EDIT.\nconst a: any = 1;\n")),
    ]);
    assert!(report.findings.iter().all(|finding| finding.check == Check::Bulk), "{:#?}", report.findings);
    let paths: Vec<&str> = report.findings.iter().map(|finding| finding.path.as_str()).collect();
    assert_eq!(paths, [".env", "data/rows.txt", "node_modules/a/index.js", "run.log", "src/api.ts"]);
    assert!(report.findings[2].saw.starts_with("2 files in node_modules/"));
}

#[test]
fn conflict_markers() {
    let text = "a\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> main\n";
    let found = one(&[("src/a.txt", Some("a\nb\n"), Some(text))], Check::Conflicts);
    assert_eq!((found.line, found.saw.as_str()), (Some(2), "A merge conflict is still open here, down to line 6."));
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.merging()).unwrap();
    let report = run(Some(&git), &git.changes(Scope::Uncommitted).unwrap());
    assert!(report.count(Check::Conflicts) >= 2, "{:#?}", report.findings);
}

#[test]
fn work_left_open() {
    let found = |path: &str, line: &str| one(&[(path, None, Some(&format!("{line}\n")))], Check::Todo);
    found("src/a.ts", "// FIXME: later");
    found("src/a.rs", "fn a() { todo!() }");
    found("src/a.ts", "throw new Error(\"Not implemented yet\");");
    none(&[("src/a.ts", None, Some("const TODO = \"TODO\";\nconst todos = [];\n"))]);
}
