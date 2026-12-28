//! Runs every action of the places tool on the sample repository.

use banyan_client::git::Git;
use banyan_client::read::places::{Action, Busy, Offer, Place, Places, details, offers, perform, read};
use banyan_client::sample::Sample;

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64() * 1000.0
}

fn open() -> (Sample, Git) {
    let sample = Sample::make(now()).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    for pair in [["user.name", "Mara Lind"], ["user.email", "mara@harbor.example"], ["commit.gpgsign", "false"]] {
        git.write(&["config", pair[0], pair[1]], None).unwrap();
    }
    (sample, git)
}

fn look(git: &Git) -> Places {
    read(git, now()).unwrap()
}

fn texts(places: &Places) -> Vec<String> {
    places.notes().into_iter().map(|note| note.text).collect()
}

fn status(git: &Git) -> String {
    git.read(&["status", "--porcelain", "--untracked-files=all"]).unwrap()
}

/// Commits on no branch: one left by a reset, one replaced by an amend.
fn leave_commits(git: &Git) {
    git.write(&["stash", "push", "--quiet", "--include-untracked"], None).unwrap();
    git.write(&["checkout", "--quiet", "-b", "ideas"], None).unwrap();
    // Each at its own second, as a person or an agent would.
    let ago = |hours: i64| format!("--date=@{} +0000", (now() / 1000.0) as i64 - hours * 3600);
    for (hours, words) in [(5, "feat: count free berths"), (4, "feat: list free berths")] {
        std::fs::write(git.root.join("ideas.md"), words).unwrap();
        git.write(&["add", "ideas.md"], None).unwrap();
        git.write(&["commit", "--quiet", &ago(hours), "-m", words], None).unwrap();
    }
    git.write(&["reset", "--quiet", "--hard", "HEAD~2"], None).unwrap();
    std::fs::write(git.root.join("draft.md"), "one").unwrap();
    git.write(&["add", "draft.md"], None).unwrap();
    git.write(&["commit", "--quiet", "-m", "docs: draft"], None).unwrap();
    git.write(&["commit", "--quiet", "--amend", "-m", "docs: the draft"], None).unwrap();
    git.write(&["checkout", "--quiet", "passkeys"], None).unwrap();
    git.write(&["stash", "pop", "--quiet"], None).unwrap();
}

#[test]
fn finds_every_place_of_the_sample() {
    let (sample, git) = open();
    let places = look(&git);
    assert_eq!(places.unread, Vec::<String>::new());
    assert_eq!(
        texts(&places),
        [
            "rate-limit is stopped in a merge with 2 conflicts",
            "13 files not committed here",
            "1 stash from 4 hours ago",
            "passkeys has 2 commits that main does not",
        ]
    );
    let merging = places.home("rate-limit").unwrap();
    assert_eq!((merging.busy, merging.here, merging.first), (Some(Busy::Merge), false, false));
    assert_eq!(merging.path.canonicalize().unwrap(), sample.merging().canonicalize().unwrap());
    assert!(places.worktrees[0].here && places.worktrees[0].first);
    assert!(places.worktrees[0].last.unwrap() >= places.now - 60, "files were written just now");

    let passkeys = places.branch("passkeys").unwrap();
    assert_eq!((passkeys.apart, passkeys.author.as_str()), (Some((2, 1)), "Mara Lind"));
    assert!(places.branch("main").unwrap().default);
    let stash = &places.stashes[0];
    assert_eq!((stash.message.as_str(), stash.branch.as_deref()), ("try: berths sorted by length", Some("passkeys")));
    assert_eq!(stash.files, ["src/berths/berth-routes.ts"]);
    assert_eq!(places.loose, []);
}

