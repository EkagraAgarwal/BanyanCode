//! Reads real merges that stopped, decides them, and hands them back to git.

use std::path::Path;
use std::process::Command;

use banyan_client::git::Git;
use banyan_client::read::conflicts::lines::{RowKind, change, matches};
use banyan_client::read::conflicts::{
    Choice, Operation, Place, Reading, Where, ago, compare, find, read, replace, resolve,
};
use banyan_client::sample::Sample;

const NOW: f64 = 1_780_000_000_000.0;
const NAMES: [&str; 2] = ["mine", "other"];

fn reading(disk: &str, stages: [&str; 3]) -> Reading {
    compare("a.txt", disk, stages, [true; 3], NAMES, 7)
}

fn read_named(place: &Place, path: &str) -> Reading {
    let file = place.files.iter().find(|file| file.path == path).unwrap();
    read(place, file).unwrap()
}

/// A repository in a temporary folder, away from the person's own settings.
struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    fn new() -> Self {
        let repo = Repo { dir: tempfile::tempdir().unwrap() };
        repo.git(&["init", "-q", "-b", "main"]);
        repo
    }

    fn try_git(&self, args: &[&str]) -> (bool, String) {
        let output = Command::new("git")
            .args(["-c", "core.autocrlf=false", "-c", "commit.gpgsign=false", "-c", "core.editor=true"])
            .args(args)
            .current_dir(self.dir.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.dir.path().join("no-such-config"))
            .envs([("GIT_AUTHOR_NAME", "Ada"), ("GIT_AUTHOR_EMAIL", "a@x"), ("GIT_COMMITTER_NAME", "Ada")])
            .env("GIT_COMMITTER_EMAIL", "a@x")
            .output()
            .unwrap();
        (output.status.success(), String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn git(&self, args: &[&str]) -> String {
        let (done, text) = self.try_git(args);
        assert!(done, "git {args:?}");
        text
    }

    fn commit(&self, message: &str, path: &str, text: &str) {
        std::fs::write(self.dir.path().join(path), text).unwrap();
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
    }

    /// `main` and `topic` both changed `a.txt`, and `topic` is checked out.
    fn forked(base: &str, main: &str, topic: &str) -> Self {
        let repo = Self::new();
        repo.commit("start", "a.txt", base);
        repo.git(&["checkout", "-q", "-b", "topic"]);
        repo.commit("topic change", "a.txt", topic);
        repo.git(&["checkout", "-q", "main"]);
        repo.commit("main change", "a.txt", main);
        repo.git(&["checkout", "-q", "topic"]);
        repo
    }

    fn place(&self) -> Place {
        let mut places = find(&Git::open(self.dir.path()).unwrap()).unwrap();
        assert_eq!(places.len(), 1);
        places.remove(0)
    }

    fn disk(&self, path: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(path)).unwrap()
    }
}

#[test]
fn explains_the_open_merge_of_the_sample() {
    let sample = Sample::make(NOW).unwrap();
    let places = find(&Git::open(sample.repo()).unwrap()).unwrap();
    assert_eq!(places.len(), 1);
    let place = &places[0];
    assert_eq!((place.operation, place.headline.as_str()), (Operation::Merge, "Merging main into rate-limit"));
    assert_eq!((place.ours.title.as_str(), place.theirs.title.as_str()), ("On rate-limit", "On main"));

    let session = read_named(place, "src/auth/session.ts");
    let [conflict] = session.conflicts.as_slice() else { panic!("one conflict") };
    assert_eq!(conflict.kind, "Both sides changed the same number: 60 * 60 * 12 and 60 * 60 * 24 * 7.");
    assert_eq!((conflict.base.clone(), conflict.ours.line, conflict.theirs.line), (Some(4..5), Some(5), Some(5)));
    let origins = |block: &banyan_client::read::conflicts::Block| {
        block.origins.iter().map(|origin| origin.words(NOW)).collect::<Vec<_>>()
    };
    assert_eq!(origins(&conflict.ours), ["feat(auth): slow down repeated sign-ins, BanyanCode, 1 day ago"]);
    assert_eq!(origins(&conflict.theirs), ["fix(auth): keep sessions for a week, Theo Vance, 2 days ago"]);
    let added = conflict.theirs.rows.iter().find(|row| row.kind == RowKind::Added).unwrap();
    assert_eq!(added.marks.iter().map(|mark| &added.text[mark.clone()]).collect::<Vec<_>>(), [" * 7"]);

    let login = read_named(place, "src/auth/password-login.ts");
    let [conflict] = login.conflicts.as_slice() else { panic!("one conflict") };
    assert_eq!(conflict.kind, "Both sides changed the same line. rate-limit has 4 lines here now, main has 1 line.");
    let before: Vec<&str> = login.base.lines().collect();
    assert_eq!(&before[conflict.base.clone().unwrap()], ["  if (!user) return null;"]);
    assert_eq!(origins(&conflict.ours).len(), 1);
}

