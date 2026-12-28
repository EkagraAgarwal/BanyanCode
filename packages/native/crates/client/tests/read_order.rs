//! Orders real changes in real repositories.

use std::path::Path;
use std::process::Command;

use banyan_client::git::{Git, Scope};
use banyan_client::read::order::{Entry, Guide, Kind, Limits, Signal, Step, guide, sides, stamp};
use banyan_client::sample::Sample;

const NOW: f64 = 1_780_000_000_000.0;

fn entry<'a>(guide: &'a Guide, path: &str) -> &'a Entry {
    guide.files.iter().find(|file| file.path == path).unwrap_or_else(|| panic!("{path} is missing"))
}

fn at(guide: &Guide, path: &str) -> usize {
    guide.files.iter().position(|file| file.path == path).unwrap_or_else(|| panic!("{path} is missing"))
}

fn why(entry: &Entry, signal: Signal) -> (u32, &str) {
    entry.parts.iter().find(|part| part.signal == signal).map(|part| (part.points, part.why.as_str())).unwrap()
}

/// A repository with one commit and changes on top. An empty text removes the file.
fn repository(before: &[(&str, &str)], after: &[(&str, &str)]) -> (tempfile::TempDir, Git) {
    let dir = tempfile::tempdir().unwrap();
    let put = |files: &[(&str, &str)]| {
        for (path, text) in files {
            let path = dir.path().join(path);
            if text.is_empty() {
                std::fs::remove_file(path).unwrap();
                continue;
            }
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    };
    let git = |args: &[&str]| run(dir.path(), args);
    git(&["init", "-q", "-b", "main"]);
    put(before);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "start"]);
    put(after);
    let git = Git::open(dir.path()).unwrap();
    (dir, git)
}

fn run(dir: &Path, args: &[&str]) {
    let done = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(["-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(done.success(), "{args:?}");
}

fn read(git: &Git) -> Guide {
    guide(git, &git.changes(Scope::Uncommitted).unwrap(), Limits::default()).unwrap()
}

/// What must hold for every guide: nothing lost, sums right, and no file after one that uses it.
fn check(guide: &Guide, changes: usize) {
    assert_eq!(guide.files.len(), changes);
    assert_eq!(guide.steps.iter().map(|(_, range)| range.len()).sum::<usize>(), changes);
    for file in &guide.files {
        assert_eq!(file.score, file.parts.iter().map(|part| part.points).sum::<u32>());
        assert!(file.parts.iter().all(|part| part.points <= part.signal.most()), "{file:?}");
        assert!(!file.reasons.is_empty(), "{}", file.path);
        for used in &file.needs {
            let used = entry(guide, used);
            if !used.needs.contains(&file.path) {
                assert!(at(guide, &used.path) < at(guide, &file.path), "{} before {}", file.path, used.path);
            }
        }
    }
}

#[test]
fn the_sample_starts_with_the_session() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let guide = read(&git);
    for (step, range) in &guide.steps {
        println!("== {}", step.name());
        for file in &guide.files[range.clone()] {
            println!("{:3} {} {:?}\n      {}", file.score, file.path, file.kind, file.reasons.join(" | "));
            for part in &file.parts {
                println!("        {:?} {} {}", part.signal, part.points, part.why);
            }
        }
    }
    check(&guide, 13);
    let session = &guide.files[0];
    assert_eq!((session.path.as_str(), session.step), ("src/auth/session.ts", Step::Start));
    assert_eq!(why(session, Signal::Uses).1, "3 files use this, and 1 of them did not change");
    assert!(why(session, Signal::Topics).1.contains("sessions"));
    assert!(why(session, Signal::Names).1.starts_with("changes how createSession is declared"));
    assert_eq!(why(session, Signal::Tests), (0, "session.test.ts changed with it"));
    let middleware = session.users.iter().find(|user| user.path == "src/http/middleware.ts").unwrap();
    assert_eq!((middleware.changed, middleware.names.as_slice()), (false, ["readSession".to_owned()].as_slice()));
    assert_eq!(entry(&guide, "src/auth/password-login.ts").step, Step::Depends);
    assert_eq!(entry(&guide, "src/mail/config.ts").step, Step::New);
    assert_eq!(entry(&guide, "docs/passkeys.md").step, Step::Quick);
    assert_eq!(entry(&guide, "docs/passkeys.md").reasons[0], "only text");
}

#[test]
fn a_branch_and_an_empty_change_work_too() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let changes = git.changes(Scope::Branch).unwrap();
    check(&guide(&git, &changes, Limits::default()).unwrap(), changes.len());
    assert!(guide(&git, &[], Limits::default()).unwrap().files.is_empty());
}

