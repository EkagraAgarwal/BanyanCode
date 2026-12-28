//! What one place holds: its commits and its changed files.

use super::{Place, Places, conflicted};
use crate::change::{self, FileChange};
use crate::git::{Git, Scope};

/// A longer list helps nobody decide, and the count is shown anyway.
const COMMITS: &str = "200";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub subject: String,
    pub author: String,
    pub at: i64,
    /// The default branch has the same change under another hash.
    pub copied: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub commits: Vec<Commit>,
    pub files: Vec<FileChange>,
    /// Paths git stopped on.
    pub conflicts: Vec<String>,
    /// Files in a worktree that git ignores, which go away with its folder. Folders end in a slash.
    pub ignored: Vec<String>,
    /// What could not be read, in words.
    pub unread: Vec<String>,
}

pub fn details(git: &Git, places: &Places, place: &Place) -> Result<Details, String> {
    let gone = || "This place is no longer there.".to_owned();
    match place {
        Place::Worktree(path) => {
            let worktree = places.worktree(path).ok_or_else(gone)?;
            if worktree.missing {
                return Ok(Details::default());
            }
            worktree_details(&Git { root: path.clone() }, places)
        }
        Place::Branch(name) => {
            let branch = places.branch(name).ok_or_else(gone)?;
            let Some(default) = &places.default else { return Ok(Details::default()) };
            let files = git.read(&with(&[&format!("{default}...{}", branch.commit)]))?;
            let commits = ahead(git, default, &branch.commit)?;
            Ok(Details { commits, files: change::parse(&files), ..Default::default() })
        }
        Place::Stash(commit) => {
            let stash = places.stash(commit).ok_or_else(gone)?;
            let mut files = change::parse(&git.read(&with(&[&format!("{commit}^1"), commit]))?);
            if stash.untracked {
                files.extend(git.commit_changes(&format!("{commit}^3"))?);
            }
            Ok(Details { files, ..Default::default() })
        }
        Place::Loose(commit) => {
            places.left(commit).ok_or_else(gone)?;
            let commits = log(git, &[commit, "--not", "--branches", "--remotes", "--tags"])?;
            let base = commits.last().map(|first| format!("{}^1", first.hash));
            let files = match base.filter(|base| git.read(&["rev-parse", "--verify", "--quiet", base]).is_ok()) {
                Some(base) => change::parse(&git.read(&with(&[&base, commit]))?),
                None => git.commit_changes(commit)?,
            };
            Ok(Details { commits, files, ..Default::default() })
        }
    }
}

/// The files of one commit in a list.
pub fn commit_changes(git: &Git, commit: &str) -> Result<Vec<FileChange>, String> {
    git.commit_changes(commit)
}

fn worktree_details(git: &Git, places: &Places) -> Result<Details, String> {
    let mut found = Details::default();
    let head = git.read(&["rev-parse", "HEAD"]);
    if let (Some(default), Ok(head)) = (&places.default, &head) {
        match ahead(git, default, head.trim()) {
            Ok(commits) => found.commits = commits,
            Err(why) => found.unread.push(format!("Could not read its commits: {why}")),
        }
    }
    let status = git.read(&["status", "--porcelain", "-z", "--ignored", "--untracked-files=normal"])?;
    for (code, path) in super::changed(&status) {
        if code == "!!" {
            found.ignored.push(path.to_owned());
        } else if conflicted(code) {
            found.conflicts.push(path.to_owned());
        }
    }
    match git.changes(Scope::Uncommitted) {
        Ok(files) => found.files = files,
        Err(why) => found.unread.push(format!("Could not read its files: {why}")),
    }
    // While a merge is stopped, git lists the same file twice: a bare mention, then its changes.
    found.files.retain(|file| !file.path.is_empty());
    Ok(found)
}

fn with<'a>(range: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--no-textconv"];
    args.extend(["--src-prefix=a/", "--dst-prefix=b/", "-M"]);
    args.extend(range);
    args.push("--");
    args
}

fn ahead(git: &Git, default: &str, commit: &str) -> Result<Vec<Commit>, String> {
    log(git, &["--right-only", "--cherry-mark", &format!("{default}...{commit}")])
}

fn log(git: &Git, range: &[&str]) -> Result<Vec<Commit>, String> {
    let mut args = vec!["log", "--no-show-signature", "-n", COMMITS, "--format=%H%x00%an%x00%ct%x00%m%x00%s"];
    args.extend(range);
    args.push("--");
    let text = git.read(&args)?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(5, '\0');
            let mut next = || fields.next().map(str::to_owned);
            let (hash, author, at) = (next()?, next()?, next()?.parse().ok()?);
            let copied = next()? == "=";
            Some(Commit { hash, subject: next()?, author, at, copied })
        })
        .collect())
}