#[test]
fn decides_writes_and_resolves_the_sample() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let place = find(&git).unwrap().remove(0);
    let merges = place.git.read(&["rev-parse", "HEAD"]).unwrap();
    for (path, choice) in [("src/auth/session.ts", Choice::Theirs), ("src/auth/password-login.ts", Choice::Ours)] {
        let file = place.files.iter().find(|file| file.path == path).unwrap();
        let session = read(&place, file).unwrap();
        let before = session.text();
        assert!(resolve(&place, file, Some(&before)).unwrap_err().contains("markers are left"));
        let next = session.result_text(&[choice]).unwrap();
        assert!(!next.contains("<<<<<<<") && !next.contains(">>>>>>>") && !next.contains("======="));
        replace(&place.git, path, Some(&before), Some(&next)).unwrap();
        assert_eq!(place.git.file(None, path).unwrap(), next);
        assert!(replace(&place.git, path, Some(&before), Some("lost")).unwrap_err().contains("changed on disk"));
        assert!(resolve(&place, file, Some(&before)).unwrap_err().contains("changed on disk"));

        let again = read(&place, file).unwrap();
        assert!(again.is_clean() && again.conflicts.is_empty());
        resolve(&place, file, Some(&next)).unwrap();
    }
    assert!(place.git.file(None, "src/auth/session.ts").unwrap().contains("MAX_AGE = 60 * 60 * 24 * 7;"));
    let done = find(&git).unwrap().remove(0);
    assert!(done.files.is_empty());
    assert_eq!(done.finish(), Some("git merge --continue"));
    assert_eq!(place.git.read(&["rev-parse", "HEAD"]).unwrap(), merges, "nothing is committed");
}

#[test]
fn every_choice_gives_its_text() {
    let disk = "top\n<<<<<<< HEAD\na\nb\n=======\nc\n>>>>>>> x\nend";
    let file = reading(disk, ["top\nz\nend", "top\na\nb\nend", "top\nc\nend"]);
    let text = |choice| file.result_text(&[choice]).unwrap();
    assert_eq!(text(Choice::Leave), disk);
    assert_eq!(text(Choice::Ours), "top\na\nb\nend");
    assert_eq!(text(Choice::Theirs), "top\nc\nend");
    assert_eq!(text(Choice::OursFirst), "top\na\nb\nc\nend");
    assert_eq!(text(Choice::TheirsFirst), "top\nc\na\nb\nend");
    assert_eq!((file.ours.as_str(), file.theirs.as_str()), ("top\na\nb\nend", "top\nc\nend"));
    let ours: Vec<&str> = file.ours.lines().collect();
    let theirs: Vec<&str> = file.theirs.lines().collect();
    for piece in file.result(&[Choice::TheirsFirst]).unwrap() {
        let source = match piece.from {
            Where::Common(ix) | Where::Ours(ix) => ours[ix],
            Where::Theirs(ix) => theirs[ix],
            Where::Marker => panic!("decided"),
        };
        assert_eq!(source, piece.text.trim_end());
    }
    assert_eq!((file.decided(&[]), file.decided(&[Choice::Ours])), (0, 1));
}

