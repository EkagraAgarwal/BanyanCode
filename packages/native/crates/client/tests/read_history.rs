//! Reads the past of files in a real repository, and matches a session's edits to it.

use banyan_client::change::FileStatus;
use banyan_client::git::{Git, Scope};
use banyan_client::read::history::{self, Blame, Call};
use banyan_client::sample::Sample;
use banyan_client::store::Store;
use banyan_client::{PartTime, ToolPart, ToolState, demo};
use serde_json::{Value, json};

const NOW: f64 = 1_780_000_000_000.0;
const DAY: f64 = 86_400_000.0;
const HOME: &str = "/work/harbor";

fn open() -> (Sample, Git) {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    (sample, git)
}

fn author<'a>(blame: &'a Blame, text: &str) -> Option<&'a str> {
    let line = blame.lines.iter().find(|line| line.text.contains(text)).unwrap();
    line.commit.map(|ix| blame.commits[ix].author.as_str())
}

fn call(session: &str, name: &str, at: f64, input: Value, metadata: Value) -> Call {
    let state = ToolState::Completed { input, content: Vec::new(), metadata };
    let time = PartTime { created: at, ran: None, completed: Some(at) };
    let part = ToolPart { id: format!("{session}-{at}"), name: name.into(), state, time };
    Call { session: session.into(), directory: HOME.into(), part }
}

/// Who the matching names for each line that is not committed.
fn writers(blame: &Blame, calls: &[Call], path: &str) -> Vec<(String, Option<String>)> {
    let edits = history::edits(calls, &[HOME.into()], &[path]);
    let found = history::attribute(blame, &edits);
    let lines = blame.lines.iter().zip(found).filter(|(line, _)| line.commit.is_none());
    lines.map(|(line, found)| (line.text.clone(), found.map(|found| edits[found.edit].session.to_string()))).collect()
}

#[test]
fn every_line_names_its_commit() {
    let (_sample, git) = open();
    let blame = history::blame(&git, "src/auth/session.ts", None, None).unwrap();
    assert_eq!(blame.text(), git.file(None, "src/auth/session.ts").unwrap().trim_end());
    assert_eq!(author(&blame, "const SESSION_COOKIE"), Some("Theo Vance"));
    assert_eq!(author(&blame, "const kind = opts.passkey"), Some("BanyanCode"));
    assert_eq!(author(&blame, "console.log"), None);
    let commit = blame.commits.iter().find(|commit| commit.author == "BanyanCode").unwrap();
    assert_eq!(commit.subject, "feat(auth): sessions remember passkeys");
    assert_eq!((commit.email.as_str(), commit.at), ("agent@harbor.example", NOW - 5.0 * DAY / 24.0));
}

#[test]
fn shares_add_up() {
    let (_sample, git) = open();
    for path in git.files().unwrap() {
        let blame = history::blame(&git, &path, None, None).unwrap();
        let shares = history::shares(&blame);
        assert_eq!(shares.iter().map(|share| share.percent).sum::<usize>(), 100, "{path}");
        assert_eq!(shares.iter().map(|share| share.lines).sum::<usize>(), blame.lines.len());
        assert!(shares.iter().rev().skip(1).all(|share| share.author.is_some()));
    }
    assert!(history::shares(&Blame::default()).is_empty());
}

#[test]
fn steps_back_to_the_commit_that_made_the_file() {
    let (_sample, git) = open();
    let mut path = "src/auth/session.ts".to_owned();
    let entries = history::log(&git, &path).unwrap();
    let subjects: Vec<&str> = entries.iter().map(|entry| entry.commit.subject.as_str()).collect();
    assert_eq!(
        subjects,
        [
            "feat(auth): sessions remember passkeys",
            "fix(auth): reject an empty cookie",
            "feat(auth): sign in with a password"
        ]
    );
    assert_eq!(entries[1].counts, Some((2, 0)));
    for (ix, entry) in entries.iter().enumerate() {
        let Some((revision, before)) = entry.before() else {
            assert_eq!((ix, entry.status), (2, FileStatus::Added));
            continue;
        };
        path = before;
        let blame = history::blame(&git, &path, None, Some(&revision)).unwrap();
        assert!(blame.lines.iter().all(|line| line.commit.is_some()));
        assert_eq!(blame.text(), git.file(Some(&revision), &path).unwrap().trim_end());
        assert!(!blame.commits.iter().any(|commit| commit.id == entry.commit.id));
    }
}

