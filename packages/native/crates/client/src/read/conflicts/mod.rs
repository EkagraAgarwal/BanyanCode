//! Reads merge conflicts: where git stopped, what each side did to the common ancestor and who did
//! it, and what the file becomes with the choices made so far.

pub mod kinds;
pub mod lines;
pub mod marks;

use std::ops::Range;
use std::path::PathBuf;

use crate::change::{self, LineKind};
use crate::git::Git;
use crate::model::Millis;
use lines::{Row, ancestor, change as change_rows, locate, matches};
use marks::{Sides, bare, left_over, parse};

/// Files beyond this are left to an editor.
const LARGEST: usize = 2_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    Patch,
    Stash,
    /// Files are unmerged, but git keeps no note of what was going on.
    Unknown,
}

/// A commit, as far as a heading needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub commit: String,
    pub subject: String,
    pub author: String,
    /// Seconds since 1970.
    pub time: i64,
}

impl Origin {
    /// "feat: slow down, Theo, 1 day ago".
    pub fn words(&self, now: Millis) -> String {
        format!("{}, {}, {}", self.subject, self.author, ago(self.time as f64 * 1000.0, now))
    }
}

/// "3 hours ago", "1 day ago".
pub fn ago(then: Millis, now: Millis) -> String {
    let minutes = ((now - then) / 60_000.0).max(0.0) as u64;
    let (count, unit) = match minutes {
        0 => return "just now".to_owned(),
        1..60 => (minutes, "minute"),
        60..1440 => (minutes / 60, "hour"),
        1440..86_400 => (minutes / 1440, "day"),
        86_400..525_600 => (minutes / 43_200, "month"),
        _ => (minutes / 525_600, "year"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}

/// How to find out which commit a side's lines came from.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    /// Commits after `from`, up to `to`.
    Range {
        from: String,
        to: String,
    },
    /// Everything on this side is this one commit.
    One(Origin),
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Side {
    /// "On main", "From the stash".
    pub title: String,
    /// "main", "the stash": for buttons and sentences.
    pub name: String,
    source: Source,
}

impl Side {
    fn new(title: String, name: String, source: Source) -> Self {
        Self { title, name, source }
    }
}

/// A file git could not merge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unmerged {
    pub path: String,
    /// Mode and object of the common ancestor, ours and theirs.
    stages: [Option<(String, String)>; 3],
}

/// A worktree where git stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub git: Git,
    pub operation: Operation,
    /// "Merging main into rate-limit".
    pub headline: String,
    pub ours: Side,
    pub theirs: Side,
    pub files: Vec<Unmerged>,
}

impl Place {
    /// The command that ends the operation once every file is resolved.
    pub fn finish(&self) -> Option<&'static str> {
        match self.operation {
            Operation::Merge => Some("git merge --continue"),
            Operation::Rebase => Some("git rebase --continue"),
            Operation::CherryPick => Some("git cherry-pick --continue"),
            Operation::Revert => Some("git revert --continue"),
            Operation::Patch => Some("git am --continue"),
            Operation::Stash | Operation::Unknown => None,
        }
    }
}

fn line_of(text: String) -> String {
    text.trim().to_owned()
}

/// Every worktree of the repository with unmerged files, or with an operation that only waits to be finished.
pub fn find(git: &Git) -> Result<Vec<Place>, String> {
    let list = git.read(&["worktree", "list", "--porcelain"])?;
    let mut places: Vec<Place> = list
        .split("\n\n")
        .filter(|entry| !entry.lines().any(|line| line == "bare" || line.starts_with("prunable")))
        .filter_map(|entry| entry.lines().next()?.strip_prefix("worktree "))
        .filter_map(|root| look(Git { root: PathBuf::from(root) }).ok().flatten())
        .collect();
    places.sort_by_key(|place| place.files.is_empty());
    Ok(places)
}

fn unmerged(git: &Git) -> Result<Vec<Unmerged>, String> {
    let mut files: Vec<Unmerged> = Vec::new();
    for entry in git.read(&["ls-files", "--unmerged", "-z"])?.split('\0') {
        let Some((facts, path)) = entry.split_once('\t') else { continue };
        let mut facts = facts.split(' ');
        let (Some(mode), Some(object), Some(stage)) = (facts.next(), facts.next(), facts.next()) else { continue };
        let Some(slot) = stage.parse::<usize>().ok().and_then(|stage| stage.checked_sub(1)).filter(|ix| *ix < 3) else {
            continue;
        };
        if files.last().is_none_or(|file| file.path != path) {
            files.push(Unmerged { path: path.to_owned(), stages: Default::default() });
        }
        if let Some(file) = files.last_mut() {
            file.stages[slot] = Some((mode.to_owned(), object.to_owned()));
        }
    }
    Ok(files)
}