#[test]
fn windows_line_endings_survive() {
    let disk = "top\r\n<<<<<<< HEAD\r\na\r\n=======\r\nb\r\n>>>>>>> x\r\nend\r\n";
    let file = reading(disk, ["top\nz\nend\n", "top\na\nend\n", "top\nb\nend\n"]);
    assert_eq!(file.conflicts.len(), 1);
    assert_eq!(file.conflicts[0].base, Some(1..2));
    assert_eq!(file.conflicts[0].kind, "Both sides changed the same word: a and b.");
    assert_eq!(file.result_text(&[Choice::OursFirst]).unwrap(), "top\r\na\r\nb\r\nend\r\n");
    assert!(file.conflicts[0].ours.rows.iter().all(|row| !row.text.contains('\r')));
}

#[test]
fn text_that_looks_like_markers_stays_text() {
    // A heading underlined with seven signs sits in ours, and the page explains markers outside the conflict.
    let ours = "<<<<<<< like this\ntext\n=======\n>>>>>>> that\nTitle\n=======\nmine\n";
    let theirs = "<<<<<<< like this\ntext\n=======\n>>>>>>> that\nother\n";
    let base = "<<<<<<< like this\ntext\n=======\n>>>>>>> that\nold\n";
    let disk = "<<<<<<< like this\ntext\n=======\n>>>>>>> that\n<<<<<<< HEAD\nTitle\n=======\nmine\n=======\nother\n>>>>>>> x\n";
    let file = reading(disk, [base, ours, theirs]);
    assert_eq!(file.conflicts.len(), 1);
    assert_eq!(file.conflicts[0].ours.lines, ["Title\n", "=======\n", "mine\n"]);
    assert_eq!(file.result_text(&[Choice::Ours]).unwrap(), ours);
    assert_eq!(file.result_text(&[Choice::Theirs]).unwrap(), theirs);
    assert!(file.stray.is_empty());
    assert!(reading(ours, [base, ours, theirs]).is_clean(), "their own text is not a left-over marker");
}

#[test]
fn diff3_markers_give_the_ancestor_and_may_hold_an_inner_merge() {
    let disk = "t\n<<<<<<< HEAD\na\n||||||| merged common ancestors\n<<<<<<<<< one\nx\n=========\ny\n>>>>>>>>> two\n=======\nb\n>>>>>>> x\n";
    let file = reading(disk, ["t\nx\n", "t\na\n", "t\nb\n"]);
    assert_eq!(file.conflicts.len(), 1);
    assert_eq!(
        (file.conflicts[0].ours.lines.concat(), file.conflicts[0].theirs.lines.concat()),
        ("a\n".into(), "b\n".into())
    );
    assert_eq!(file.conflicts[0].base, None, "the inner merge is no part of the ancestor git kept");
    assert_eq!(file.result_text(&[Choice::Ours]).unwrap(), "t\na\n");
}

#[test]
fn half_removed_markers_are_left_over() {
    let file = reading("a\n>>>>>>> x\nb\n", ["a\n", "a\nb\n", "a\nc\n"]);
    assert!(file.conflicts.is_empty());
    assert_eq!(file.stray, [1]);
    assert!(!file.is_clean());
}

#[test]
fn an_edit_inside_a_conflict_is_said_not_guessed() {
    let disk = "top\n<<<<<<< HEAD\nmine but edited\n=======\nb\n>>>>>>> x\n";
    let file = reading(disk, ["top\nz\n", "top\na\n", "top\nb\n"]);
    assert_eq!(file.conflicts[0].base, None);
    assert!(file.conflicts[0].kind.contains("not known"));
    assert!(file.conflicts[0].ours.rows.is_empty());
}

