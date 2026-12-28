//! Splits a real change on disk into commits.

use std::collections::BTreeMap;
use std::path::Path;

use banyan_client::git::Git;
use banyan_client::read::split::{self, Group, Plan};
use banyan_client::sample::Sample;

const NOW: f64 = 1_780_000_000_000.0;

fn sample() -> (Sample, Git) {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    for (key, value) in [("user.name", "Mara Lind"), ("user.email", "mara@harbor.example"), ("core.autocrlf", "false")]
    {
        git.write(&["config", key, value], None).unwrap();
    }
    (sample, git)
}

/// Every file on disk outside `.git`, with its bytes.
fn disk(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.file_name().is_some_and(|name| name == ".git") {
                continue;
            }
            if path.is_dir() {
                folders.push(path);
            } else {
                found.insert(path.display().to_string(), std::fs::read(&path).unwrap());
            }
        }
    }
    found
}

fn trees(git: &Git) -> String {
    git.read(&["rev-parse", "HEAD^{tree}"]).unwrap().trim().to_owned()
}

fn sets(groups: &[Group]) -> Vec<Vec<usize>> {
    groups.iter().map(|group| group.pieces.clone()).collect()
}

fn paths(plan: &Plan, group: &Group) -> Vec<String> {
    group.pieces.iter().map(|&ix| plan.pieces[ix].path.clone()).collect()
}

/// The tree git itself would commit for what is on disk now.
fn expected(git: &Git) -> String {
    git.write(&["add", "--all"], None).unwrap();
    let tree = git.write(&["write-tree"], None).unwrap().trim().to_owned();
    git.write(&["reset", "--quiet"], None).unwrap();
    tree
}

#[test]
fn groups_the_sample_by_what_belongs_together() {
    let (_sample, git) = sample();
    let plan = split::plan(&git).unwrap();
    for group in &plan.groups {
        println!("{} | {} | {:?}", group.title, group.why, paths(&plan, group));
    }
    let with = |path: &str| plan.groups.iter().find(|group| paths(&plan, group).iter().any(|p| p == path)).unwrap();
    assert_eq!(
        paths(&plan, with("src/auth/legacy-token.ts")),
        ["src/auth/legacy-token.ts", "test/auth/legacy-token.test.ts"]
    );
    assert_eq!(paths(&plan, with("src/users/email.ts")), ["src/auth/password-login.ts", "src/users/email.ts"]);
    assert_eq!(with("src/users/email.ts").title, "refactor(users): move normalizeEmail to users/email");
    let passkeys = with("src/auth/passkeys.ts");
    let expected = ["package.json", "src/auth/passkey-routes.ts", "src/auth/passkeys.ts", "src/http/router.ts"];
    assert_eq!(paths(&plan, passkeys), expected);
    assert!(paths(&plan, with("test/auth/session.test.ts")).contains(&"src/auth/session.ts".to_owned()));
    assert_eq!(paths(&plan, with("docs/passkeys.md")), ["docs/passkeys.md"]);
    let spacing = &plan.groups[0];
    assert!(spacing.pieces.iter().all(|&ix| plan.pieces[ix].spacing));
    assert_eq!(paths(&plan, spacing), ["src/http/router.ts"]);
    assert!(plan.groups.iter().any(|group| group.title.ends_with("add left-pad")));
    assert_eq!((plan.branch.as_str(), &plan.refusal), ("passkeys", &None));
    assert_eq!(split::early(&plan, &sets(&plan.groups)), []);
}

#[test]
fn planning_leaves_no_trace() {
    let (sample, git) = sample();
    let count = || git.read(&["count-objects"]).unwrap();
    let index = || std::fs::read(sample.repo().join(".git/index")).unwrap();
    let before = (count(), index(), disk(&sample.repo()));
    let plan = split::plan(&git).unwrap();
    split::check(&git, &plan, &sets(&plan.groups)).unwrap();
    assert_eq!((count(), index(), disk(&sample.repo())), before);
}