#[test]
fn shows_what_a_place_holds() {
    let (_sample, git) = open();
    let places = look(&git);
    let before = status(&git);
    let show = |place| details(&git, &places, &place).unwrap();

    let branch = show(Place::Branch("passkeys".into()));
    assert_eq!(branch.commits.len(), 2);
    assert_eq!(branch.commits[0].subject, "docs: how to sign in");
    assert!(branch.files.iter().any(|file| file.path == "README.md"));

    let here = show(Place::Worktree(places.worktrees[0].path.clone()));
    assert_eq!((here.files.len(), here.commits.len()), (13, 2));

    let merging = show(Place::Worktree(places.home("rate-limit").unwrap().path.clone()));
    assert_eq!(merging.conflicts, ["src/auth/password-login.ts", "src/auth/session.ts"]);
    assert_eq!(merging.unread, Vec::<String>::new());
    assert!(merging.files.iter().any(|file| file.path == "src/auth/session.ts" && file.added() > 0));

    let stash = show(Place::Stash(places.stashes[0].commit.clone()));
    assert_eq!((stash.files.len(), stash.commits.len()), (1, 0));
    assert_eq!(status(&git), before, "looking must change nothing");
}

#[test]
fn applies_a_stash_and_keeps_it() {
    let (_sample, git) = open();
    let apply = Action::ApplyStash { commit: look(&git).stashes[0].commit.clone() };
    perform(&git, &apply).unwrap();
    assert!(git.file(None, "src/berths/berth-routes.ts").unwrap().contains("berths.sort("));
    let places = look(&git);
    assert_eq!((places.stashes.len(), places.worktrees[0].changed), (1, 14));

    std::fs::write(git.root.join("src/berths/berth-routes.ts"), "mine\n").unwrap();
    let why = perform(&git, &apply).unwrap_err();
    assert!(why.contains("would be overwritten"), "{why}");
    assert_eq!(git.file(None, "src/berths/berth-routes.ts").unwrap(), "mine\n");
}

#[test]
fn says_when_a_stash_applies_with_conflicts() {
    let (_sample, git) = open();
    let stash = look(&git).stashes[0].commit.clone();
    let path = "src/berths/berth-routes.ts";
    let text = git.file(None, path).unwrap().replace("const berths = await listBerths();", "const berths = [];");
    std::fs::write(git.root.join(path), text).unwrap();
    git.write(&["commit", "--quiet", "-m", "other", "--", path], None).unwrap();
    let why = perform(&git, &Action::ApplyStash { commit: stash }).unwrap_err();
    assert!(why.starts_with("Applied with conflicts in src/berths/berth-routes.ts"), "{why}");
    assert_eq!(look(&git).stashes.len(), 1);
}

#[test]
fn saves_a_stash_as_a_branch_without_touching_files() {
    let (_sample, git) = open();
    let commit = look(&git).stashes[0].commit.clone();
    let before = status(&git);
    let make = Action::StashToBranch { commit: commit.clone(), name: String::new() };
    perform(&git, &make.clone().named("stash/berths")).unwrap();
    assert_eq!(status(&git), before);
    let places = look(&git);
    let branch = places.branch("stash/berths").unwrap();
    assert_eq!((branch.subject.as_str(), branch.apart), ("try: berths sorted by length", Some((3, 1))));
    assert!(git.read(&["diff", "--quiet", "stash/berths", &commit]).is_ok());

    let why = perform(&git, &make.clone().named("passkeys")).unwrap_err();
    assert!(why.contains("already a branch"), "{why}");
    assert!(perform(&git, &make.clone().named("two words")).unwrap_err().contains("branch name"));
    assert!(perform(&git, &make.clone().named("-D")).unwrap_err().contains("branch name"));
    assert!(perform(&git, &make).unwrap_err().contains("Type a name"));
}

#[test]
fn a_branch_from_a_stash_has_its_new_files_too() {
    let (_sample, git) = open();
    git.write(&["stash", "push", "--quiet", "--include-untracked"], None).unwrap();
    let places = look(&git);
    let stash = &places.stashes[0];
    assert!(stash.untracked);
    assert_eq!(stash.files.len(), 13);
    let shown = details(&git, &places, &Place::Stash(stash.commit.clone())).unwrap();
    assert_eq!(shown.files.len(), 13);
    perform(&git, &Action::StashToBranch { commit: stash.commit.clone(), name: "all".into() }).unwrap();
    let names = git.read(&["ls-tree", "-r", "--name-only", "all"]).unwrap();
    assert!(names.contains("src/auth/passkeys.ts") && names.contains("src/mail/config.ts"));
    assert!(!names.contains("legacy-token.ts"));
    assert_eq!(status(&git), "");
}

