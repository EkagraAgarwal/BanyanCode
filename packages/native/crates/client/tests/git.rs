//! Reads a real repository on disk.

use banyan_client::change::{self, FileStatus, LineKind};
use banyan_client::git::{Git, Scope};
use banyan_client::sample::Sample;

const NOW: f64 = 1_780_000_000_000.0;

#[test]
fn reads_uncommitted_changes_with_new_files() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo().join("src")).unwrap();
    let before = git.read(&["status", "--porcelain"]).unwrap();
    let changes = git.changes(Scope::Uncommitted).unwrap();
    assert_eq!(git.read(&["status", "--porcelain"]).unwrap(), before, "looking must not stage anything");
    let find = |path: &str| changes.iter().find(|file| file.path == path).unwrap();
    assert_eq!(find("src/auth/passkeys.ts").status, FileStatus::Added);
    assert_eq!(find("src/auth/legacy-token.ts").status, FileStatus::Deleted);
    assert_eq!(find("src/auth/legacy-token.ts").removed(), 9);
    let mailer = find("src/mail/mailer.ts");
    assert_eq!((mailer.added(), mailer.removed()), (3, 0));
    assert_eq!(mailer.lines().find(|line| line.kind == LineKind::Added).unwrap().new, Some(7));
    assert_eq!(changes.len(), 13);
}

#[test]
fn a_branch_includes_its_commits() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    assert_eq!(git.default_branch().as_deref(), Some("main"));
    let changes = git.changes(Scope::Branch).unwrap();
    assert!(changes.iter().any(|file| file.path == "README.md"));
    assert_eq!(git.file(Some("main"), "README.md").unwrap(), "# Harbor\n\nBook a berth for your boat.\n");
    assert!(git.file(None, "../harbor-rate-limit/README.md").is_err());
    assert!(!git.files().unwrap().contains(&"src/auth/legacy-token.ts".to_owned()));
}

#[test]
fn the_sample_has_a_stash_and_an_open_merge() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    assert!(git.read(&["stash", "list"]).unwrap().contains("berths sorted by length"));
    let merging = Git::open(sample.merging()).unwrap();
    let conflicts = merging.read(&["diff", "--name-only", "--diff-filter=U"]).unwrap();
    assert_eq!(conflicts, "src/auth/password-login.ts\nsrc/auth/session.ts\n");
    assert!(merging.file(None, "src/auth/session.ts").unwrap().contains("<<<<<<< HEAD"));
}

#[test]
fn says_so_outside_a_repository() {
    let dir = tempfile::tempdir().unwrap();
    assert!(Git::open(dir.path()).unwrap_err().contains("not a git repository"));
}

#[test]
fn parses_odd_names_renames_and_binaries() {
    let text = "diff --git a/old name.txt b/new name.txt\nsimilarity index 90%\nrename from old name.txt\nrename to new name.txt\n--- a/old name.txt\t\n+++ b/new name.txt\t\n@@ -1 +1 @@ fn top()\n-a\n+b\n\\ No newline at end of file\ndiff --git \"a/t\\tab.txt\" \"b/t\\tab.txt\"\nnew file mode 100644\nindex 0000000..1\ndiff --git a/x.png b/x.png\nindex 1..2 100644\nBinary files a/x.png and b/x.png differ\n";
    let files = change::parse(text);
    assert_eq!(files.len(), 3);
    assert_eq!((files[0].path.as_str(), files[0].old_path.as_deref()), ("new name.txt", Some("old name.txt")));
    assert_eq!(files[0].status, FileStatus::Renamed);
    assert_eq!(files[0].hunks[0].section, "fn top()");
    assert_eq!((files[1].path.as_str(), files[1].status), ("t\tab.txt", FileStatus::Added));
    assert!(files[2].binary && files[2].path == "x.png");
}

#[test]
fn keeps_lines_that_look_like_headers() {
    let files =
        change::parse("--- a/q.sql\n+++ b/q.sql\n@@ -1,3 +1,2 @@\n--- old comment\n select 1;\n--- another\n+-- new\n");
    assert_eq!(files.len(), 1);
    assert_eq!((files[0].added(), files[0].removed()), (1, 2));
}

#[test]
fn reads_every_diff_of_the_demo() {
    for diff in banyan_client::demo::seed(NOW).diffs {
        let file = change::FileChange::from_server(&diff);
        assert_eq!(file.path, diff.file);
        assert_eq!((file.added() as u32, file.removed() as u32), (diff.additions, diff.deletions), "{}", diff.file);
    }
}