#[test]
fn commits_the_groups_and_takes_them_back() {
    let (sample, git) = sample();
    let before = disk(&sample.repo());
    let status = git.read(&["status", "--porcelain"]).unwrap();
    let tree = expected(&git);
    let plan = split::plan(&git).unwrap();
    assert_eq!(plan.tree, tree);
    let done = split::commit(&git, &plan, &plan.groups).unwrap();
    assert_eq!(done.commits.len(), plan.groups.len());
    assert_eq!(trees(&git), tree);
    assert_eq!(disk(&sample.repo()), before);
    assert_eq!(git.read(&["status", "--porcelain"]).unwrap(), "");
    let log = git.read(&["log", "--reverse", "--format=%s|%an", &format!("{}..HEAD", done.before)]).unwrap();
    let titles: Vec<String> = plan.groups.iter().map(|group| format!("{}|Mara Lind", group.title)).collect();
    assert_eq!(log.lines().collect::<Vec<_>>(), titles);
    let first = git.read(&["show", "--format=", "-w", &done.commits[0].0]).unwrap();
    assert!(!first.contains("\n@@"), "the spacing commit changes nothing else: {first}");

    split::undo(&git, &done).unwrap();
    assert_eq!(git.read(&["rev-parse", "HEAD"]).unwrap().trim(), done.before);
    assert_eq!(git.read(&["status", "--porcelain"]).unwrap(), status);
    assert_eq!(disk(&sample.repo()), before);
    assert_eq!(split::plan(&git).unwrap(), plan);
}

#[test]
fn any_order_and_any_cut_gives_the_same_files() {
    let (sample, git) = sample();
    let before = disk(&sample.repo());
    let plan = split::plan(&git).unwrap();
    let mut groups: Vec<Group> = (0..plan.pieces.len())
        .rev()
        .map(|ix| Group { title: format!("piece {ix}"), why: String::new(), pieces: vec![ix] })
        .collect();
    // An empty group makes no commit.
    groups.insert(3, Group::default());
    let done = split::commit(&git, &plan, &groups).unwrap();
    assert_eq!(done.commits.len(), plan.pieces.len());
    assert_eq!(trees(&git), plan.tree);
    assert_eq!(disk(&sample.repo()), before);
}

