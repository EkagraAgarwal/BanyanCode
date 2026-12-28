//! Cuts what is not committed into a few commits. Everything is worked out in a temporary index,
//! so the person's index and files are never touched before the branch moves.

mod propose;
mod scratch;

use std::collections::HashMap;
use std::ops::Range;

use crate::change::{self, ChangeLine, FileStatus, LineKind};
use crate::git::Git;
pub use propose::Group;
use scratch::Scratch;

/// Lines shown and written around a change.
const CONTEXT: usize = 3;
/// Blocks this large are not compared line by line for spacing.
const PAIR_LIMIT: usize = 400;

/// A part of the change that can go into any commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub path: String,
    pub status: FileStatus,
    /// The first changed line, one-based, in the new file, or in the old one when lines only go away.
    pub line: u32,
    pub added: usize,
    pub removed: usize,
    /// Only spaces, tabs or line breaks differ.
    pub spacing: bool,
    pub lines: Vec<ChangeLine>,
    /// What the lines alone do not show, like a new file mode.
    pub note: Option<String>,
    file: usize,
    /// Which blocks of the file this is. Empty means the file goes as a whole.
    blocks: Vec<usize>,
}

/// One change to a file: these old lines become these new lines. Zero-based.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Block {
    old: Range<usize>,
    new: Range<usize>,
    spacing: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Lines {
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

impl Lines {
    fn new(bytes: Vec<u8>) -> Self {
        let mut ends: Vec<usize> =
            bytes.iter().enumerate().filter(|(_, byte)| **byte == b'\n').map(|(ix, _)| ix + 1).collect();
        if ends.last().copied().unwrap_or(0) < bytes.len() {
            ends.push(bytes.len());
        }
        Self { bytes, ends }
    }

    fn len(&self) -> usize {
        self.ends.len()
    }

    /// With its line ending, or nothing past the end.
    fn get(&self, ix: usize) -> &[u8] {
        let start = if ix == 0 { 0 } else { self.ends.get(ix - 1).copied().unwrap_or(self.bytes.len()) };
        self.ends.get(ix).map_or(&[], |&end| &self.bytes[start..end])
    }

    fn text(&self, ix: usize) -> String {
        let line = self.get(ix);
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line)).into_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct File {
    path: String,
    /// Old and new mode when they differ in a file that stays.
    mode: Option<(String, String)>,
    /// The change as git writes it.
    patch: Vec<u8>,
    old: Lines,
    new: Lines,
    blocks: Vec<Block>,
}

/// A piece whose added lines use a name that another piece adds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Need {
    pub user: usize,
    pub source: usize,
    pub name: String,
}

/// The change, cut up, with the groups the facts suggest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Short name of the branch, empty when none is checked out.
    pub branch: String,
    pub head: String,
    /// The tree the files on disk make.
    pub tree: String,
    pub pieces: Vec<Piece>,
    pub groups: Vec<Group>,
    pub needs: Vec<Need>,
    /// Why committing is not possible right now.
    pub refusal: Option<String>,
    /// How these commits differ from ones made with `git commit` here.
    pub notes: Vec<String>,
    files: Vec<File>,
}

/// What a commit run did, enough to take it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    pub branch: String,
    pub before: String,
    pub after: String,
    /// Hash and title, oldest first.
    pub commits: Vec<(String, String)>,
}

