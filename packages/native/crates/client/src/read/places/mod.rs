//! Every place where work sits in a repository: worktrees, branches, stashes, and commits that no
//! branch holds any more.

mod act;
mod details;
mod loose;

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub use act::{Action, Done, Offer, offers, perform};
pub use details::{Commit, Details, commit_changes, details};
pub use loose::Loose;

use crate::git::Git;
use crate::model::Millis;

/// How far back the reflog is searched.
pub const DAYS: i64 = 14;
const DAY: i64 = 86_400;
/// Branches named one by one in the short list.
const NAMED: usize = 4;

/// One place, by a name that survives a reload.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Worktree(PathBuf),
    Branch(String),
    /// By commit, because `stash@{0}` moves when another stash is made.
    Stash(String),
    Loose(String),
}

/// What a worktree is stopped in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    Merge,
    Rebase,
    Pick,
    Revert,
    Bisect,
}

impl Busy {
    pub fn name(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::Pick => "cherry-pick",
            Self::Revert => "revert",
            Self::Bisect => "bisect",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Worktree {
    pub path: PathBuf,
    /// None when it is on a commit instead of a branch.
    pub branch: Option<String>,
    pub head: String,
    /// The one being read.
    pub here: bool,
    /// The repository's first folder, which git never removes.
    pub first: bool,
    pub locked: bool,
    /// Its folder no longer exists.
    pub missing: bool,
    pub changed: usize,
    pub conflicts: usize,
    pub busy: Option<Busy>,
    /// The newest of its last commit or checkout and its changed files, in seconds.
    pub last: Option<i64>,
    /// Why its files could not be read.
    pub failed: Option<String>,
}

impl Worktree {
    pub fn folder(&self) -> String {
        self.path
            .file_name()
            .map_or_else(|| self.path.display().to_string(), |name| name.to_string_lossy().into_owned())
    }

    pub fn name(&self) -> String {
        self.branch.clone().unwrap_or_else(|| self.folder())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    pub name: String,
    pub gone: bool,
    pub ahead: usize,
    pub behind: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    pub name: String,
    pub commit: String,
    /// Commits it has that the default branch does not, and the other way round.
    pub apart: Option<(usize, usize)>,
    pub upstream: Option<Upstream>,
    pub at: i64,
    pub author: String,
    pub subject: String,
    pub default: bool,
}

impl Branch {
    pub fn merged(&self) -> bool {
        !self.default && self.apart.is_some_and(|(ahead, _)| ahead == 0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    pub commit: String,
    /// What git calls it now, as in `stash@{0}`.
    pub label: String,
    pub message: String,
    pub branch: Option<String>,
    pub at: i64,
    pub files: Vec<String>,
    /// Holds files that were new, not only edits.
    pub untracked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Stuck,
    Unsaved,
    Info,
}

/// One line of the short list, with the place it is about.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub text: String,
    pub tone: Tone,
    pub place: Place,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places {
    /// Seconds. Ages are counted from here.
    pub now: i64,
    /// What branches are compared against.
    pub default: Option<String>,
    pub worktrees: Vec<Worktree>,
    pub branches: Vec<Branch>,
    pub stashes: Vec<Stash>,
    pub loose: Vec<Loose>,
    /// What could not be read, in words.
    pub unread: Vec<String>,
}

pub fn read(git: &Git, now: Millis) -> Result<Places, String> {
    let mut places = Places { now: (now / 1000.0) as i64, default: git.default_branch(), ..Default::default() };
    places.worktrees = worktrees(git)?;
    let default = places.default.clone();
    match branches(git, default.as_deref()) {
        Ok(found) => places.branches = found,
        Err(why) => places.unread.push(format!("Could not read the branches: {why}")),
    }
    match stashes(git) {
        Ok(found) => places.stashes = found,
        Err(why) => places.unread.push(format!("Could not read the stashes: {why}")),
    }
    match loose::read(git, places.now, &places.worktrees) {
        Ok(found) => places.loose = found,
        Err(why) => places.unread.push(format!("Could not read the reflog: {why}")),
    }
    Ok(places)
}

impl Places {
    pub fn worktree(&self, path: &Path) -> Option<&Worktree> {
        self.worktrees.iter().find(|worktree| worktree.path == path)
    }

    pub fn branch(&self, name: &str) -> Option<&Branch> {
        self.branches.iter().find(|branch| branch.name == name)
    }

    pub fn stash(&self, commit: &str) -> Option<&Stash> {
        self.stashes.iter().find(|stash| stash.commit == commit)
    }

    pub fn left(&self, commit: &str) -> Option<&Loose> {
        self.loose.iter().find(|loose| loose.commit == commit)
    }

    pub fn has(&self, place: &Place) -> bool {
        match place {
            Place::Worktree(path) => self.worktree(path).is_some(),
            Place::Branch(name) => self.branch(name).is_some(),
            Place::Stash(commit) => self.stash(commit).is_some(),
            Place::Loose(commit) => self.left(commit).is_some(),
        }
    }

    /// Where a branch is checked out.
    pub fn home(&self, branch: &str) -> Option<&Worktree> {
        self.worktrees.iter().find(|worktree| worktree.branch.as_deref() == Some(branch))
    }

    pub fn ago(&self, at: i64) -> String {
        ago(self.now - at)
    }

    /// What to look at first, the most stuck on top.
    pub fn notes(&self) -> Vec<Note> {
        let mut notes = Vec::new();
        for worktree in &self.worktrees {
            let place = Place::Worktree(worktree.path.clone());
            let name = worktree.name();
            if worktree.missing {
                let text = format!("The folder of {name} is gone, but git still lists its worktree");
                notes.push(Note { text, tone: Tone::Info, place });
                continue;
            }
            let Some(busy) = worktree.busy else { continue };
            let text = match worktree.conflicts {
                0 => format!("{name} is in the middle of a {}", busy.name()),
                count => format!("{name} is stopped in a {} with {}", busy.name(), count_of(count, "conflict")),
            };
            notes.push(Note { text, tone: Tone::Stuck, place });
        }
        for worktree in self.worktrees.iter().filter(|worktree| worktree.changed > 0 && worktree.busy.is_none()) {
            let files = count_of(worktree.changed, "file");
            let text = if worktree.here {
                format!("{files} not committed here")
            } else {
                format!("{files} not committed in {}", worktree.folder())
            };
            notes.push(Note { text, tone: Tone::Unsaved, place: Place::Worktree(worktree.path.clone()) });
        }
        let lost: Vec<&Loose> = self.loose.iter().filter(|loose| loose.newer.is_none()).collect();
        if let Some(first) = lost.first() {
            let commits = count_of(lost.iter().map(|loose| loose.count).sum(), "commit");
            let text = format!("{commits} on no branch, the newest from {}", self.ago(first.at));
            notes.push(Note { text, tone: Tone::Unsaved, place: Place::Loose(first.commit.clone()) });
        }
        if let (Some(first), Some(last)) = (self.stashes.first(), self.stashes.last()) {
            let text = match self.stashes.len() {
                1 => format!("1 stash from {}", self.ago(first.at)),
                count => format!("{count} stashes, the oldest from {}", self.ago(last.at)),
            };
            notes.push(Note { text, tone: Tone::Unsaved, place: Place::Stash(first.commit.clone()) });
        }
        self.ahead_notes(&mut notes);
        notes
    }

    fn ahead_notes(&self, notes: &mut Vec<Note>) {
        let Some(default) = &self.default else { return };
        let ahead: Vec<(&Branch, usize)> = self
            .branches
            .iter()
            .filter(|branch| !branch.default && self.home(&branch.name).is_none_or(|home| home.busy.is_none()))
            .filter_map(|branch| branch.apart.filter(|apart| apart.0 > 0).map(|apart| (branch, apart.0)))
            .collect();
        for (branch, count) in ahead.iter().take(NAMED) {
            let gone = branch.upstream.as_ref().is_some_and(|upstream| upstream.gone);
            let lost = if gone { ", and its remote branch is gone" } else { "" };
            let text = format!("{} has {} that {default} does not{lost}", branch.name, count_of(*count, "commit"));
            notes.push(Note { text, tone: Tone::Info, place: Place::Branch(branch.name.clone()) });
        }
        let rest = ahead.len().saturating_sub(NAMED);
        if let Some((next, _)) = ahead.get(NAMED) {
            let text = match rest {
                1 => format!("1 more branch has commits that {default} does not"),
                _ => format!("{rest} more branches have commits that {default} does not"),
            };
            notes.push(Note { text, tone: Tone::Info, place: Place::Branch(next.name.clone()) });
        }
    }
}

/// "3 files", "1 file".
pub fn count_of(count: usize, one: &str) -> String {
    match (count, one) {
        (1, _) => format!("1 {one}"),
        (_, "branch" | "stash") => format!("{count} {one}es"),
        _ => format!("{count} {one}s"),
    }
}

pub fn ago(seconds: i64) -> String {
    let (count, unit) = match seconds {
        ..90 => return "just now".into(),
        ..5_400 => ((seconds + 30) / 60, "minute"),
        ..129_600 => ((seconds + 1_800) / 3_600, "hour"),
        ..1_209_600 => ((seconds + DAY / 2) / DAY, "day"),
        ..5_184_000 => (seconds / (7 * DAY), "week"),
        ..63_072_000 => (seconds / (30 * DAY), "month"),
        _ => (seconds / (365 * DAY), "year"),
    };
    format!("{} ago", count_of(count as usize, unit))
}

/// Git calls a folder clean when only ignored files are left, and deletes those with it.
fn ignored_note(ignored: &[String]) -> String {
    let Some(first) = ignored.first() else { return String::new() };
    let second = ignored.get(1).map(|name| format!(", {name}")).unwrap_or_default();
    let more = match ignored.len().saturating_sub(2) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    format!(" Files that git ignores go with it: {first}{second}{more}.")
}

/// Enough of a hash to recognise it.
pub fn short(commit: &str) -> &str {
    commit.get(..8).unwrap_or(commit)
}

fn worktrees(git: &Git) -> Result<Vec<Worktree>, String> {
    let mut found = listed(&git.read(&["worktree", "list", "--porcelain"])?);
    let root = real(&git.root);
    for worktree in &mut found {
        worktree.here = real(&worktree.path) == root;
        worktree.missing = !worktree.path.is_dir();
    }
    let work = std::sync::Mutex::new(found.iter_mut().filter(|worktree| !worktree.missing));
    // Each needs a walk over its files, which mostly waits for the disk.
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let next = work.lock().ok().and_then(|mut rest| rest.next());
                    let Some(worktree) = next else { return };
                    if let Err(why) = look(worktree) {
                        worktree.failed = Some(why);
                    }
                }
            });
        }
    });
    found.sort_by_key(|worktree| (!worktree.here, std::cmp::Reverse(worktree.last)));
    Ok(found)
}

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn listed(text: &str) -> Vec<Worktree> {
    let mut found: Vec<Worktree> = Vec::new();
    let mut bare = false;
    for line in text.lines() {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if key == "worktree" {
            found.push(Worktree { path: PathBuf::from(value), first: found.is_empty(), ..Default::default() });
            continue;
        }
        let Some(worktree) = found.last_mut() else { continue };
        match key {
            "HEAD" => worktree.head = value.to_owned(),
            "branch" => worktree.branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).to_owned()),
            "locked" => worktree.locked = true,
            "bare" => bare = true,
            _ => {}
        }
    }
    // Git only marks the first entry as bare, and it has no files to look at.
    if bare {
        found.remove(0);
    }
    found
}