#[test]
fn keeps_every_byte() {
    let (sample, git) = sample();
    let put = |path: &str, bytes: &[u8]| {
        let path = sample.repo().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    let long = |change: &str| {
        let line = |ix: usize| format!("line {}{}\r\n", ix % 4, if ix % 15 == 2 { change } else { "" });
        (0..60).map(line).collect::<String>()
    };
    put("odd/crlf.txt.ts", long("").as_bytes());
    put("odd/open.ts", b"one\ntwo\nthree");
    put("odd/closed.ts", b"one\ntwo\nthree\n");
    put("odd/latin.ts", b"a = '\xe9';\nb = 1;\n");
    put("odd/emptied.ts", b"gone\n");
    put("odd/image.bin", &[0, 1, 2, 255, 10, 13, 0]);
    put("odd/a name\twith \"marks\" \u{e9}.ts", b"x\n");
    git.write(&["add", "--all", "odd"], None).unwrap();
    git.write(&["commit", "--quiet", "-m", "odd files"], None).unwrap();

    put("odd/crlf.txt.ts", long(" changed").as_bytes());
    put("odd/open.ts", b"ONE\ntwo\nthree\nfour");
    put("odd/closed.ts", b"one\ntwo\n three");
    put("odd/latin.ts", b"a = '\xe8';\nb = 1;\nc = '\xff';\r\n");
    put("odd/emptied.ts", b"");
    put("odd/image.bin", &[0, 9, 2, 255, 10, 10, 0, 7]);
    put("odd/a name\twith \"marks\" \u{e9}.ts", b"x\ny");
    put("odd/new.crlf", b"a\r\nb\r\nc");
    put("odd/new-empty", b"");
    put("odd/new.bin", &[0, 200, 0, 10]);

    let before = disk(&sample.repo());
    let tree = expected(&git);
    let plan = split::plan(&git).unwrap();
    assert_eq!(plan.pieces.iter().filter(|piece| piece.path == "odd/crlf.txt.ts").count(), 4);
    let mut groups: Vec<Group> = (0..plan.pieces.len())
        .map(|ix| Group { title: format!("piece {ix}"), why: String::new(), pieces: vec![ix] })
        .collect();
    groups.rotate_left(7);
    split::check(&git, &plan, &sets(&groups)).unwrap();
    split::commit(&git, &plan, &groups).unwrap();
    assert_eq!(trees(&git), tree);
    assert_eq!(disk(&sample.repo()), before);
    assert_eq!(git.read(&["status", "--porcelain"]).unwrap(), "");
}

#[cfg(unix)]
#[test]
fn keeps_modes_and_links() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (sample, git) = sample();
    let run = |path: &str| {
        let path = sample.repo().join(path);
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    run("src/index.ts");
    run("src/auth/session.ts");
    std::fs::remove_file(sample.repo().join("README.md")).unwrap();
    symlink("docs/passkeys.md", sample.repo().join("README.md")).unwrap();
    let tree = expected(&git);
    let plan = split::plan(&git).unwrap();
    assert!(plan.pieces.iter().any(|piece| piece.path == "src/index.ts" && piece.note.is_some()));
    let groups: Vec<Group> = (0..plan.pieces.len())
        .rev()
        .map(|ix| Group { title: format!("piece {ix}"), why: String::new(), pieces: vec![ix] })
        .collect();
    split::commit(&git, &plan, &groups).unwrap();
    assert_eq!(trees(&git), tree);
}

#[test]
fn line_endings_the_repository_converts() {
    let (sample, git) = sample();
    git.write(&["config", "core.autocrlf", "true"], None).unwrap();
    let path = sample.repo().join("src/http/router.ts");
    let text = std::fs::read_to_string(&path).unwrap().replace('\n', "\r\n");
    std::fs::write(&path, &text).unwrap();
    let plan = split::plan(&git).unwrap();
    split::commit(&git, &plan, &plan.groups).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    assert!(!git.read(&["show", "HEAD:src/http/router.ts"]).unwrap().contains('\r'));
    assert_eq!(trees(&git), plan.tree);
}

#[test]
fn refuses_when_it_could_do_harm() {
    let (sample, git) = sample();
    let plan = split::plan(&git).unwrap();
    let head = git.read(&["rev-parse", "HEAD"]).unwrap();
    let refused = |git: &Git, plan: &Plan| split::commit(git, plan, &plan.groups).unwrap_err();

    let mut missing = plan.groups.clone();
    missing[1].pieces.clear();
    assert!(split::commit(&git, &plan, &missing).unwrap_err().contains("not in exactly one group"));
    let mut untitled = plan.groups.clone();
    untitled[1].title = " ".into();
    assert!(split::commit(&git, &plan, &untitled).unwrap_err().contains("Commit 2 has no title"));

    git.write(&["add", "package.json"], None).unwrap();
    assert!(refused(&git, &plan).contains("1 file is staged already"));
    assert!(split::plan(&git).unwrap().refusal.is_some());
    git.write(&["reset", "--quiet"], None).unwrap();

    let index = sample.repo().join("src/index.ts");
    let text = std::fs::read(&index).unwrap();
    std::fs::write(&index, "changed\n").unwrap();
    assert!(refused(&git, &plan).contains("The files changed"));
    std::fs::write(&index, text).unwrap();

    git.write(&["checkout", "--quiet", "--detach"], None).unwrap();
    assert!(refused(&git, &plan).contains("No branch is checked out"));
    git.write(&["checkout", "--quiet", "passkeys"], None).unwrap();

    git.write(&["config", "user.name", ""], None).unwrap();
    git.write(&["config", "user.email", ""], None).unwrap();
    assert!(refused(&git, &plan).contains("ident"), "git's own words are shown");
    assert_eq!(git.read(&["rev-parse", "HEAD"]).unwrap(), head);

    let merging = Git::open(sample.merging()).unwrap();
    assert!(split::plan(&merging).unwrap().refusal.unwrap().contains("A merge is not finished"));
}

#[test]
fn undo_stops_when_something_happened_since() {
    let (_sample, git) = sample();
    let plan = split::plan(&git).unwrap();
    let done = split::commit(&git, &plan, &plan.groups).unwrap();
    git.write(&["update-ref", "refs/remotes/origin/passkeys", &done.after], None).unwrap();
    assert!(split::undo(&git, &done).unwrap_err().contains("origin/passkeys already"));
    git.write(&["update-ref", "-d", "refs/remotes/origin/passkeys"], None).unwrap();
    git.write(&["commit", "--quiet", "--allow-empty", "-m", "later"], None).unwrap();
    assert!(split::undo(&git, &done).unwrap_err().contains("Something else happened"));
}

#[test]
fn a_name_used_too_early_is_told() {
    let (_sample, git) = sample();
    let plan = split::plan(&git).unwrap();
    let find = |path: &str| plan.pieces.iter().position(|piece| piece.path == path).unwrap();
    let (routes, keys) = (find("src/auth/passkey-routes.ts"), find("src/auth/passkeys.ts"));
    let early = split::early(&plan, &[vec![routes], vec![keys]]);
    assert_eq!(early[0], (0, 1, "createRegistrationOptions".to_owned()));
    assert_eq!(split::early(&plan, &[vec![keys], vec![routes]]), []);
}