#[test]
fn new_deleted_and_renamed_files() {
    let (sample, git) = open();
    let new = history::blame(&git, "src/auth/passkeys.ts", None, None).unwrap();
    assert!(new.commits.is_empty() && new.lines.len() == 18);
    assert!(history::log(&git, "src/auth/passkeys.ts").unwrap().is_empty());

    assert!(history::blame(&git, "src/auth/legacy-token.ts", None, None).is_err());
    assert_eq!(history::log(&git, "src/auth/legacy-token.ts").unwrap().len(), 1);
    let gone = history::blame(&git, "src/auth/legacy-token.ts", None, Some("HEAD")).unwrap();
    assert_eq!(history::shares(&gone)[0].percent, 100);

    std::fs::rename(sample.repo().join("src/db/client.ts"), sample.repo().join("src/db/ask.ts")).unwrap();
    let changes = git.changes(Scope::Uncommitted).unwrap();
    let renamed = changes.iter().find(|file| file.path == "src/db/ask.ts").unwrap();
    let blame = history::blame(&git, &renamed.path, renamed.old_path.as_deref(), None).unwrap();
    assert!(blame.lines.iter().all(|line| line.commit.is_some()));

    let picture = sample.repo().join("berth.png");
    std::fs::write(picture, [0u8, 1, 2]).unwrap();
    assert!(history::blame(&git, "berth.png", None, None).unwrap_err().contains("not a text file"));
}

#[test]
fn follows_a_committed_rename() {
    let (_sample, git) = open();
    let by = ["-c", "user.name=Ana", "-c", "user.email=ana@harbor.example", "-c", "commit.gpgsign=false"];
    git.write(&["mv", "src/index.ts", "src/main é.ts"], None).unwrap();
    git.write(&[&by[..], &["commit", "-qm", "move\n\nCo-Authored-By: Claude <c@x>", "--", "src"]].concat(), None)
        .unwrap();
    let entries = history::log(&git, "src/main é.ts").unwrap();
    assert_eq!((entries.len(), entries[0].with.as_slice()), (2, &["Claude".to_owned()][..]));
    let (revision, path) = entries[0].before().unwrap();
    assert_eq!(path, "src/index.ts");
    assert_eq!(history::blame(&git, &path, None, Some(&revision)).unwrap().lines.len(), 3);
}

#[test]
fn an_edit_names_the_lines_it_wrote_and_no_others() {
    let (_sample, git) = open();
    let path = "src/mail/mailer.ts";
    let blame = history::blame(&git, path, None, None).unwrap();
    let copy = "    return `Your berth ${booking.id} is confirmed. Use your email link to sign in.`;";
    let old = "string {\n  return `Your";
    let input =
        json!({"path": path, "oldString": old, "newString": format!("  if (booking.fallback) {{\n{copy}\n  }}\n")});
    let all = writers(&blame, &[call("mail", "edit", 1.0, input.clone(), Value::Null)], path);
    assert_eq!(all.len(), 3);
    assert!(all.iter().all(|(_, who)| who.as_deref() == Some("mail")), "{all:?}");

    // Only the closing bracket is the same, which any edit could have written.
    let bracket = json!({"path": path, "newString": "if (nothing here is the same) {\n  }"});
    let none = writers(&blame, &[call("mail", "edit", 1.0, bracket, Value::Null)], path);
    assert!(none.iter().all(|(_, who)| who.is_none()));

    let mut elsewhere = call("mail", "edit", 1.0, input.clone(), Value::Null);
    elsewhere.directory = "/work/other".into();
    assert!(writers(&blame, &[elsewhere], path).iter().all(|(_, who)| who.is_none()));

    let mut failed = call("mail", "edit", 1.0, input.clone(), Value::Null);
    failed.part.state = ToolState::Running { input, metadata: Value::Null };
    assert!(writers(&blame, &[failed], path).iter().all(|(_, who)| who.is_none()));
}