/// Reads what is not committed and proposes groups. Leaves nothing behind in the repository.
pub fn plan(git: &Git) -> Result<Plan, String> {
    let head = git
        .read(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .map_err(|_| "This repository has no commits yet. Make the first one, then come back.".to_owned())?;
    let head = head.trim().to_owned();
    let scratch = Scratch::new(git, false)?;
    let tree = scratch.worktree()?;
    let files = files(&scratch, &head, &tree)?;
    let pieces: Vec<Piece> = files.iter().enumerate().flat_map(|(ix, file)| pieces(ix, file)).collect();
    let subjects = git.read(&["log", "-60", "--no-merges", "--format=%s"]).unwrap_or_default();
    let (groups, needs) = propose::propose(&pieces, &subjects);
    Ok(Plan {
        branch: branch(git).unwrap_or_default(),
        head,
        tree,
        pieces,
        groups,
        needs,
        refusal: refusal(git),
        notes: notes(git),
        files,
    })
}

fn branch(git: &Git) -> Option<String> {
    let name = git.read(&["symbolic-ref", "--quiet", "HEAD"]).ok()?;
    Some(name.trim().strip_prefix("refs/heads/")?.to_owned())
}

/// Why new commits must not be made now, in words the person can act on.
fn refusal(git: &Git) -> Option<String> {
    let busy = [
        ("MERGE_HEAD", "A merge is not finished. Finish or stop it first."),
        ("CHERRY_PICK_HEAD", "A cherry-pick is not finished. Finish or stop it first."),
        ("REVERT_HEAD", "A revert is not finished. Finish or stop it first."),
        ("rebase-merge", "A rebase is not finished. Finish or stop it first."),
        ("rebase-apply", "A rebase is not finished. Finish or stop it first."),
    ];
    for (name, why) in busy {
        let path = git.read(&["rev-parse", "--git-path", name]).ok()?;
        if git.root.join(path.trim_end_matches(['\r', '\n'])).exists() {
            return Some(why.into());
        }
    }
    if branch(git).is_none() {
        return Some(
            "No branch is checked out, so new commits would be easy to lose. Switch to a branch first.".into(),
        );
    }
    match git.read(&["diff", "--cached", "--name-only"]) {
        Ok(staged) if staged.trim().is_empty() => None,
        Ok(staged) => {
            let count = staged.lines().count();
            let files = if count == 1 { "1 file is".to_owned() } else { format!("{count} files are") };
            Some(format!("{files} staged already. Commit or unstage that first, so it does not get mixed in."))
        }
        Err(error) => Some(error),
    }
}

fn notes(git: &Git) -> Vec<String> {
    let mut notes = Vec::new();
    let hooks = git.read(&["rev-parse", "--git-path", "hooks"]).unwrap_or_default();
    let hooks = git.root.join(hooks.trim_end_matches(['\r', '\n']));
    if ["pre-commit", "commit-msg", "prepare-commit-msg"].iter().any(|name| hooks.join(name).is_file()) {
        notes.push("The commit hooks of this repository do not run for them.".into());
    }
    if git.read(&["config", "--type=bool", "commit.gpgsign"]).is_ok_and(|on| on.trim() == "true") {
        notes.push("They are not signed.".into());
    }
    notes
}

/// Every changed file between two trees, with the places it changed.
fn files(scratch: &Scratch, head: &str, tree: &str) -> Result<Vec<File>, String> {
    let raw = scratch.run(&["diff-tree", "-r", "-z", "--raw", "--no-abbrev", "--no-renames", head, tree], None)?;
    let options = ["-p", "-U0", "--inter-hunk-context=0", "--binary", "--full-index", "--no-renames", "--no-color"];
    let plain = ["--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/", head, tree];
    let args: Vec<&str> = ["diff-tree", "-r"].into_iter().chain(options).chain(plain).collect();
    let text = scratch.run(&args, None)?;
    let mut sections = sections(&text).into_iter();

    let mut files = Vec::new();
    let mut wanted = Vec::new();
    let mut fields = raw.split(|byte| *byte == 0);
    while let Some(info) = fields.next().filter(|info| !info.is_empty()) {
        let info = String::from_utf8_lossy(info).into_owned();
        let path = fields.next().unwrap_or_default().to_vec();
        let path = String::from_utf8(path)
            .map_err(|error| format!("{} has a name that is not UTF-8.", String::from_utf8_lossy(error.as_bytes())))?;
        let parts: Vec<&str> = info.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, old, new, status] = parts[..] else {
            return Err(format!("Could not read what git said about {path}."));
        };
        let mut patch = sections.next().unwrap_or_default().to_vec();
        // A file that became a link, or the other way round, is written as a removal and an addition.
        if status == "T" {
            patch.extend_from_slice(sections.next().unwrap_or_default());
        }
        let blocks = if status == "M" { ranges(&patch) } else { Vec::new() };
        if !blocks.is_empty() {
            wanted.push((files.len(), old.to_owned(), new.to_owned()));
        }
        let mode = (status == "M" && old_mode != new_mode).then(|| (old_mode.to_owned(), new_mode.to_owned()));
        files.push(File { path, mode, patch, old: Lines::default(), new: Lines::default(), blocks });
    }
    let hashes: Vec<&str> = wanted.iter().flat_map(|(_, old, new)| [old.as_str(), new.as_str()]).collect();
    let mut blobs = scratch.blobs(&hashes)?.into_iter();
    for (ix, _, _) in &wanted {
        let file = &mut files[*ix];
        file.old = Lines::new(blobs.next().unwrap_or_default());
        file.new = Lines::new(blobs.next().unwrap_or_default());
        let blocks = std::mem::take(&mut file.blocks);
        file.blocks = blocks.into_iter().flat_map(|block| split_spacing(block, file)).collect();
    }
    Ok(files)
}