fn look(git: Git) -> Result<Option<Place>, String> {
    let files = unmerged(&git)?;
    let folder = PathBuf::from(line_of(git.read(&["rev-parse", "--absolute-git-dir"])?));
    let note = |name: &str| std::fs::read_to_string(folder.join(name)).ok().map(line_of);
    let has = |name: &str| folder.join(name).exists();
    let commit = |revision: &str| {
        git.read(&["rev-parse", "--verify", "--quiet", &format!("{revision}^{{commit}}")]).ok().map(line_of)
    };
    let short = |object: &str| object.get(..8).unwrap_or(object).to_owned();
    // A branch name says more than a commit, when one points there.
    let name_of = |object: &str| {
        let args = ["for-each-ref", "--points-at", object, "--format=%(refname:short)", "refs/heads", "refs/remotes"];
        let names = git.read(&args).unwrap_or_default();
        names.lines().next().map_or_else(|| short(object), str::to_owned)
    };
    let head = commit("HEAD");
    let branch = git
        .read(&["symbolic-ref", "--short", "--quiet", "HEAD"])
        .map(line_of)
        .unwrap_or_else(|_| head.as_deref().map_or_else(|| "this branch".to_owned(), short));
    let range = |other: Option<String>| {
        let found =
            other.and_then(|other| Some((git.read(&["merge-base", head.as_deref()?, &other]).ok()?, head.clone()?)));
        found.map_or(Source::Unknown, |(from, to)| Source::Range { from: line_of(from), to })
    };
    let one = |object: &str| origin(&git, object).map_or(Source::Unknown, Source::One);
    let on = |name: &str, source| Side::new(format!("On {name}"), name.to_owned(), source);

    let rebase =
        ["rebase-merge", "rebase-apply"].into_iter().find(|folder| has(folder) && !has(&format!("{folder}/applying")));
    let (operation, headline, ours, theirs) = if let Some(folder) = rebase {
        let moved = note(&format!("{folder}/head-name")).unwrap_or_default();
        let moved = moved.strip_prefix("refs/heads/").unwrap_or("the replayed commit").to_owned();
        let onto = note(&format!("{folder}/onto")).map_or_else(|| branch.clone(), |object| name_of(&object));
        let replayed = commit("REBASE_HEAD");
        let ours = on(&onto, range(replayed.as_ref().map(|object| format!("{object}^"))));
        let theirs =
            Side::new(format!("From {moved}"), moved.clone(), replayed.as_deref().map_or(Source::Unknown, one));
        (Operation::Rebase, format!("Rebasing {moved} onto {onto}"), ours, theirs)
    } else if has("rebase-apply/applying") {
        let theirs = Side::new("From the patch".into(), "the patch".into(), Source::Unknown);
        (Operation::Patch, format!("Applying a patch on {branch}"), on(&branch, Source::Unknown), theirs)
    } else if let Some(merged) = commit("MERGE_HEAD") {
        // The message holds the name that was typed, which may be one of several for the same commit.
        let message = note("MERGE_MSG").unwrap_or_default();
        let typed =
            message.lines().next().filter(|line| line.starts_with("Merge ")).and_then(|line| line.split('\'').nth(1));
        let name = typed.map_or_else(|| name_of(&merged), str::to_owned);
        let ours = range(Some(merged.clone()));
        let theirs = match &ours {
            Source::Range { from, .. } => Source::Range { from: from.clone(), to: merged },
            _ => Source::Unknown,
        };
        (Operation::Merge, format!("Merging {name} into {branch}"), on(&branch, ours), on(&name, theirs))
    } else if let Some(picked) = commit("CHERRY_PICK_HEAD") {
        let theirs = Side::new("From the picked commit".into(), "the picked commit".into(), one(&picked));
        let ours = on(&branch, range(Some(format!("{picked}^"))));
        (Operation::CherryPick, format!("Picking a commit onto {branch}"), ours, theirs)
    } else if let Some(undone) = commit("REVERT_HEAD") {
        let theirs = Side::new("Without the undone commit".into(), "the undo".into(), one(&undone));
        (Operation::Revert, format!("Undoing a commit on {branch}"), on(&branch, range(Some(undone))), theirs)
    } else if files.is_empty() {
        return Ok(None);
    } else if let Some((stash, base)) = stash_of(&git, &files) {
        let theirs = Side::new("From the stash".into(), "the stash".into(), Source::One(stash));
        (Operation::Stash, format!("Putting a stash back on {branch}"), on(&branch, range(Some(base))), theirs)
    } else {
        let theirs = Side::new("On the other side".into(), "the other side".into(), Source::Unknown);
        (Operation::Unknown, format!("Files are unmerged on {branch}"), on(&branch, Source::Unknown), theirs)
    };
    Ok(Some(Place { git, operation, headline, ours, theirs, files }))
}