#[test]
fn the_reported_result_wins_over_the_input() {
    let (_sample, git) = open();
    let path = "src/users/email.ts";
    let blame = history::blame(&git, path, None, None).unwrap();
    let whole = json!({"path": format!("{HOME}/{path}"), "content": blame.text()});
    let first = call("first", "write", 1.0, whole.clone(), Value::Null);
    let patch = "--- a/src/users/email.ts\n+++ b/src/users/email.ts\n@@ -1,3 +1,3 @@\n export function normalizeEmail(email: string): string {\n   const trimmed = email.trim().toLowerCase();\n-  const parts = trimmed;\n+  const [name, domain] = trimmed.split(\"@\");\n";
    let report = json!({"files": [{"file": path, "patch": patch}]});
    let second = call("second", "patch", 2.0, json!({"patchText": "*** Begin Patch"}), report);
    let one = |who: &str, line: usize, all: &[(String, Option<String>)]| assert_eq!(all[line].1.as_deref(), Some(who));

    let alone = writers(&blame, std::slice::from_ref(&second), path);
    assert_eq!(alone.iter().filter(|(_, who)| who.is_some()).count(), 1, "lines around a change are not the call's");
    one("second", 2, &alone);

    // Writing the whole file again does not take the line over.
    let third = call("third", "write", 3.0, whole, Value::Null);
    let both = writers(&blame, &[third, second.clone()], path);
    one("second", 2, &both);
    one("third", 0, &both);
    let earlier = writers(&blame, &[second, first], path);
    one("first", 0, &earlier);
}

#[test]
fn a_piece_inside_a_line_says_so() {
    let (_sample, git) = open();
    let path = "src/auth/session.ts";
    let blame = history::blame(&git, path, None, None).unwrap();
    let input = json!({"path": path, "oldText": "HttpOnly;", "newText": "HttpOnly; Secure;"});
    let edits = history::edits(&[call("one", "edit", 1.0, input, Value::Null)], &[HOME.into()], &[path]);
    let found = history::attribute(&blame, &edits);
    let marked: Vec<usize> = (0..found.len()).filter(|&ix| found[ix].is_some()).collect();
    assert_eq!(marked.len(), 1);
    assert!(blame.lines[marked[0]].text.contains("HttpOnly; Secure;") && found[marked[0]].unwrap().part);
}

#[test]
fn the_demo_session_matches_only_what_it_wrote() {
    let (_sample, git) = open();
    let mut store = Store::default();
    let seed = demo::seed(NOW);
    store.set_sessions(seed.sessions.clone());
    for (id, messages) in &seed.messages {
        store.set_messages(id, messages.clone(), None);
    }
    for step in demo::script(NOW) {
        store.apply(&step.event);
    }
    let family: Vec<_> = store.sessions.keys().cloned().collect();
    let root = store.sessions.values().find(|s| s.info.title.as_deref() == Some("Add passkey sign-in")).unwrap();
    let root = root.info.location.directory.clone();

    let path = "src/auth/passkey-routes.ts";
    let blame = history::blame(&git, path, None, None).unwrap();
    let calls = history::calls(&store, &family, &[path]);
    assert!(!calls.is_empty());
    let edits = history::edits(&calls, std::slice::from_ref(&root), &[path]);
    let found = history::attribute(&blame, &edits);
    let line = |text: &str| blame.lines.iter().position(|line| line.text.contains(text)).unwrap();
    assert!(found[line("export const passkeyRoutes")].is_some());
    assert!(found[line("/register/options")].is_some());
    assert!(found[line("await createRegistrationOptions")].is_none(), "the session wrote it without await");
    assert!(found[line("/login/assertion")].is_none());

    let path = "src/auth/session.ts";
    let blame = history::blame(&git, path, None, None).unwrap();
    let edits = history::edits(&history::calls(&store, &family, &[path]), &[root], &[path]);
    assert!(!edits.is_empty() && history::attribute(&blame, &edits).iter().all(Option::is_none));
}

#[test]
fn ages_and_blocks() {
    let steps = [0.5, 3.0, 20.0, 90.0].map(|days| history::age(NOW - days * DAY, NOW));
    assert_eq!(steps, [0, 1, 2, 3]);
    assert_eq!(history::blocks(&[1, 1, 2, 1]), [0..2, 2..3, 3..4]);
    assert!(history::blocks::<u8>(&[]).is_empty());
}
