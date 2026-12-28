//! Commits that only the reflog still knows.

use std::collections::{HashMap, HashSet};

use super::{DAY, DAYS, Worktree, entry_time};
use crate::git::Git;

/// More entries than this in two weeks only come from a machine, and the newest matter most.
const ENTRIES: &str = "20000";
/// Hashes per command, so the line stays under the limit Windows has.
const CHUNK: usize = 400;

/// The last of a run of commits that no branch, tag or remote branch holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loose {
    pub commit: String,
    pub subject: String,
    pub author: String,
    pub at: i64,
    /// This one and the ones under it that nothing else holds.
    pub count: usize,
    /// What moved the branch away from it, in words.
    pub why: Option<String>,
    /// The branch that has a commit with the same author and time, as an amend or a rebase leaves it.
    pub newer: Option<String>,
    /// The folder that has it checked out.
    pub held: Option<String>,
}

struct Entry<'a> {
    commit: &'a str,
    of: &'a str,
    said: &'a str,
}

struct Found {
    parents: Vec<String>,
    author: String,
    written: String,
    at: i64,
    subject: String,
}

pub(super) fn read(git: &Git, now: i64, worktrees: &[Worktree]) -> Result<Vec<Loose>, String> {
    let since = now - DAYS * DAY;
    let format = "--format=%H%x00%gd%x00%gs";
    let log = git.read(&["log", "-g", "--all", "--no-show-signature", "--date=unix", "-n", ENTRIES, format])?;
    let entries: Vec<Entry> = log.lines().filter_map(|line| entry(line, since)).collect();
    let mut seen = HashSet::new();
    let commits: Vec<&str> = entries
        .iter()
        .map(|entry| entry.commit)
        .chain(worktrees.iter().filter(|w| w.branch.is_none() && !w.head.starts_with("0000")).map(|w| w.head.as_str()))
        .filter(|commit| seen.insert(*commit))
        .collect();
    let mut found: HashMap<String, Found> = HashMap::new();
    for chunk in commits.chunks(CHUNK) {
        let mut args = vec!["log", "--no-show-signature", "--ignore-missing"];
        args.push("--format=%H%x00%P%x00%an%x00%at%x00%ct%x00%s");
        args.extend(chunk);
        args.extend(["--not", "--branches", "--remotes", "--tags", "--"]);
        found.extend(git.read(&args)?.lines().filter_map(commit));
    }
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let newer = rewritten(git, since)?;
    let under: HashSet<&String> = found.values().flat_map(|commit| &commit.parents).collect();
    let mut loose: Vec<Loose> = found
        .iter()
        .filter(|(hash, _)| !under.contains(hash))
        .map(|(hash, commit)| Loose {
            commit: hash.clone(),
            subject: commit.subject.clone(),
            author: commit.author.clone(),
            at: commit.at,
            count: reach(&found, hash).len(),
            why: why(&entries, hash),
            newer: newer.get(&(commit.written.clone(), commit.author.clone())).cloned(),
            held: worktrees
                .iter()
                .find(|worktree| worktree.branch.is_none() && reach(&found, &worktree.head).contains(hash.as_str()))
                .map(Worktree::folder),
        })
        .collect();
    loose.sort_by(|a, b| (a.newer.is_some(), b.at, &a.commit).cmp(&(b.newer.is_some(), a.at, &b.commit)));
    Ok(loose)
}

fn entry(line: &str, since: i64) -> Option<Entry<'_>> {
    let mut fields = line.splitn(3, '\0');
    let (commit, name, said) = (fields.next()?, fields.next()?, fields.next()?);
    let of = name.rsplit_once("@{")?.0;
    // Stashes have their own list, and the first worktree's HEAD comes up under two names.
    let skip = of == "stash" || of == "refs/stash" || of.starts_with("main-worktree/");
    (!skip && entry_time(name)? >= since).then_some(Entry { commit, of, said })
}

fn commit(line: &str) -> Option<(String, Found)> {
    let mut fields = line.splitn(6, '\0');
    let mut next = || fields.next();
    let hash = next()?.to_owned();
    let parents = next()?.split(' ').filter(|parent| !parent.is_empty()).map(str::to_owned).collect();
    let (author, written) = (next()?.to_owned(), next()?.to_owned());
    let at = next()?.parse().ok()?;
    Some((hash, Found { parents, author, written, at, subject: next()?.to_owned() }))
}

/// The commits known here that a commit stands on, itself included.
fn reach<'a>(found: &'a HashMap<String, Found>, from: &str) -> HashSet<&'a str> {
    let mut reached = HashSet::new();
    let mut open: Vec<&str> = vec![from];
    while let Some(next) = open.pop() {
        let Some((hash, commit)) = found.get_key_value(next) else { continue };
        if reached.insert(hash.as_str()) {
            open.extend(commit.parents.iter().map(String::as_str));
        }
    }
    reached
}

/// Amends and rebases keep who wrote a commit and when, so that pair finds the newer version.
fn rewritten(git: &Git, since: i64) -> Result<HashMap<(String, String), String>, String> {
    let since = format!("--since=@{since}");
    let refs = ["--source", "--branches", "--remotes", "--tags", "--format=%at%x00%an%x00%S", "-n", ENTRIES];
    let mut args = vec!["log", "--no-show-signature", since.as_str()];
    args.extend(refs);
    let text = git.read(&args)?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\0');
            let (at, author, name) = (fields.next()?, fields.next()?, fields.next()?);
            let name = ["refs/heads/", "refs/remotes/", "refs/tags/"]
                .iter()
                .find_map(|kind| name.strip_prefix(kind))
                .unwrap_or(name);
            Some(((at.to_owned(), author.to_owned()), name.to_owned()))
        })
        .collect())
}

/// Entries come newest first for each name, so the one before a commit's own entry moved away from it.
fn why(entries: &[Entry], commit: &str) -> Option<String> {
    let after = entries
        .windows(2)
        .find(|pair| pair[1].commit == commit && pair[0].commit != commit && pair[0].of == pair[1].of)?;
    let (of, said) = (after[0].of, after[0].said);
    let head = of == "HEAD" || of.ends_with("/HEAD");
    let on = if head { String::new() } else { format!(" of {of}") };
    if said.starts_with("commit (amend)") {
        return Some(format!("Replaced by an amend{on}"));
    }
    if said.starts_with("reset:") {
        return Some(format!("Left behind by a reset{on}"));
    }
    if said.starts_with("rebase") {
        return Some(format!("Left behind by a rebase{on}"));
    }
    if let Some(to) = said.strip_prefix("checkout: moving from ").and_then(|said| said.rsplit_once(" to ")) {
        return Some(format!("Left behind when the folder moved to {}", to.1));
    }
    None
}