#[test]
fn both_sides_come_back_from_the_diff() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    for change in git.changes(Scope::Uncommitted).unwrap() {
        let (old, new) = sides(&git, &change);
        let before = git.file(Some("HEAD"), &change.path).ok();
        assert_eq!(old.as_deref().map(str::trim_end), before.as_deref().map(str::trim_end), "{}", change.path);
        assert_eq!(new, git.file(None, &change.path).ok(), "{}", change.path);
    }
}

#[test]
fn a_diff_that_does_not_match_the_disk_makes_no_claims() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let mut changes = git.changes(Scope::Uncommitted).unwrap();
    let change = changes.iter_mut().find(|file| file.path == "src/mail/mailer.ts").unwrap();
    let before = stamp(change);
    change.hunks[0].lines[0].text.push_str(" // other");
    assert_ne!(stamp(change), before);
    assert_eq!(sides(&git, change), (None, None));
    let guide = guide(&git, &changes, Limits::default()).unwrap();
    assert!(why(entry(&guide, "src/mail/mailer.ts"), Signal::Names).1.contains("no longer matches"));
}

#[test]
fn says_when_something_taken_away_is_still_used() {
    let (_dir, git) = repository(
        &[
            ("package.json", "{ \"name\": \"root\" }\n"),
            ("packages/core/package.json", "{ \"name\": \"@x/core\" }\n"),
            ("packages/core/src/money.ts", "export const euro = 1;\nexport const cent = 2;\nexport const last = 3;\n"),
            ("packages/core/src/gone.ts", "export const gone = 1;\n"),
            ("packages/core/src/moved.ts", "export const a = 1;\nexport const b = 1;\nexport const c = 1;\n"),
            (
                "packages/web/src/page.tsx",
                "import { cent } from \"@x/core/money\";\nimport { gone } from \"@x/core/gone\";\n",
            ),
            (
                "packages/web/src/lib/list.ts",
                "import { a } from \"../../../core/src/moved.js\";\nimport p from \"@/page\";\n",
            ),
        ],
        &[
            ("packages/core/src/money.ts", "export const euro = 1;\nexport const last = 3;\n"),
            ("packages/core/src/gone.ts", ""),
            ("packages/core/src/moved.ts", ""),
            ("packages/core/src/new/moved.ts", "export const a = 1;\nexport const b = 1;\nexport const c = 1;\n"),
            (
                "packages/web/src/page.tsx",
                "import { cent } from \"@x/core/money\";\nimport { gone } from \"@x/core/gone\";\nexport default cent;\n",
            ),
        ],
    );
    let guide = read(&git);
    check(&guide, 4);
    let names = |path: &str| why(entry(&guide, path), Signal::Names);
    assert_eq!(names("packages/core/src/money.ts"), (20, "removes cent, but 1 file still name it"));
    assert_eq!(names("packages/core/src/gone.ts"), (20, "deleted, but page.tsx still imports it"));
    assert_eq!(names("packages/core/src/new/moved.ts"), (20, "moved, but list.ts still imports the old path"));
    assert_eq!(why(entry(&guide, "packages/web/src/page.tsx"), Signal::Uses).1, "list.ts uses this and did not change");
}

#[test]
fn follows_rust_across_crates_and_modules() {
    let (_dir, git) = repository(
        &[
            ("Cargo.toml", "[workspace]\n"),
            ("core/Cargo.toml", "[package]\nname = \"my-core\"\n"),
            ("core/src/lib.rs", "pub mod git;\npub mod view;\n"),
            (
                "core/src/git/mod.rs",
                "mod run;\npub fn open() -> u32 {\n    let a = 1;\n    let b = 2;\n    run::go(a + b)\n}\n",
            ),
            ("core/src/git/run.rs", "pub fn go(a: u32) -> u32 {\n    a\n}\n"),
            ("core/src/view.rs", "use crate::git;\npub fn show() { git::open(); }\n"),
            ("app/Cargo.toml", "[package]\nname = \"app\"\n"),
            ("app/src/main.rs", "use my_core::git::open;\nfn main() { open(); }\n"),
        ],
        &[
            ("core/src/git/mod.rs", "mod run;\npub fn open() -> u32 {\n    run::go(3)\n}\n"),
            ("core/src/git/run.rs", "pub fn go(a: u32) -> u32 {\n    a + 1\n}\n"),
        ],
    );
    let guide = read(&git);
    check(&guide, 2);
    let open = entry(&guide, "core/src/git/mod.rs");
    let users: Vec<&str> = open.users.iter().map(|user| user.path.as_str()).collect();
    assert_eq!(users, ["app/src/main.rs", "core/src/view.rs"]);
    assert_eq!(why(open, Signal::Uses).1, "2 files use this, and none of them changed");
    assert_eq!(why(open, Signal::Names).1, "changes the inside of open, 2 files use it");
    assert_eq!(why(open, Signal::Removed).1, "takes 3 lines out of open and adds 1, others use it");
    assert_eq!(why(open, Signal::Tests), (10, "no test file changed with it"));
    assert_eq!(guide.files[0].path, "core/src/git/run.rs", "what open calls is read before it");
    assert_eq!(guide.files[1].reasons.last().unwrap(), "uses run.rs, which changed too");
}