fn origin(git: &Git, commit: &str) -> Option<Origin> {
    let text = git.read(&["show", "--no-patch", "--format=%H%x1f%an%x1f%at%x1f%s", commit]).ok()?;
    read_origin(text.lines().next()?)
}

fn read_origin(line: &str) -> Option<Origin> {
    let mut parts = line.splitn(4, '\x1f');
    let (commit, author, time, subject) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    Some(Origin { commit: commit.into(), author: author.into(), time: time.parse().ok()?, subject: subject.into() })
}

/// Git leaves no note when a stash does not apply cleanly, but keeps the stash. The one that holds
/// exactly these files is the one being applied.
fn stash_of(git: &Git, files: &[Unmerged]) -> Option<(Origin, String)> {
    let list = git.read(&["stash", "list", "--format=%H%x1f%an%x1f%at%x1f%gs"]).ok()?;
    list.lines().take(20).filter_map(read_origin).find_map(|stash| {
        let same = files.iter().all(|file| {
            let object = git.read(&["rev-parse", "--verify", "--quiet", &format!("{}:{}", stash.commit, file.path)]);
            object.ok().map(line_of).as_ref() == file.stages[2].as_ref().map(|stage| &stage.1)
        });
        let base = format!("{}^1", stash.commit);
        same.then_some((stash, base))
    })
}

/// What one side holds at a conflict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// With their endings, exactly as in the file.
    pub lines: Vec<String>,
    /// Index of the first line in that side's view.
    pub at: usize,
    /// One-based line in the version git holds for this side, when the lines are still the same.
    pub line: Option<usize>,
    /// The change from the common ancestor. Row indexes count from `base` and from this block.
    pub rows: Vec<Row>,
    /// The commits on this side that touched these lines, newest first.
    pub origins: Vec<Origin>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// The conflict's lines in the file, markers included.
    pub place: Range<usize>,
    /// Lines of the common ancestor that both sides replaced, when they are known.
    pub base: Option<Range<usize>>,
    pub ours: Block,
    pub theirs: Block,
    pub kind: String,
    /// The whole file is in question: one side deleted or moved it.
    pub whole: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Choice {
    /// Nothing decided. The conflict stays in the file as it is.
    #[default]
    Leave,
    Ours,
    Theirs,
    OursFirst,
    TheirsFirst,
}

/// Where a line of the result comes from, with its index in that view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Where {
    /// Outside every conflict. The index counts in the view of ours.
    Common(usize),
    Ours(usize),
    Theirs(usize),
    /// Markers, and the common ancestor's lines between them.
    Marker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece<'a> {
    pub text: &'a str,
    pub from: Where,
    pub conflict: Option<usize>,
}

/// One file, read once. Everything after that happens in memory until something is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub path: String,
    /// The file as it is on disk, with line endings.
    pub lines: Vec<String>,
    pub conflicts: Vec<Conflict>,
    /// Lines that look like left-over markers but belong to no conflict.
    pub stray: Vec<usize>,
    /// The common ancestor, then the file with every conflict decided for ours, and for theirs.
    pub base: String,
    pub ours: String,
    pub theirs: String,
}

impl Reading {
    pub fn text(&self) -> String {
        self.lines.concat()
    }

    /// Whether git can take the file as it is on disk.
    pub fn is_clean(&self) -> bool {
        self.stray.is_empty() && self.conflicts.iter().all(|conflict| conflict.whole)
    }