fn look(worktree: &mut Worktree) -> Result<(), String> {
    let git = Git { root: worktree.path.clone() };
    let status = git.read(&["status", "--porcelain", "-z", "--untracked-files=all"])?;
    let files = changed(&status);
    worktree.changed = files.len();
    worktree.conflicts = files.iter().filter(|(code, _)| conflicted(code)).count();

    let dir = PathBuf::from(git.read(&["rev-parse", "--absolute-git-dir"])?.trim_end_matches(['\r', '\n']));
    worktree.busy = busy(&dir);
    if worktree.busy == Some(Busy::Rebase) && worktree.branch.is_none() {
        worktree.branch = ["rebase-merge/head-name", "rebase-apply/head-name"]
            .iter()
            .find_map(|name| std::fs::read_to_string(dir.join(name)).ok())
            .and_then(|name| name.trim().strip_prefix("refs/heads/").map(str::to_owned));
    }
    let moved = git.read(&["log", "-g", "-1", "--no-show-signature", "--date=unix", "--format=%gd", "HEAD"]);
    let commit = git.read(&["log", "-1", "--no-show-signature", "--format=%ct"]);
    let moved = moved.ok().and_then(|text| entry_time(text.trim()));
    let commit = commit.ok().and_then(|text| text.trim().parse().ok());
    // Enough files to tell when somebody last worked here.
    let touched = files.iter().take(400).filter_map(|(_, path)| modified(&worktree.path.join(path))).max();
    worktree.last = [moved, commit, touched].into_iter().flatten().max();
    Ok(())
}