#[test]
fn deletes_the_right_stash_and_puts_it_back() {
    let (_sample, git) = open();
    let commit = look(&git).stashes[0].commit.clone();
    // Another session stashes in between, so the first one moves down the list.
    std::fs::write(git.root.join("README.md"), "newer\n").unwrap();
    git.write(&["stash", "push", "--quiet", "-m", "newer"], None).unwrap();
    let done = perform(&git, &Action::DropStash { commit: commit.clone() }).unwrap();
    let places = look(&git);
    assert_eq!(places.stashes.iter().map(|stash| stash.message.as_str()).collect::<Vec<_>>(), ["newer"]);
    assert!(perform(&git, &Action::DropStash { commit: commit.clone() }).unwrap_err().contains("no longer"));

    perform(&git, &done.undo.unwrap()).unwrap();
    let places = look(&git);
    assert_eq!(places.stash(&commit).unwrap().message, "try: berths sorted by length");
}

#[test]
fn finds_commits_on_no_branch_and_names_them() {
    let (_sample, git) = open();
    leave_commits(&git);
    let places = look(&git);
    assert_eq!(places.loose.len(), 2, "{:?}", places.loose);
    let (left, amended) = (&places.loose[0], &places.loose[1]);
    assert_eq!((left.subject.as_str(), left.count), ("feat: list free berths", 2));
    assert!(left.why.as_ref().unwrap().starts_with("Left behind by a reset"), "{left:?}");
    assert_eq!((amended.subject.as_str(), amended.newer.as_deref()), ("docs: draft", Some("ideas")));
    assert!(texts(&places).contains(&"2 commits on no branch, the newest from just now".to_owned()));

    let shown = details(&git, &places, &Place::Loose(left.commit.clone())).unwrap();
    assert_eq!((shown.commits.len(), shown.files.len()), (2, 1));

    let offered = offers(&places, &Place::Loose(left.commit.clone()), &[]);
    let [Offer::Can { action, name: Some(name), .. }] = offered.as_slice() else { panic!("{offered:?}") };
    assert_eq!(name, "kept/list-free-berths");
    perform(&git, &action.clone().named(name)).unwrap();
    let places = look(&git);
    assert_eq!(places.branch(name).unwrap().apart.unwrap().0, 4);
    assert_eq!(places.loose.len(), 1);
}

#[test]
fn deletes_only_merged_branches() {
    let (_sample, git) = open();
    // Merged into main, but the folder's own branch does not have it.
    git.write(&["branch", "tidy", "main"], None).unwrap();
    git.write(&["branch", "early", "main~1"], None).unwrap();
    git.write(&["branch", "spare", "passkeys"], None).unwrap();
    let places = look(&git);
    let offered = |name: &str| offers(&places, &Place::Branch(name.into()), &[]);
    assert!(matches!(offered("tidy").as_slice(), [Offer::Can { confirm: Some(_), .. }]));
    assert_eq!(offered("spare"), []);
    assert_eq!(offered("main"), []);

    let done = perform(&git, &Action::DeleteBranch { name: "early".into() }).unwrap();
    assert!(look(&git).branch("early").is_none());
    perform(&git, &done.undo.unwrap()).unwrap();
    assert!(look(&git).branch("early").unwrap().merged());

    let why = perform(&git, &Action::DeleteBranch { name: "tidy".into() }).unwrap_err();
    assert!(why.contains("not fully merged"), "{why}");
    assert!(perform(&git, &Action::DeleteBranch { name: "rate-limit".into() }).is_err());
    assert!(perform(&git, &Action::DeleteBranch { name: "-D".into() }).is_err());
    assert_eq!(look(&git).branches.len(), 6);
}