#[test]
fn finds_the_ancestor_that_git_shows_with_diff3() {
    let dir = tempfile::tempdir().unwrap();
    let mut seed = 7u64;
    let mut roll = |most: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % most
    };
    let mut compared = 0;
    for _ in 0..60 {
        let base: Vec<String> = (0..30)
            .map(|_| ["{", "}", "", "x = 1", "return"][roll(5) as usize].to_owned())
            .enumerate()
            .map(|(ix, line)| if ix % 3 == 0 { format!("line {ix}") } else { line })
            .collect();
        let mut edit = |name: &str| {
            let mut lines = base.clone();
            for change in 0..4 {
                let at = roll(lines.len() as u64) as usize;
                match roll(3) {
                    0 => lines[at] = format!("{name} {change}"),
                    1 => lines.insert(at, format!("{name} {change}")),
                    _ => drop(lines.remove(at)),
                }
            }
            lines.join("\n") + "\n"
        };
        let texts = [edit("ours"), base.join("\n") + "\n", edit("theirs")];
        for (name, text) in ["ours", "base", "theirs"].iter().zip(&texts) {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let merge = |style: &[&str]| merge_file(dir.path(), style);
        let stages = [texts[1].as_str(), &texts[0], &texts[2]];
        let (plain, full) = (reading(&merge(&[]), stages), reading(&merge(&["--diff3"]), stages));
        for conflict in &plain.conflicts {
            assert!(conflict.base.is_some());
            let twin = full.conflicts.iter().find(|other| {
                (&other.ours.lines, &other.theirs.lines, other.ours.line)
                    == (&conflict.ours.lines, &conflict.theirs.lines, conflict.ours.line)
            });
            let Some(twin) = twin else { continue };
            assert_eq!(conflict.base, twin.base, "{plain:#?}");
            compared += 1;
        }
        let all = |choice| vec![choice; plain.conflicts.len()];
        assert_eq!(plain.result_text(&all(Choice::Ours)).unwrap(), merge(&["--ours"]));
        assert_eq!(plain.result_text(&all(Choice::Theirs)).unwrap(), merge(&["--theirs"]));
    }
    assert!(compared > 40, "{compared}");
}

fn merge_file(dir: &Path, style: &[&str]) -> String {
    let args = [&["merge-file", "-p"], style, &["ours", "base", "theirs"]].concat();
    String::from_utf8(Command::new("git").args(args).current_dir(dir).output().unwrap().stdout).unwrap()
}

#[test]
fn a_rebase_names_the_replayed_commit() {
    let repo = Repo::forked("a\nb\nc\n", "a\nmain\nc\n", "a\ntopic\nc\n");
    assert!(!repo.try_git(&["rebase", "main"]).0);
    let place = repo.place();
    assert_eq!((place.operation, place.headline.as_str()), (Operation::Rebase, "Rebasing topic onto main"));
    assert_eq!((place.ours.title.as_str(), place.theirs.title.as_str()), ("On main", "From topic"));
    let file = read_named(&place, "a.txt");
    assert_eq!(file.conflicts[0].ours.origins[0].subject, "main change");
    assert_eq!(file.conflicts[0].theirs.origins[0].subject, "topic change");
}

#[test]
fn a_cherry_pick_and_a_revert_are_told_apart() {
    let repo = Repo::forked("a\nb\nc\n", "a\nmain\nc\n", "a\ntopic\nc\n");
    assert!(!repo.try_git(&["cherry-pick", "main"]).0);
    let place = repo.place();
    assert_eq!((place.operation, place.headline.as_str()), (Operation::CherryPick, "Picking a commit onto topic"));
    assert_eq!(read_named(&place, "a.txt").conflicts[0].theirs.origins[0].subject, "main change");
    repo.git(&["cherry-pick", "--abort"]);

    repo.commit("on top", "a.txt", "a\nagain\nc\n");
    assert!(!repo.try_git(&["revert", "--no-edit", "HEAD^"]).0);
    let place = repo.place();
    assert_eq!((place.operation, place.finish()), (Operation::Revert, Some("git revert --continue")));
    let file = read_named(&place, "a.txt");
    assert_eq!(file.conflicts[0].ours.origins[0].subject, "on top");
    assert_eq!(file.conflicts[0].theirs.origins[0].subject, "topic change");
}

#[test]
fn a_stash_that_does_not_apply_is_found_in_the_list() {
    let repo = Repo::new();
    repo.commit("start", "a.txt", "a\nb\nc\n");
    std::fs::write(repo.dir.path().join("a.txt"), "a\nstashed\nc\n").unwrap();
    repo.git(&["stash", "push", "-q", "-m", "an idea"]);
    repo.commit("newer", "a.txt", "a\nnewer\nc\n");
    assert!(!repo.try_git(&["stash", "pop"]).0);
    let place = repo.place();
    assert_eq!((place.operation, place.finish()), (Operation::Stash, None));
    let file = read_named(&place, "a.txt");
    assert_eq!(file.conflicts[0].ours.origins[0].subject, "newer");
    assert_eq!(file.conflicts[0].theirs.origins[0].subject, "On main: an idea");
}