/// The state code and path of every changed file.
fn changed(status: &str) -> Vec<(&str, &str)> {
    let mut files = Vec::new();
    let mut parts = status.split('\0');
    while let Some(part) = parts.next() {
        let (Some(code), Some(path)) = (part.get(..2), part.get(3..)) else { continue };
        if code.contains(['R', 'C']) {
            // The old name follows as its own part.
            parts.next();
        }
        files.push((code, path));
    }
    files
}

fn conflicted(code: &str) -> bool {
    code.contains('U') || code == "AA" || code == "DD"
}

fn busy(dir: &Path) -> Option<Busy> {
    // A rebase that stops also leaves a CHERRY_PICK_HEAD, so it is asked first.
    [
        ("rebase-merge", Busy::Rebase),
        ("rebase-apply", Busy::Rebase),
        ("MERGE_HEAD", Busy::Merge),
        ("CHERRY_PICK_HEAD", Busy::Pick),
        ("REVERT_HEAD", Busy::Revert),
        ("BISECT_LOG", Busy::Bisect),
    ]
    .into_iter()
    .find(|(name, _)| dir.join(name).exists())
    .map(|(_, busy)| busy)
}

fn modified(path: &Path) -> Option<i64> {
    let time = std::fs::symlink_metadata(path).ok()?.modified().ok()?;
    i64::try_from(time.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()
}

/// The time in `HEAD@{1780000000}`.
fn entry_time(entry: &str) -> Option<i64> {
    entry.rsplit_once("@{")?.1.strip_suffix('}')?.parse().ok()
}

fn branches(git: &Git, default: Option<&str>) -> Result<Vec<Branch>, String> {
    const FIELDS: &str = "--format=%(refname)%00%(objectname)%00%(committerdate:unix)%00%(authorname)%00\
        %(contents:subject)%00%(upstream:short)%00%(upstream:track)";
    let sorted = ["for-each-ref", "--sort=-committerdate"];
    let counted = default.and_then(|default| {
        let format = format!("{FIELDS}%00%(ahead-behind:{default})");
        git.read(&[sorted[0], sorted[1], &format, "refs/heads"]).ok()
    });
    let text = match counted {
        Some(text) => text,
        None => git.read(&[sorted[0], sorted[1], FIELDS, "refs/heads"])?,
    };
    let mut branches: Vec<Branch> = text.lines().filter_map(|line| branch(line, default)).collect();
    if let Some(default) = default {
        // Git before 2.41 cannot count in one go.
        for branch in branches.iter_mut().filter(|branch| branch.apart.is_none()) {
            let range = format!("{}...{default}", branch.commit);
            let counts = git.read(&["rev-list", "--left-right", "--count", &range]);
            branch.apart = counts.ok().and_then(|text| pair(&text));
        }
    }
    Ok(branches)
}

fn pair(text: &str) -> Option<(usize, usize)> {
    let mut counts = text.split_whitespace().map(|count| count.parse().ok());
    Some((counts.next()??, counts.next()??))
}

fn branch(line: &str, default: Option<&str>) -> Option<Branch> {
    let mut fields = line.split('\0');
    let mut next = || fields.next();
    let name = next()?.strip_prefix("refs/heads/")?.to_owned();
    let commit = next()?.to_owned();
    let at = next()?.parse().unwrap_or_default();
    let author = next()?.to_owned();
    let subject = next()?.to_owned();
    let (upstream, track) = (next()?.to_owned(), next()?);
    let upstream = (!upstream.is_empty()).then(|| {
        let count = |word: &str| {
            let rest = track.split_once(word).map(|(_, rest)| rest.trim_start())?;
            rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
        };
        Upstream {
            name: upstream,
            gone: track.contains("gone"),
            ahead: count("ahead").unwrap_or(0),
            behind: count("behind").unwrap_or(0),
        }
    });
    let apart = next().and_then(pair);
    let default = default.is_some_and(|default| default.strip_prefix("origin/").unwrap_or(default) == name);
    Some(Branch { name, commit, apart, upstream, at, author, subject, default })
}

fn stashes(git: &Git) -> Result<Vec<Stash>, String> {
    let text = git.read(&["stash", "list", "--no-show-signature", "--format=%H%x00%ct%x00%P%x00%gs"])?;
    let mut found = Vec::new();
    for (ix, line) in text.lines().enumerate() {
        let mut fields = line.splitn(4, '\0');
        let (Some(commit), Some(at), Some(parents), Some(said)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let parents: Vec<&str> = parents.split(' ').collect();
        let Some(base) = parents.first() else { continue };
        let mut names = git.read(&["diff", "--name-only", "-z", "--no-renames", base, commit])?;
        let untracked = parents.get(2);
        if let Some(untracked) = untracked {
            names.push_str(&git.read(&["ls-tree", "-r", "-z", "--name-only", untracked])?);
        }
        let (branch, message) = stash_name(said);
        found.push(Stash {
            commit: commit.to_owned(),
            label: format!("stash@{{{ix}}}"),
            message,
            branch,
            at: at.parse().unwrap_or_default(),
            files: names.split('\0').filter(|name| !name.is_empty()).map(str::to_owned).collect(),
            untracked: untracked.is_some(),
        });
    }
    Ok(found)
}

/// Splits `On main: words` and `WIP on main: 1a2b3c4 subject` into the branch and the words.
fn stash_name(said: &str) -> (Option<String>, String) {
    let split = |rest: &str| rest.split_once(": ").map(|(branch, words)| (branch.to_owned(), words.to_owned()));
    let known = |branch: String| (branch != "(no branch)").then_some(branch);
    if let Some((branch, words)) = said.strip_prefix("On ").and_then(split) {
        return (known(branch), words);
    }
    if let Some((branch, words)) = said.strip_prefix("WIP on ").and_then(split) {
        let subject = words.split_once(' ').map_or(words.as_str(), |(_, subject)| subject);
        return (known(branch), format!("Unnamed, on top of \"{subject}\""));
    }
    (None, said.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_ages_in_words() {
        let said = [-5, 80, 120, 3 * 3_600, 26 * 3_600, 3 * DAY, 20 * DAY, 90 * DAY, 900 * DAY].map(ago);
        assert_eq!(
            said,
            [
                "just now",
                "just now",
                "2 minutes ago",
                "3 hours ago",
                "26 hours ago",
                "3 days ago",
                "2 weeks ago",
                "3 months ago",
                "2 years ago"
            ]
        );
    }

    #[test]
    fn reads_worktree_lists() {
        let text = "worktree /r/repo.git\nbare\n\nworktree /r/a b\nHEAD 12\nbranch refs/heads/x/y\nlocked why\n\nworktree /r/c\nHEAD 34\ndetached\n";
        let found = listed(text);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].name().as_str(), found[0].locked, found[0].first), ("x/y", true, false));
        assert_eq!((found[1].name().as_str(), found[1].branch.as_deref()), ("c", None));
    }

    #[test]
    fn counts_a_renamed_file_once() {
        let files = changed("R  new.rs\0old.rs\0UU both.rs\0?? \u{e9}t\u{e9}.txt\0");
        assert_eq!(files, [("R ", "new.rs"), ("UU", "both.rs"), ("??", "été.txt")]);
        assert_eq!(files.iter().filter(|(code, _)| conflicted(code)).count(), 1);
    }

    #[test]
    fn reads_branch_lines() {
        let line = "refs/heads/a\0c1\0170\0Mara\0fix: it\0origin/a\0[ahead 2, behind 13]\x004 5";
        let found = branch(line, Some("origin/main")).unwrap();
        assert_eq!(found.apart, Some((4, 5)));
        let upstream = found.upstream.unwrap();
        assert_eq!((upstream.ahead, upstream.behind, upstream.gone), (2, 13, false));
        let main = branch("refs/heads/main\0c1\0170\0M\0s\0origin/main\0[gone]", Some("origin/main")).unwrap();
        assert!(main.default && main.apart.is_none() && main.upstream.unwrap().gone);
    }

    #[test]
    fn names_stashes() {
        assert_eq!(stash_name("On a: b: c"), (Some("a".into()), "b: c".into()));
        assert_eq!(stash_name("WIP on a: 12ab fix: x").1, "Unnamed, on top of \"fix: x\"");
        assert_eq!(stash_name("On (no branch): b"), (None, "b".into()));
    }
}