/// One slice per `diff --git`. Every other line of a patch starts with a marker, so this cannot
/// mistake content for a header.
fn sections(text: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive(|byte| *byte == b'\n') {
        if line.starts_with(b"diff --git ") {
            starts.push(at);
        }
        at += line.len();
    }
    starts.iter().enumerate().map(|(ix, &from)| &text[from..starts.get(ix + 1).copied().unwrap_or(at)]).collect()
}

/// The changed ranges of a patch without context.
fn ranges(patch: &[u8]) -> Vec<Block> {
    let range = |text: &str| {
        let (start, len) = text.split_once(',').unwrap_or((text, "1"));
        let (start, len) = (start.parse::<usize>().ok()?, len.parse::<usize>().ok()?);
        // An empty side names the line before it.
        let start = if len == 0 { start } else { start.checked_sub(1)? };
        Some(start..start + len)
    };
    patch
        .split(|byte| *byte == b'\n')
        .filter_map(|line| {
            let line = String::from_utf8_lossy(line.strip_prefix(b"@@ -")?).into_owned();
            let (old, new) = line.split(" @@").next()?.split_once(" +")?;
            Some(Block { old: range(old)?, new: range(new)?, spacing: false })
        })
        .collect()
}

fn squash(line: &[u8]) -> Vec<u8> {
    line.iter().copied().filter(|byte| !byte.is_ascii_whitespace()).collect()
}

fn indent(line: &[u8]) -> &[u8] {
    let end = line.iter().position(|byte| !matches!(byte, b' ' | b'\t')).unwrap_or(line.len());
    &line[..end]
}

/// Languages where moving a line sideways changes what it means.
fn indentation_matters(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ending = name.rsplit_once('.').map_or(name, |(_, ending)| ending);
    matches!(ending, "py" | "pyi" | "yml" | "yaml" | "pug" | "haml" | "sass" | "nim" | "fs" | "hs" | "coffee" | "mk")
        || name == "Makefile"
}