#[test]
fn a_deleted_file_can_stay_or_go() {
    let repo = Repo::new();
    repo.commit("start", "a [1].txt", "a\nb\nc\n");
    repo.git(&["checkout", "-q", "-b", "topic"]);
    repo.git(&["rm", "-q", "a [1].txt"]);
    repo.git(&["commit", "-q", "-m", "drop it"]);
    repo.git(&["checkout", "-q", "main"]);
    repo.commit("edit it", "a [1].txt", "a\nB\nc\n");
    assert!(!repo.try_git(&["merge", "topic"]).0);
    let place = repo.place();
    let file = read_named(&place, "a [1].txt");
    assert!(file.conflicts[0].whole && file.is_clean());
    assert!(file.conflicts[0].kind.contains("gone on topic and changed on main"));
    assert_eq!(file.conflicts[0].ours.origins[0].subject, "edit it");
    assert_eq!(file.conflicts[0].theirs.origins[0].subject, "drop it");
    assert_eq!(file.result_text(&[Choice::Ours]).unwrap(), "a\nB\nc\n");
    assert_eq!(file.result_text(&[Choice::Theirs]), None);

    replace(&place.git, &file.path, Some(&file.text()), None).unwrap();
    resolve(&place, &place.files[0], None).unwrap();
    assert!(repo.place().files.is_empty());
    assert_eq!(repo.git(&["status", "--porcelain"]), "D  \"a [1].txt\"\n");
}

#[test]
fn a_side_that_only_took_lines_out_still_has_a_commit() {
    let repo = Repo::forked("a\nb\nc\nd\n", "a\nd\n", "a\nb\nC\nd\n");
    assert!(!repo.try_git(&["merge", "main"]).0);
    let file = read_named(&repo.place(), "a.txt");
    let conflict = &file.conflicts[0];
    assert!(conflict.theirs.lines.is_empty(), "{conflict:?}");
    assert_eq!(conflict.theirs.origins[0].subject, "main change");
    assert!(conflict.kind.starts_with("main deleted "));
}

#[test]
fn files_that_are_not_text_are_left_to_the_person() {
    let repo = Repo::forked("a\0b", "a\0c", "a\0d");
    assert!(!repo.try_git(&["merge", "main"]).0);
    let place = repo.place();
    assert!(read(&place, &place.files[0]).unwrap_err().contains("not a text file"));
    assert_eq!(repo.disk("a.txt"), "a\0d");
}

#[test]
fn a_repository_at_rest_has_nothing_to_show() {
    let repo = Repo::new();
    assert!(find(&Git::open(repo.dir.path()).unwrap()).unwrap().is_empty());
    repo.commit("start", "a.txt", "a\n");
    assert!(find(&Git::open(repo.dir.path()).unwrap()).unwrap().is_empty());
}

#[test]
fn compares_lines_and_folds_what_did_not_change() {
    assert_eq!(matches(&["a", "b", "c", "a"], &["b", "x", "c", "a"]), [(1, 0), (2, 2), (3, 3)]);
    assert!(matches::<&str>(&[], &["a"]).is_empty());
    let old: Vec<String> = (0..20).map(|ix| ix.to_string()).collect();
    let mut new = old.clone();
    new[10] = "ten".into();
    let view = |lines: &[String]| -> Vec<&'static str> { lines.iter().map(|line| &*line.clone().leak()).collect() };
    let rows = change(&view(&old), &view(&new));
    assert_eq!((rows[0].kind, rows.last().unwrap().kind), (RowKind::Gap(7), RowKind::Gap(6)));
    assert_eq!(rows.len(), 10);
}

#[test]
fn says_when_in_words() {
    let hours = |count: f64| ago(NOW - count * 3_600_000.0, NOW);
    assert_eq!(
        [hours(0.0), hours(1.0), hours(26.0), hours(50.0)],
        ["just now", "1 hour ago", "1 day ago", "2 days ago"]
    );
    assert_eq!([hours(24.0 * 70.0), hours(24.0 * 800.0)], ["2 months ago", "2 years ago"]);
}