#[test]
fn removes_only_clean_worktrees() {
    let (sample, git) = open();
    let path = sample.repo().with_file_name("harbor-tidy");
    git.write(&["worktree", "add", "--quiet", "-b", "tidy", &path.display().to_string(), "main"], None).unwrap();
    let first = |places: &Places| {
        let tidy = places.home("tidy").unwrap();
        offers(places, &Place::Worktree(tidy.path.clone()), &["dist/".into()]).remove(0)
    };
    let places = look(&git);
    let Offer::Can { action, sentence, confirm: Some(_), .. } = first(&places) else { panic!() };
    assert!(sentence.contains("Files that git ignores go with it: dist/."), "{sentence}");

    std::fs::write(path.join("notes.md"), "keep me").unwrap();
    assert!(matches!(first(&look(&git)), Offer::Cannot(why) if why.contains("1 file")));
    let why = perform(&git, &action).unwrap_err();
    assert!(why.contains("modified or untracked files"), "{why}");
    assert_eq!(std::fs::read_to_string(path.join("notes.md")).unwrap(), "keep me");

    std::fs::remove_file(path.join("notes.md")).unwrap();
    perform(&git, &action).unwrap();
    assert!(!path.exists());
    let places = look(&git);
    assert!(places.home("tidy").is_none() && places.branch("tidy").is_some());

    let merging = places.home("rate-limit").unwrap().path.clone();
    assert!(matches!(&offers(&places, &Place::Worktree(merging.clone()), &[])[..], [Offer::Cannot(_)]));
    assert!(perform(&git, &Action::RemoveWorktree { path: merging }).is_err());
    assert_eq!(offers(&places, &Place::Worktree(places.worktrees[0].path.clone()), &[]), []);
}

#[test]
fn keeps_a_worktree_whose_commits_are_on_no_branch() {
    let (sample, git) = open();
    let path = sample.repo().with_file_name("harbor-try");
    git.write(&["worktree", "add", "--quiet", "--detach", &path.display().to_string(), "main"], None).unwrap();
    let there = Git::open(&path).unwrap();
    there.write(&["commit", "--quiet", "--allow-empty", "-m", "try"], None).unwrap();
    let places = look(&git);
    assert_eq!(places.loose[0].held.as_deref(), Some("harbor-try"));
    let place = places.worktrees.iter().find(|worktree| worktree.folder() == "harbor-try").unwrap();
    let offered = offers(&places, &Place::Worktree(place.path.clone()), &[]);
    assert!(matches!(&offered[..], [Offer::Cannot(why)] if why.contains("no branch holds")), "{offered:?}");
}

#[test]
fn reads_a_rebase_and_a_missing_folder() {
    let (sample, git) = open();
    let path = sample.repo().with_file_name("harbor-old");
    git.write(&["worktree", "add", "--quiet", "-b", "old", &path.display().to_string()], None).unwrap();
    let there = Git::open(&path).unwrap();
    std::fs::write(path.join("src/auth/session.ts"), "changed\n").unwrap();
    there.write(&["commit", "--quiet", "-a", "-m", "mine"], None).unwrap();
    assert!(there.write(&["rebase", "main"], None).is_err());
    let notes = texts(&look(&git));
    assert!(notes.iter().any(|note| note.starts_with("old is stopped in a rebase with")), "{notes:?}");

    std::fs::remove_dir_all(&path).unwrap();
    let notes = texts(&look(&git));
    assert!(notes.iter().any(|note| note.contains("harbor-old is gone")), "{notes:?}");
}

#[test]
fn reads_repositories_with_little_in_them() {
    let dir = tempfile::tempdir().unwrap();
    let git = Git { root: dir.path().to_path_buf() };
    git.write(&["init", "--quiet", "-b", "main"], None).unwrap();
    let places = look(&git);
    assert_eq!((places.worktrees.len(), places.branches.len(), places.notes().len()), (1, 0, 0));
}