/// Takes the lines that only differ in spacing out of a block, so they can be committed alone.
fn split_spacing(block: Block, file: &File) -> Vec<Block> {
    let old: Vec<&[u8]> = block.old.clone().map(|ix| file.old.get(ix)).collect();
    let new: Vec<&[u8]> = block.new.clone().map(|ix| file.new.get(ix)).collect();
    let strict = indentation_matters(&file.path);
    let same_indent = |a: &[u8], b: &[u8]| indent(a) == indent(b);
    let whole = squash(&old.concat()) == squash(&new.concat());
    let kept = old.len() == new.len() && old.iter().zip(&new).all(|(a, b)| same_indent(a, b));
    if whole && (!strict || kept || (old.is_empty() || new.is_empty())) {
        return vec![Block { spacing: true, ..block }];
    }
    let open_end = |lines: &[&[u8]]| lines.last().is_some_and(|line| !line.ends_with(b"\n"));
    // Between halves of a last line without an ending, lines would run into each other.
    if old.is_empty() || new.is_empty() || open_end(&old) || open_end(&new) || old.len().max(new.len()) > PAIR_LIMIT {
        return vec![block];
    }
    // Lines that also moved sideways belong to the code around them.
    let (left, right): (Vec<_>, Vec<_>) =
        (old.iter().map(|line| squash(line)).collect(), new.iter().map(|line| squash(line)).collect());
    let alike = |i: usize, j: usize| !left[i].is_empty() && left[i] == right[j] && same_indent(old[i], new[j]);
    let mut longest = vec![vec![0u16; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            longest[i][j] =
                if alike(i, j) { longest[i + 1][j + 1] + 1 } else { longest[i + 1][j].max(longest[i][j + 1]) };
        }
    }
    let mut blocks: Vec<Block> = Vec::new();
    let mut push = |old: Range<usize>, new: Range<usize>, spacing: bool| {
        if old.is_empty() && new.is_empty() {
            return;
        }
        let (old, new) = (
            block.old.start + old.start..block.old.start + old.end,
            block.new.start + new.start..block.new.start + new.end,
        );
        match blocks.last_mut().filter(|last| last.spacing == spacing) {
            Some(last) => (last.old.end, last.new.end) = (old.end, new.end),
            None => blocks.push(Block { old, new, spacing }),
        }
    };
    let (mut i, mut j, mut from) = (0, 0, (0, 0));
    while i < old.len() && j < new.len() {
        if alike(i, j) {
            push(from.0..i, from.1..j, false);
            push(i..i + 1, j..j + 1, true);
            (i, j) = (i + 1, j + 1);
            from = (i, j);
        } else if longest[i + 1][j] >= longest[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    push(from.0..old.len(), from.1..new.len(), false);
    blocks
}

/// The parts of one file that can be committed apart from each other.
fn pieces(ix: usize, file: &File) -> Vec<Piece> {
    let note = file.mode.as_ref().map(|(old, new)| format!("Changes the file mode from {old} to {new}."));
    if file.blocks.is_empty() {
        let parsed = change::parse(&String::from_utf8_lossy(&file.patch)).into_iter().next().unwrap_or_default();
        let lines: Vec<ChangeLine> = parsed.lines().cloned().collect();
        let count = |kind| lines.iter().filter(|line| line.kind == kind).count();
        let note = note.or_else(|| parsed.binary.then(|| "This file is not text, so it goes as a whole.".to_owned()));
        return vec![Piece {
            path: file.path.clone(),
            status: parsed.status,
            line: 1,
            added: count(LineKind::Added),
            removed: count(LineKind::Removed),
            spacing: false,
            note: note.or_else(|| lines.is_empty().then(|| "The file is empty.".to_owned())),
            lines,
            file: ix,
            blocks: Vec::new(),
        }];
    }
    // Packages in one manifest often belong to different work, so each entry stands alone.
    let reach = if propose::is_manifest(&file.path) { 0 } else { CONTEXT * 2 };
    let mut found: Vec<Vec<usize>> = Vec::new();
    let mut cluster: [Vec<usize>; 2] = Default::default();
    for (at, block) in file.blocks.iter().enumerate() {
        let gap = at.checked_sub(1).map(|before| block.old.start - file.blocks[before].old.end);
        if gap.is_some_and(|gap| gap > reach || reach == 0) {
            found.extend(cluster.iter_mut().map(std::mem::take));
        }
        cluster[usize::from(block.spacing)].push(at);
    }
    found.extend(cluster);
    found.retain(|blocks| !blocks.is_empty());
    found.sort();
    found
        .into_iter()
        .enumerate()
        .map(|(nth, blocks)| {
            let sum = |of: fn(&Block) -> usize| blocks.iter().map(|&at| of(&file.blocks[at])).sum();
            let first = &file.blocks[blocks[0]];
            let line = if first.new.is_empty() { first.old.start } else { first.new.start };
            Piece {
                path: file.path.clone(),
                status: FileStatus::Modified,
                line: line as u32 + 1,
                added: sum(|block| block.new.len()),
                removed: sum(|block| block.old.len()),
                spacing: blocks.iter().all(|&at| file.blocks[at].spacing),
                lines: shown(file, &blocks),
                note: if nth == 0 { note.clone() } else { None },
                file: ix,
                blocks,
            }
        })
        .collect()
}

/// The lines of a piece with a little of the file around them. What other pieces change there
/// still has its old text.
fn shown(file: &File, own: &[usize]) -> Vec<ChangeLine> {
    let (Some(&first), Some(&last)) = (own.first(), own.last()) else { return Vec::new() };
    let from = file.blocks[first].old.start.saturating_sub(CONTEXT);
    let to = (file.blocks[last].old.end + CONTEXT).min(file.old.len());
    let mut lines = Vec::new();
    let mut at = from;
    // How far the new file has moved away from the old one here.
    let mut shift = 0isize;
    let context = |from: usize, to: usize, shift: Option<isize>| {
        (from..to).map(move |ix| ChangeLine {
            kind: LineKind::Context,
            text: file.old.text(ix),
            old: Some(ix as u32 + 1),
            new: shift.map(|shift| (ix as isize + shift) as u32 + 1),
        })
    };
    for (ix, block) in file.blocks.iter().enumerate() {
        shift = block.new.start as isize - block.old.start as isize;
        let after = block.new.end as isize - block.old.end as isize;
        if block.old.end < from || (block.old.end == from && !own.contains(&ix)) {
            shift = after;
            continue;
        }
        if block.old.start > to {
            break;
        }
        lines.extend(context(at, block.old.start.max(at), Some(shift)));
        at = at.max(block.old.start);
        shift = after;
        if !own.contains(&ix) {
            let end = block.old.end.min(to);
            lines.extend(context(at, end, None));
            at = at.max(end);
            continue;
        }
        lines.extend(block.old.clone().map(|ix| ChangeLine {
            kind: LineKind::Removed,
            text: file.old.text(ix),
            old: Some(ix as u32 + 1),
            new: None,
        }));
        lines.extend(block.new.clone().map(|ix| ChangeLine {
            kind: LineKind::Added,
            text: file.new.text(ix),
            old: None,
            new: Some(ix as u32 + 1),
        }));
        at = block.old.end;
    }
    lines.extend(context(at, to, Some(shift)));
    lines
}

fn quoted(prefix: &str, path: &str) -> Vec<u8> {
    let mut name = vec![b'"'];
    name.extend_from_slice(prefix.as_bytes());
    for byte in path.bytes() {
        match byte {
            b'"' | b'\\' => name.extend([b'\\', byte]),
            0..0x20 | 0x7f => name.extend(format!("\\{byte:03o}").into_bytes()),
            _ => name.push(byte),
        }
    }
    name.push(b'"');
    name
}

/// The patch that takes a file from having the `before` blocks to having the `now` blocks too.
fn file_patch(file: &File, before: &[bool], now: &[bool], mode: bool) -> Vec<u8> {
    let mut rows: Vec<(u8, &[u8])> = Vec::new();
    let mut at = 0;
    for (ix, block) in file.blocks.iter().enumerate() {
        rows.extend((at..block.old.start).map(|ix| (b' ', file.old.get(ix))));
        at = block.old.end;
        let old = block.old.clone().map(|ix| file.old.get(ix));
        let new = block.new.clone().map(|ix| file.new.get(ix));
        if now[ix] {
            rows.extend(old.map(|line| (b'-', line)));
            rows.extend(new.map(|line| (b'+', line)));
        } else if before[ix] {
            rows.extend(new.map(|line| (b' ', line)));
        } else {
            rows.extend(old.map(|line| (b' ', line)));
        }
    }
    rows.extend((at..file.old.len()).map(|ix| (b' ', file.old.get(ix))));

    let mut out = b"diff --git ".to_vec();
    let (left, right) = (quoted("a/", &file.path), quoted("b/", &file.path));
    out.extend([left.as_slice(), b" ", &right, b"\n"].concat());
    if let Some((old, new)) = file.mode.as_ref().filter(|_| mode) {
        out.extend(format!("old mode {old}\nnew mode {new}\n").into_bytes());
    }
    let changed: Vec<usize> = (0..rows.len()).filter(|&ix| rows[ix].0 != b' ').collect();
    if changed.is_empty() {
        return out;
    }
    out.extend([b"--- ".as_slice(), &left, b"\n+++ ", &right, b"\n"].concat());
    let mut spans: Vec<Range<usize>> = Vec::new();
    for ix in changed {
        let (from, to) = (ix.saturating_sub(CONTEXT), (ix + CONTEXT + 1).min(rows.len()));
        match spans.last_mut().filter(|span| from <= span.end) {
            Some(span) => span.end = to,
            None => spans.push(from..to),
        }
    }
    let (mut old, mut new, mut seen) = (0, 0, 0);
    for span in spans {
        let count = |range: Range<usize>, skip: u8| rows[range].iter().filter(|row| row.0 != skip).count();
        old += count(seen..span.start, b'+');
        new += count(seen..span.start, b'-');
        let (olds, news) = (count(span.clone(), b'+'), count(span.clone(), b'-'));
        // An empty side names the line before it.
        let (a, b) = (old + usize::from(olds > 0), new + usize::from(news > 0));
        out.extend(format!("@@ -{a},{olds} +{b},{news} @@\n").into_bytes());
        for (marker, line) in &rows[span.clone()] {
            out.push(*marker);
            out.extend_from_slice(line);
            if !line.ends_with(b"\n") {
                out.extend_from_slice(b"\n\\ No newline at end of file\n");
            }
        }
        (old, new, seen) = (old + olds, new + news, span.end);
    }
    out
}

/// One patch per group, each written for the state the groups before it leave.
fn patches(plan: &Plan, groups: &[Vec<usize>]) -> Vec<Vec<u8>> {
    let mut before: Vec<Vec<bool>> = plan.files.iter().map(|file| vec![false; file.blocks.len()]).collect();
    let mut patches = Vec::new();
    for group in groups {
        let mut touched: Vec<(usize, Vec<bool>)> = Vec::new();
        for piece in group.iter().filter_map(|&ix| plan.pieces.get(ix)) {
            let at = touched.iter().position(|(file, _)| *file == piece.file).unwrap_or_else(|| {
                touched.push((piece.file, vec![false; plan.files[piece.file].blocks.len()]));
                touched.len() - 1
            });
            piece.blocks.iter().for_each(|&block| touched[at].1[block] = true);
        }
        touched.sort_by_key(|(file, _)| *file);
        let mut patch = Vec::new();
        for (ix, now) in touched {
            let file = &plan.files[ix];
            if file.blocks.is_empty() {
                patch.extend_from_slice(&file.patch);
                continue;
            }
            // The mode goes with whichever piece of the file is committed first.
            let mode = !before[ix].contains(&true);
            patch.extend(file_patch(file, &before[ix], &now, mode));
            before[ix].iter_mut().zip(now).for_each(|(before, now)| *before |= now);
        }
        patches.push(patch);
    }
    patches
}

/// Whether every piece is in exactly one group.
fn complete(plan: &Plan, groups: &[Vec<usize>]) -> Result<(), String> {
    let mut seen = vec![0usize; plan.pieces.len()];
    for &piece in groups.iter().flatten() {
        *seen.get_mut(piece).ok_or("A group holds a change that is not there any more.")? += 1;
    }
    match seen.iter().position(|&count| count != 1) {
        Some(ix) => Err(format!("{} is not in exactly one group.", plan.pieces[ix].path)),
        None => Ok(()),
    }
}

/// The trees the groups make one after the other, or which group does not apply and why.
fn trees(scratch: &Scratch, plan: &Plan, groups: &[Vec<usize>]) -> Result<Vec<String>, (usize, String)> {
    scratch.run(&["read-tree", &plan.head], None).map_err(|error| (0, error))?;
    let mut trees = Vec::new();
    for (ix, patch) in patches(plan, groups).into_iter().enumerate() {
        let args = ["-c", "apply.ignoreWhitespace=no", "apply", "--cached", "--whitespace=nowarn", "-"];
        let tree = scratch.run(&args, Some(patch)).and_then(|_| scratch.text(&["write-tree"]));
        trees.push(tree.map_err(|error| (ix, error))?);
    }
    if trees.last() != Some(&plan.tree) {
        return Err((groups.len().saturating_sub(1), "Together the groups do not make the files on disk.".into()));
    }
    Ok(trees)
}

/// Tries the groups in order in a temporary index. An error names the group that does not fit.
/// Empty groups must be left out. Leaves nothing behind in the repository.
pub fn check(git: &Git, plan: &Plan, groups: &[Vec<usize>]) -> Result<(), (usize, String)> {
    complete(plan, groups).map_err(|error| (0, error))?;
    let scratch = Scratch::new(git, false).map_err(|error| (0, error))?;
    trees(&scratch, plan, groups).map(|_| ())
}

/// Pieces that use a new name before the group that adds it, as (user's group, source's group, name).
pub fn early(plan: &Plan, groups: &[Vec<usize>]) -> Vec<(usize, usize, String)> {
    let place: HashMap<usize, usize> =
        groups.iter().enumerate().flat_map(|(at, group)| group.iter().map(move |&piece| (piece, at))).collect();
    let mut found: Vec<_> = plan
        .needs
        .iter()
        .filter_map(|need| {
            let (user, source) = (*place.get(&need.user)?, *place.get(&need.source)?);
            (user < source).then(|| (user, source, need.name.clone()))
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Makes one commit per group and moves the branch to the last one. The files on disk are not
/// touched. Only call this from a button the person pressed.
pub fn commit(git: &Git, plan: &Plan, groups: &[Group]) -> Result<Done, String> {
    if let Some(why) = refusal(git) {
        return Err(why);
    }
    let head = git.read(&["rev-parse", "HEAD"])?;
    if branch(git).as_deref() != Some(plan.branch.as_str()) || head.trim() != plan.head {
        return Err("The branch moved since this was read. Read the repository again.".into());
    }
    let groups: Vec<&Group> = groups.iter().filter(|group| !group.pieces.is_empty()).collect();
    if groups.is_empty() {
        return Err("There is nothing to commit.".into());
    }
    if let Some(at) = groups.iter().position(|group| group.title.trim().is_empty()) {
        return Err(format!("Commit {} has no title. Give it one first.", at + 1));
    }
    let pieces: Vec<Vec<usize>> = groups.iter().map(|group| group.pieces.clone()).collect();
    complete(plan, &pieces)?;

    let scratch = Scratch::new(git, true)?;
    if scratch.worktree()? != plan.tree {
        return Err("The files changed since this was read. Read the repository again.".into());
    }
    let trees = trees(&scratch, plan, &pieces)
        .map_err(|(at, error)| format!("Commit {} does not apply, so nothing was committed. {error}", at + 1))?;
    let mut commits: Vec<(String, String)> = Vec::new();
    for (tree, group) in trees.iter().zip(&groups) {
        let parent = commits.last().map_or(&plan.head, |(hash, _)| hash).clone();
        let title = group.title.trim();
        let hash = git.write(&["commit-tree", tree, "-p", &parent, "-F", "-"], Some(&format!("{title}\n")))?;
        commits.push((hash.trim().to_owned(), title.to_owned()));
    }
    let after = commits.last().map(|(hash, _)| hash.clone()).unwrap_or_default();
    let done = Done { branch: plan.branch.clone(), before: plan.head.clone(), after, commits };
    step(git, &done.branch, &done.before, &done.after, "split into commits")?;
    Ok(done)
}

/// Moves the branch and lets the index follow. Puts the branch back when the index cannot.
fn step(git: &Git, branch: &str, from: &str, to: &str, why: &str) -> Result<(), String> {
    let name = format!("refs/heads/{branch}");
    git.write(&["update-ref", "-m", why, &name, to, from], None)?;
    if let Err(error) = git.write(&["reset", "--mixed", "--quiet"], None) {
        return Err(match git.write(&["update-ref", "-m", "put back", &name, from, to], None) {
            Ok(_) => format!("Nothing was changed, because git could not update its index. {error}"),
            Err(second) => format!("The branch moved, but git could not update its index. {error} {second}"),
        });
    }
    Ok(())
}

/// Takes the commits back when nothing happened since. The files on disk are not touched.
pub fn undo(git: &Git, done: &Done) -> Result<(), String> {
    if let Some(why) = refusal(git) {
        return Err(why);
    }
    let head = git.read(&["rev-parse", "HEAD"])?;
    if branch(git).as_deref() != Some(done.branch.as_str()) || head.trim() != done.after {
        return Err("Something else happened on the branch since, so these commits stay.".into());
    }
    let pushed = git.read(&["for-each-ref", "--contains", &done.after, "--format=%(refname:short)", "refs/remotes"])?;
    if let Some(remote) = pushed.lines().next() {
        return Err(format!("These commits are on {remote} already, so they stay."));
    }
    step(git, &done.branch, &done.after, &done.before, "undo split into commits")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(old: &str, new: &str, blocks: Vec<Block>) -> File {
        File {
            path: "a.ts".into(),
            mode: None,
            patch: Vec::new(),
            old: Lines::new(old.into()),
            new: Lines::new(new.into()),
            blocks,
        }
    }

    #[test]
    fn spacing_leaves_a_mixed_block() {
        let file = file("a(1,2);\nb();\n", "a(1, 2);\nnew();\nb( );\n", Vec::new());
        let cut = split_spacing(Block { old: 0..2, new: 0..3, spacing: false }, &file);
        let seen: Vec<_> = cut.iter().map(|block| (block.old.clone(), block.new.clone(), block.spacing)).collect();
        assert_eq!(seen, [(0..1, 0..1, true), (1..1, 1..2, false), (1..2, 2..3, true)]);
    }

    #[test]
    fn code_wrapped_in_a_condition_stays_whole() {
        let file = file("run();\n", "if (x) {\n  run();\n}\n", Vec::new());
        let block = Block { old: 0..1, new: 0..3, spacing: false };
        assert_eq!(split_spacing(block.clone(), &file), [block]);
    }

    #[test]
    fn a_moved_indent_in_python_is_code() {
        let mut file = file("  go()\n", "    go()\n", Vec::new());
        let block = Block { old: 0..1, new: 0..1, spacing: false };
        assert!(split_spacing(block.clone(), &file)[0].spacing);
        file.path = "a.py".into();
        assert!(!split_spacing(block, &file)[0].spacing);
    }

    #[test]
    fn names_are_quoted_for_git() {
        assert_eq!(quoted("a/", "x \"y\"\té"), "\"a/x \\\"y\\\"\\011é\"".as_bytes());
    }
}