#[test]
fn follows_python_and_go() {
    let (_dir, git) = repository(
        &[
            ("app/__init__.py", "x = 1\n"),
            ("app/pay.py", "def charge(card):\n    check(card)\n    log(card)\n    return 1\n"),
            ("app/web/view.py", "from ..pay import charge\n"),
            ("app/jobs.py", "from app import pay\n"),
            ("tests/test_pay.py", "from app.pay import charge\n"),
            ("go.mod", "module x.dev/m\n"),
            ("store/open.go", "package store\n\nfunc Open() int { return limit() }\n"),
            ("store/limit.go", "package store\n\nfunc limit() int { return 1 }\n"),
            ("cmd/main.go", "package main\n\nimport \"x.dev/m/store\"\n\nfunc main() { store.Open() }\n"),
        ],
        &[
            ("app/pay.py", "def charge(card):\n    return 1\n"),
            ("store/open.go", "package store\n\nfunc Open() int { return limit() + 1 }\n"),
            ("store/limit.go", "package store\n\nfunc limit() int { return 2 }\n"),
        ],
    );
    let guide = read(&git);
    check(&guide, 3);
    let pay = entry(&guide, "app/pay.py");
    assert_eq!(why(pay, Signal::Uses).1, "2 files use this, and none of them changed");
    assert_eq!(why(pay, Signal::Removed).1, "removes 2 lines from charge, which others use");
    let open = entry(&guide, "store/open.go");
    assert_eq!(open.users.iter().map(|user| user.path.as_str()).collect::<Vec<_>>(), ["cmd/main.go"]);
    assert_eq!(open.needs, ["store/limit.go"]);
    assert_eq!(entry(&guide, "store/limit.go").step, open.step);
}

#[test]
fn calm_files_go_last_whatever_their_size() {
    let long = "line\n".repeat(900);
    let (_dir, git) = repository(
        &[
            ("src/a.ts", "// one\nexport const a = 1;\n"),
            ("src/b.ts", "export const b = 1;\n"),
            ("src/c.ts", "import { b } from \"./b\";\nexport function c() {\nreturn b;\n}\n"),
            ("bun.lock", "a\n"),
        ],
        &[
            ("src/a.ts", "// two\nexport const a = 1;\n"),
            ("src/b.ts", "export const b = 2;\n"),
            ("src/c.ts", "import { b } from \"./b\";\nexport function c() {\n  return b;\n}\n"),
            ("bun.lock", &long),
            ("NOTES.md", &long),
        ],
    );
    let guide = read(&git);
    check(&guide, 5);
    assert_eq!(guide.files[0].path, "src/b.ts");
    assert_eq!(guide.steps[0].1, 0..1);
    assert_eq!(entry(&guide, "src/a.ts").reasons, ["only comments changed"]);
    assert_eq!(entry(&guide, "src/c.ts").reasons[0], "only spacing changed");
    assert_eq!((entry(&guide, "bun.lock").kind, entry(&guide, "bun.lock").step), (Kind::Generated, Step::Quick));
}

#[test]
fn files_that_import_each_other_still_end_up_in_order() {
    let (_dir, git) = repository(
        &[("a.ts", "import \"./b\";\n"), ("b.ts", "import \"./a\";\n"), ("c.ts", "import \"./a\";\n")],
        &[
            ("a.ts", "import \"./b\";\nrun();\n"),
            ("b.ts", "import \"./a\";\nrun();\n"),
            ("c.ts", "import \"./a\";\nrun();\n"),
        ],
    );
    let guide = read(&git);
    check(&guide, 3);
    assert_eq!(guide.files[2].path, "c.ts");
}

#[test]
fn a_large_repository_is_read_in_part_and_says_so() {
    let names: Vec<(String, String)> =
        (0..40).map(|ix| (format!("far/{ix}/x.ts"), "import \"../../near/a\";\n".to_owned())).collect();
    let mut before: Vec<(&str, &str)> = names.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect();
    before.extend([("near/a.ts", "export const a = 1;\n"), ("near/b.ts", "import { a } from \"./a\";\n")]);
    let (_dir, git) = repository(&before, &[("near/a.ts", "export const a = 2;\n")]);
    let changes = git.changes(Scope::Uncommitted).unwrap();
    let guide = guide(&git, &changes, Limits { files: 5, ..Limits::default() }).unwrap();
    assert_eq!((guide.scan.read, guide.scan.left_out), (6, 36));
    assert!(guide.files[0].users.iter().any(|user| user.path == "near/b.ts"), "the nearest files are read first");
    assert_eq!(why(&guide.files[0], Signal::Uses).1, "at least 5 files use this, and none of them changed");
}