    pub fn decided(&self, choices: &[Choice]) -> usize {
        self.conflicts.iter().enumerate().filter(|(ix, _)| choice(choices, *ix) != Choice::Leave).count()
    }

    /// The file with these choices, line by line. Nothing when the choice is to delete it.
    pub fn result(&self, choices: &[Choice]) -> Option<Vec<Piece<'_>>> {
        if let [Conflict { whole: true, ours, theirs, .. }] = self.conflicts.as_slice() {
            let deleted = match choice(choices, 0) {
                Choice::Ours => ours.lines.is_empty(),
                Choice::Theirs => theirs.lines.is_empty(),
                _ => false,
            };
            let from = if ours.lines.is_empty() { Where::Theirs } else { Where::Ours };
            let pieces = self.lines.iter().enumerate();
            return (!deleted)
                .then(|| pieces.map(|(ix, text)| Piece { text, from: from(ix), conflict: None }).collect());
        }
        let mut pieces = Vec::with_capacity(self.lines.len());
        let (mut at, mut ours_at) = (0, 0);
        for (ix, conflict) in self.conflicts.iter().enumerate() {
            for text in &self.lines[at..conflict.place.start] {
                pieces.push(Piece { text, from: Where::Common(ours_at), conflict: None });
                ours_at += 1;
            }
            let conflict_of = Some(ix);
            let ours = conflict.ours.lines.iter().enumerate();
            let ours =
                ours.map(|(n, text)| Piece { text, from: Where::Ours(conflict.ours.at + n), conflict: conflict_of });
            let theirs = conflict.theirs.lines.iter().enumerate();
            let theirs = theirs.map(|(n, text)| Piece {
                text,
                from: Where::Theirs(conflict.theirs.at + n),
                conflict: conflict_of,
            });
            match choice(choices, ix) {
                Choice::Ours => pieces.extend(ours),
                Choice::Theirs => pieces.extend(theirs),
                Choice::OursFirst => pieces.extend(ours.chain(theirs)),
                Choice::TheirsFirst => pieces.extend(theirs.chain(ours)),
                Choice::Leave => pieces.extend(self.lines[conflict.place.clone()].iter().map(|text| Piece {
                    text,
                    from: Where::Marker,
                    conflict: conflict_of,
                })),
            }
            ours_at += conflict.ours.lines.len();
            at = conflict.place.end;
        }
        for text in &self.lines[at..] {
            pieces.push(Piece { text, from: Where::Common(ours_at), conflict: None });
            ours_at += 1;
        }
        Some(pieces)
    }

    pub fn result_text(&self, choices: &[Choice]) -> Option<String> {
        Some(self.result(choices)?.into_iter().map(|piece| piece.text).collect())
    }
}

fn choice(choices: &[Choice], ix: usize) -> Choice {
    choices.get(ix).copied().unwrap_or_default()
}

/// Reads one unmerged file and works out what happened at each conflict.
pub fn read(place: &Place, file: &Unmerged) -> Result<Reading, String> {
    let git = &place.git;
    let [base, ours, theirs] = &file.stages;
    let modes = file.stages.iter().flatten().map(|stage| stage.0.as_str());
    if modes.clone().any(|mode| mode == "160000") {
        return Err("This is a submodule. Pick its commit in a terminal, then run git add.".into());
    }
    if modes.clone().any(|mode| mode == "120000") {
        return Err("This is a link to another file. Point it where it should go, then run git add.".into());
    }
    if ours.is_none() && theirs.is_none() {
        return Err(format!("Both sides deleted or moved this file. Run git rm \"{}\" to settle it.", file.path));
    }
    if !git.root.join(&file.path).exists() {
        return Err("This file is no longer on disk. Run git add if it should be deleted.".into());
    }
    let disk = git.file(None, &file.path)?;
    let stage = |stage: &Option<(String, String)>| match stage {
        Some((_, object)) => git.read(&["cat-file", "blob", object]),
        None => Ok(String::new()),
    };
    let texts = [stage(base)?, stage(ours)?, stage(theirs)?];
    if disk.contains('\0') || texts.iter().any(|text| text.contains('\0')) {
        return Err(
            "This is not a text file. Take one version with git checkout --ours or --theirs, then run git add.".into(),
        );
    }
    if disk.len() > LARGEST || texts.iter().any(|text| text.len() > LARGEST) {
        return Err("This file is too large to compare here. Open it in an editor.".into());
    }
    let size = git.read(&["check-attr", "-z", "conflict-marker-size", "--", &file.path]).unwrap_or_default();
    let size = size.split('\0').nth(2).and_then(|size| size.parse().ok()).filter(|size| *size > 0).unwrap_or(7);
    let known = [base.is_some(), ours.is_some(), theirs.is_some()];
    let names = [place.ours.name.as_str(), place.theirs.name.as_str()];
    let mut reading = compare(&file.path, &disk, [&texts[0], &texts[1], &texts[2]], known, names, size);
    find_origins(place, &mut reading, &texts[0]);
    Ok(reading)
}

/// The part of reading that needs no repository: the file on disk against the three versions git holds.
/// `known` says which of ancestor, ours and theirs exist, because an empty file is not a missing one.
pub fn compare(path: &str, disk: &str, stages: [&str; 3], known: [bool; 3], names: [&str; 2], size: usize) -> Reading {
    let lines = marks::lines(disk);
    let [base, ours, theirs] = stages.map(|text| marks::lines(text).into_iter().map(bare).collect::<Vec<&str>>());
    let sides = Sides { ours, theirs };
    let found = parse(&lines, &sides, size);
    let owned = |range: Range<usize>| lines[range].iter().map(|line| (*line).to_owned()).collect::<Vec<String>>();
    let mut reading = Reading {
        path: path.to_owned(),
        lines: owned(0..lines.len()),
        conflicts: Vec::new(),
        stray: Vec::new(),
        base: stages[0].to_owned(),
        ours: String::new(),
        theirs: String::new(),
    };
    if found.is_empty() && known[1] != known[2] {
        reading.conflicts = vec![whole(&lines, &base, known, names)];
        for (text, exists) in [(&mut reading.ours, known[1]), (&mut reading.theirs, known[2])] {
            *text = if exists { disk.to_owned() } else { String::new() };
        }
        return reading;
    }
    let within = |line: usize| found.iter().any(|one| one.all.contains(&line));
    reading.stray = left_over(&lines, &sides, size).into_iter().filter(|&line| !within(line)).collect();

    let view = |pick: fn(&marks::Marked) -> Range<usize>| {
        let (mut text, mut starts, mut at) = (Vec::new(), Vec::new(), 0);
        for one in &found {
            text.extend_from_slice(&lines[at..one.all.start]);
            starts.push(text.len());
            text.extend_from_slice(&lines[pick(one)]);
            at = one.all.end;
        }
        text.extend_from_slice(&lines[at..]);
        (text, starts)
    };
    let (ours_view, ours_starts) = view(|one| one.ours.clone());
    let (theirs_view, theirs_starts) = view(|one| one.theirs.clone());
    let plain = |view: &[&'_ str]| -> Vec<String> { view.iter().map(|line| bare(line).to_owned()).collect() };
    let (ours_plain, theirs_plain) = (plain(&ours_view), plain(&theirs_view));
    let ours_plain: Vec<&str> = ours_plain.iter().map(String::as_str).collect();
    let theirs_plain: Vec<&str> = theirs_plain.iter().map(String::as_str).collect();
    let ours_pairs = matches(&ours_plain, &sides.ours);
    let theirs_pairs = matches(&theirs_plain, &sides.theirs);

    for (ix, one) in found.iter().enumerate() {
        let (ours_at, theirs_at) = (ours_starts[ix], theirs_starts[ix]);
        let ours_range = ours_at..ours_at + one.ours.len();
        let theirs_range = theirs_at..theirs_at + one.theirs.len();
        let ours_line = locate(&ours_plain, ours_range.clone(), &sides.ours, &ours_pairs);
        let theirs_line = locate(&theirs_plain, theirs_range.clone(), &sides.theirs, &theirs_pairs);
        let place = match (known[0], ours_line, theirs_line) {
            (false, ..) => Some(0..0),
            (true, Some(a), Some(b)) => {
                Some(ancestor(&base, [(&sides.ours, a..a + one.ours.len()), (&sides.theirs, b..b + one.theirs.len())]))
            }
            _ => None,
        };
        // Markers of `diff3` hold the ancestor itself. Where the lines are the same, their place is known too.
        let written: Option<Vec<&str>> =
            one.base.clone().map(|range| lines[range].iter().map(|line| bare(line)).collect());
        let place = match &written {
            Some(written) if place.clone().is_none_or(|place| base[place] != written[..]) => (0..base.len())
                .find(|&at| base.get(at..at + written.len()) == Some(&written[..]))
                .map(|at| at..at + written.len()),
            _ => place,
        };
        let before: Option<&[&str]> = place.clone().map(|place| &base[place]).or(written.as_deref());
        let (our_lines, their_lines) = (&ours_plain[ours_range], &theirs_plain[theirs_range]);
        let block = |range: &Range<usize>, plain: &[&str], at, line: Option<usize>| Block {
            lines: owned(range.clone()),
            at,
            line: line.map(|line| line + 1),
            rows: before.map(|before| change_rows(before, plain)).unwrap_or_default(),
            origins: Vec::new(),
        };
        let kind = if known[0] {
            kinds::describe(before, our_lines, their_lines, names)
        } else {
            format!("Both sides added this file. {}", kinds::describe(before, our_lines, their_lines, names))
        };
        reading.conflicts.push(Conflict {
            place: one.all.clone(),
            base: place,
            ours: block(&one.ours, our_lines, ours_at, ours_line),
            theirs: block(&one.theirs, their_lines, theirs_at, theirs_line),
            kind,
            whole: false,
        });
    }
    reading.ours = ours_view.concat();
    reading.theirs = theirs_view.concat();
    reading
}

fn whole(lines: &[&str], base: &[&str], known: [bool; 3], names: [&str; 2]) -> Conflict {
    let (keeps, drops) = if known[1] { (names[0], names[1]) } else { (names[1], names[0]) };
    let plain: Vec<&str> = lines.iter().map(|line| bare(line)).collect();
    let block = |exists: bool| Block {
        lines: if exists { lines.iter().map(|line| (*line).to_owned()).collect() } else { Vec::new() },
        at: 0,
        line: exists.then_some(1),
        rows: if exists { change_rows(base, &plain) } else { Vec::new() },
        origins: Vec::new(),
    };
    let kind = match (known[0], plain == base) {
        (false, _) => {
            format!("Only {keeps} has this file here. Git stops like this when a file or its folder was moved.")
        }
        (true, true) => format!("One side deleted this file, {drops}. On {keeps} the text is the same as before."),
        (true, false) => {
            format!("One side deleted what the other edited: the file is gone on {drops} and changed on {keeps}.")
        }
    };
    Conflict {
        place: 0..lines.len(),
        base: known[0].then_some(0..base.len()),
        ours: block(known[1]),
        theirs: block(known[2]),
        kind,
        whole: true,
    }
}

fn find_origins(place: &Place, reading: &mut Reading, base: &str) {
    let base: Vec<&str> = marks::lines(base).into_iter().map(bare).collect();
    for (side, pick) in [(&place.ours, true), (&place.theirs, false)] {
        let (from, to) = match &side.source {
            Source::Unknown => continue,
            Source::One(origin) => {
                for conflict in &mut reading.conflicts {
                    let block = if pick { &mut conflict.ours } else { &mut conflict.theirs };
                    block.origins = vec![origin.clone()];
                }
                continue;
            }
            Source::Range { from, to } => (from, to),
        };
        let range = format!("{from}..{to}");
        let blocks: Vec<(usize, Option<Range<usize>>)> = reading
            .conflicts
            .iter()
            .enumerate()
            .map(|(ix, conflict)| {
                let block = if pick { &conflict.ours } else { &conflict.theirs };
                let lines = (!block.lines.is_empty() && !conflict.whole).then_some(block.line).flatten();
                (ix, lines.map(|line| line..line + block.lines.len()))
            })
            .collect();
        let blamed = blame(&place.git, &range, &reading.path, blocks.iter().filter_map(|(_, lines)| lines.clone()));
        let mut history: Option<Vec<(Origin, Vec<String>)>> = None;
        for (ix, lines) in blocks {
            let mut origins: Vec<Origin> = Vec::new();
            for (_, origin) in
                blamed.iter().filter(|(line, _)| lines.as_ref().is_some_and(|lines| lines.contains(line)))
            {
                if !origins.iter().any(|known| known.commit == origin.commit) {
                    origins.push(origin.clone());
                }
            }
            let conflict = &mut reading.conflicts[ix];
            // Blame knows only lines that exist. A side that took lines out shows in what its commits removed.
            if origins.is_empty() {
                let history = history.get_or_insert_with(|| removals(&place.git, &range, &reading.path));
                let gone = conflict.base.clone().map(|range| &base[range]).unwrap_or_default();
                let took = |removed: &[String]| removed.iter().any(|line| gone.contains(&line.as_str()));
                origins = history
                    .iter()
                    .filter(|(_, removed)| conflict.whole || took(removed))
                    .map(|(origin, _)| origin.clone())
                    .collect();
            }
            origins.sort_by_key(|origin| std::cmp::Reverse(origin.time));
            if pick {
                conflict.ours.origins = origins;
            } else {
                conflict.theirs.origins = origins;
            }
        }
    }
}

/// The commits in the range that last touched these one-based lines.
fn blame(git: &Git, range: &str, path: &str, lines: impl Iterator<Item = Range<usize>>) -> Vec<(usize, Origin)> {
    let places: Vec<String> = lines.map(|lines| format!("-L{},{}", lines.start, lines.end - 1)).collect();
    if places.is_empty() {
        return Vec::new();
    }
    let mut args = vec!["blame", "--line-porcelain"];
    args.extend(places.iter().map(String::as_str));
    args.extend([range, "--", path]);
    let text = git.read(&args).unwrap_or_default();
    let mut found = Vec::new();
    let mut current: Option<(usize, Origin)> = None;
    for line in text.lines() {
        if line.starts_with('\t') {
            found.extend(current.take());
            continue;
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        match (key, &mut current) {
            (key, None) if key.len() >= 40 => {
                let number = value.split(' ').nth(1).and_then(|number| number.parse().ok());
                let origin = Origin { commit: key.into(), subject: String::new(), author: String::new(), time: 0 };
                current = number.map(|number| (number, origin));
            }
            ("author", Some((_, origin))) => origin.author = value.to_owned(),
            ("author-time", Some((_, origin))) => origin.time = value.parse().unwrap_or(0),
            ("summary", Some((_, origin))) => origin.subject = value.to_owned(),
            // The line is older than the range.
            ("boundary", _) => current = None,
            _ => {}
        }
    }
    found
}

/// The commits in the range that changed this file, with the lines each one took out.
fn removals(git: &Git, range: &str, path: &str) -> Vec<(Origin, Vec<String>)> {
    let args = [
        "log",
        "--max-count=50",
        "--no-color",
        "--no-ext-diff",
        "--patch",
        "--unified=0",
        "--format=%x1e%H%x1f%an%x1f%at%x1f%s",
        range,
        "--",
        path,
    ];
    let text = git.read(&args).unwrap_or_default();
    let read = |entry: &str| {
        let (head, patch) = entry.split_once('\n').unwrap_or((entry, ""));
        let files = change::parse(patch);
        let gone = files.iter().flat_map(|file| file.lines()).filter(|line| line.kind == LineKind::Removed);
        Some((read_origin(head)?, gone.map(|line| line.text.clone()).collect()))
    };
    text.split('\x1e').filter_map(read).collect()
}

/// Puts `next` in the file, or deletes it, but only while the file is still what was read.
/// Only call this from a button the user pressed.
pub fn replace(git: &Git, path: &str, read: Option<&str>, next: Option<&str>) -> Result<(), String> {
    let target = git.root.join(path);
    let now = if target.exists() { Some(git.file(None, path)?) } else { None };
    if now.as_deref() != read {
        return Err("The file changed on disk since it was read. Nothing was written. Read it again first.".into());
    }
    let done = match next {
        Some(text) => std::fs::write(&target, text),
        None => std::fs::remove_file(&target),
    };
    done.map_err(|error| format!("Could not write {path}: {error}"))
}

/// Tells git the file is settled, by adding it as it is on disk. Refuses while markers are left.
/// Only call this from a button the user pressed.
pub fn resolve(place: &Place, file: &Unmerged, read: Option<&str>) -> Result<(), String> {
    let git = &place.git;
    let now = if git.root.join(&file.path).exists() { Some(git.file(None, &file.path)?) } else { None };
    if now.as_deref() != read {
        return Err("The file changed on disk since it was read. Read it again first.".into());
    }
    if now.is_some() {
        let left = self::read(place, file)?;
        if !left.is_clean() {
            return Err("Conflict markers are left in this file. Decide them and write the file first.".into());
        }
    }
    git.write(&["--literal-pathspecs", "add", "--all", "--", &file.path], None).map(drop)
}
