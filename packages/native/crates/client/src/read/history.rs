//! A file's past: who wrote each line, the commits behind it, and which agent wrote the lines that
//! no commit has yet.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use serde_json::Value;

use crate::change::{self, FileStatus, LineKind};
use crate::git::Git;
use crate::model::{Id, MessageBody, Millis, Part, ToolKind, ToolPart, ToolState};
use crate::store::Store;

/// Commits read for one file. Following renames through more is slow and nobody scrolls that far.
pub const LOG_LIMIT: usize = 300;
const DAY: Millis = 86_400_000.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Commit {
    pub id: String,
    pub author: String,
    pub email: String,
    pub at: Millis,
    pub subject: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// Which of [`Blame::commits`] last changed it. Nothing while it is not committed.
    pub commit: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Blame {
    pub commits: Vec<Commit>,
    pub lines: Vec<Line>,
}

impl Blame {
    /// Text that no commit has, for a file git does not know.
    fn fresh(text: &str) -> Self {
        let lines = text.lines().map(|line| Line { text: line.to_owned(), commit: None }).collect();
        Self { commits: Vec::new(), lines }
    }

    pub fn text(&self) -> String {
        self.lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n")
    }
}

/// Reads `git blame --porcelain`. Details of a commit come with its first line only.
pub fn parse_blame(text: &str) -> Blame {
    let mut blame = Blame::default();
    let mut known: HashMap<&str, usize> = HashMap::new();
    let mut current: Option<usize> = None;
    for raw in text.split('\n') {
        if let Some(line) = raw.strip_prefix('\t') {
            let text = line.strip_suffix('\r').unwrap_or(line).to_owned();
            blame.lines.push(Line { text, commit: current });
            continue;
        }
        let (word, rest) = raw.split_once(' ').unwrap_or((raw, ""));
        if word.len() >= 40 && word.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            if word.bytes().all(|byte| byte == b'0') {
                current = None;
                continue;
            }
            current = Some(*known.entry(word).or_insert_with(|| {
                blame.commits.push(Commit { id: word.to_owned(), ..Default::default() });
                blame.commits.len() - 1
            }));
            continue;
        }
        let Some(commit) = current.and_then(|ix| blame.commits.get_mut(ix)) else { continue };
        match word {
            "author" => rest.clone_into(&mut commit.author),
            "author-mail" => rest.trim_matches(['<', '>']).clone_into(&mut commit.email),
            "author-time" => commit.at = rest.parse::<f64>().unwrap_or_default() * 1000.0,
            "summary" => rest.clone_into(&mut commit.subject),
            _ => {}
        }
    }
    blame
}

/// Blames the file on disk, or as it was at a revision. `old` is where a file that was renamed on
/// disk, but not in a commit yet, came from.
pub fn blame(git: &Git, path: &str, old: Option<&str>, at: Option<&str>) -> Result<Blame, String> {
    let read = |args: &[&str]| -> Result<Blame, String> {
        let text = git.read(args)?;
        if text.contains('\0') {
            return Err(format!("{path} is not a text file."));
        }
        Ok(parse_blame(&text))
    };
    if let Some(revision) = at {
        return read(&["blame", "--porcelain", revision, "--", path]);
    }
    let text = git.file(None, path)?;
    if text.contains('\0') {
        return Err(format!("{path} is not a text file."));
    }
    if committed(git, path) {
        return read(&["blame", "--porcelain", "--", path]);
    }
    match old.filter(|old| committed(git, old)) {
        Some(old) => read(&["blame", "--porcelain", "--contents", path, "HEAD", "--", old]),
        None => Ok(Blame::fresh(&text)),
    }
}

/// Whether the last commit has this file.
pub fn committed(git: &Git, path: &str) -> bool {
    git.read(&["cat-file", "-e", &format!("HEAD:{path}")]).is_ok()
}

/// One commit that touched the file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub commit: Commit,
    /// Names from "Co-Authored-By" lines, which is how agents sign what they helped with.
    pub with: Vec<String>,
    pub parent: Option<String>,
    /// The file's name after this commit, and before it when the commit renamed it.
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    /// Lines added and removed. Nothing for binary files and merges.
    pub counts: Option<(u32, u32)>,
}

impl Entry {
    /// The revision and the name to look at to see the file before this commit.
    pub fn before(&self) -> Option<(String, String)> {
        if self.status == FileStatus::Added {
            return None;
        }
        Some((self.parent.clone()?, self.old_path.clone().unwrap_or_else(|| self.path.clone())))
    }
}

const FORMAT: &str =
    "--format=%x01%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1f%(trailers:key=Co-Authored-By,valueonly,separator=%x1d)";

/// The commits of a file, newest first, followed through renames.
pub fn log(git: &Git, path: &str) -> Result<Vec<Entry>, String> {
    if git.read(&["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
        return Ok(Vec::new());
    }
    let limit = format!("-n{LOG_LIMIT}");
    let args = ["log", "-z", "--follow", "--raw", "--numstat", "-M", "--no-show-signature", &limit, FORMAT, "--", path];
    git.read(&args).map(|text| parse_log(&text, path))
}

fn parse_log(text: &str, path: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    // Merges list no file, so they take the name the newer commit left off with.
    let mut name = path.to_owned();
    for record in text.split('\u{1}').skip(1) {
        let mut fields = record.split('\0');
        let head: Vec<&str> = fields.next().unwrap_or_default().split('\u{1f}').collect();
        let [id, parents, author, email, at, subject, with] = head[..] else { continue };
        let mut entry = Entry {
            commit: Commit {
                id: id.to_owned(),
                author: author.to_owned(),
                email: email.to_owned(),
                at: at.parse::<f64>().unwrap_or_default() * 1000.0,
                subject: subject.to_owned(),
            },
            with: with
                .split('\u{1d}')
                .map(|name| name.split('<').next().unwrap_or(name).trim().to_owned())
                .filter(|name| !name.is_empty())
                .collect(),
            parent: parents.split(' ').next().filter(|id| !id.is_empty()).map(str::to_owned),
            path: name.clone(),
            ..Default::default()
        };
        while let Some(field) = fields.next() {
            let field = field.trim_start_matches('\n');
            if let Some(raw) = field.strip_prefix(':') {
                entry.status = match raw.rsplit(' ').next().and_then(|status| status.chars().next()) {
                    Some('A') => FileStatus::Added,
                    Some('D') => FileStatus::Deleted,
                    Some('R' | 'C') => FileStatus::Renamed,
                    _ => FileStatus::Modified,
                };
                let first = fields.next().unwrap_or_default().to_owned();
                if entry.status == FileStatus::Renamed {
                    entry.path = fields.next().unwrap_or_default().to_owned();
                    entry.old_path = Some(first);
                } else {
                    entry.path = first;
                }
                continue;
            }
            let mut counts = field.splitn(3, '\t');
            if let (Some(Ok(added)), Some(Ok(removed))) =
                (counts.next().map(str::parse::<u32>), counts.next().map(str::parse::<u32>))
            {
                entry.counts = Some((added, removed));
            }
        }
        name = entry.old_path.clone().unwrap_or_else(|| entry.path.clone());
        entries.push(entry);
    }
    entries
}

/// How much of a file one author wrote. No author stands for lines that are not committed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
    pub author: Option<String>,
    pub lines: usize,
    /// Whole percent. The shares of a file add up to 100.
    pub percent: usize,
}

/// Who wrote how much of the file, most first, and what is not committed last.
pub fn shares(blame: &Blame) -> Vec<Share> {
    let mut shares: Vec<Share> = Vec::new();
    for line in &blame.lines {
        let author = line.commit.and_then(|ix| blame.commits.get(ix)).map(|commit| commit.author.as_str());
        match shares.iter_mut().find(|share| share.author.as_deref() == author) {
            Some(share) => share.lines += 1,
            None => shares.push(Share { author: author.map(str::to_owned), lines: 1, percent: 0 }),
        }
    }
    let total = blame.lines.len().max(1);
    for share in &mut shares {
        share.percent = share.lines * 100 / total;
    }
    let missing = 100usize.saturating_sub(shares.iter().map(|share| share.percent).sum());
    let mut order: Vec<usize> = (0..shares.len()).collect();
    order.sort_by_key(|&ix| std::cmp::Reverse(shares[ix].lines * 100 % total));
    for ix in order.into_iter().take(missing) {
        shares[ix].percent += 1;
    }
    shares.sort_by_key(|share| (share.author.is_none(), std::cmp::Reverse(share.lines)));
    shares
}

/// A colour number for each name: the same name gets the same number in every file unless two
/// names of this file would clash, and then the later one takes the next free number.
pub fn slots(names: &[String], colours: usize) -> Vec<usize> {
    let mut used = HashSet::new();
    names
        .iter()
        .map(|name| {
            let hash = name
                .bytes()
                .fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
            let first = (hash % colours.max(1) as u64) as usize;
            let slot = (0..colours).map(|step| (first + step) % colours).find(|slot| !used.contains(slot));
            let slot = slot.unwrap_or(first);
            used.insert(slot);
            slot
        })
        .collect()
}

/// 0 up to a day old, 1 up to a week, 2 up to thirty days, 3 older.
pub fn age(at: Millis, now: Millis) -> usize {
    match (now - at) / DAY {
        days if days <= 1.0 => 0,
        days if days <= 7.0 => 1,
        days if days <= 30.0 => 2,
        _ => 3,
    }
}

/// Neighbours with the same key, as ranges.
pub fn blocks<K: PartialEq>(keys: &[K]) -> Vec<Range<usize>> {
    let mut blocks: Vec<Range<usize>> = Vec::new();
    for ix in 0..keys.len() {
        match blocks.last_mut() {
            Some(block) if keys[block.start] == keys[ix] => block.end = ix + 1,
            _ => blocks.push(ix..ix + 1),
        }
    }
    blocks
}

/// A finished tool call that may have written the file, and where its session runs.
#[derive(Clone, Debug)]
pub struct Call {
    pub session: Id,
    pub directory: String,
    pub part: ToolPart,
}

/// The finished edits of these sessions that name a file called like one of `paths`. Copies little,
/// so the UI thread can call it and leave the rest to a worker.
pub fn calls(store: &Store, family: &[Id], paths: &[&str]) -> Vec<Call> {
    let names: Vec<&str> = paths.iter().filter_map(|path| path.rsplit('/').next()).collect();
    let named = |path: &str| path.rsplit(['/', '\\']).next().is_some_and(|name| names.contains(&name));
    let mut found = Vec::new();
    for id in family {
        let (Some(session), Some(transcript)) = (store.session(id), store.transcript(id)) else { continue };
        for message in &transcript.messages {
            let MessageBody::Assistant(assistant) = &message.body else { continue };
            for part in &assistant.content {
                let Part::Tool(part) = part else { continue };
                if ToolKind::of(&part.name) != ToolKind::Edit || !touched(part).into_iter().any(named) {
                    continue;
                }
                let directory = session.info.location.directory.clone();
                found.push(Call { session: id.clone(), directory, part: part.clone() });
            }
        }
    }
    found
}

fn text<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| value.get(key)?.as_str())
}

const PATH: [&str; 4] = ["path", "filePath", "file_path", "file"];

/// The files a finished call says it changed.
fn touched(part: &ToolPart) -> Vec<&str> {
    let ToolState::Completed { input, metadata, .. } = &part.state else { return Vec::new() };
    let files = metadata.get("files").and_then(Value::as_array).into_iter().flatten();
    files.filter_map(|file| text(file, &PATH)).chain(text(input, &PATH)).collect()
}

/// Text that one call put into the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub session: Id,
    pub at: Millis,
    passages: Vec<Passage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// Lines around and inside a change, as the tool reported the result.
    Hunk,
    /// The complete file. It also holds lines that were there before.
    Whole,
    /// Replaced text. Its first and last line may start or end in the middle of a line.
    Piece,
}

#[derive(Clone, Debug, PartialEq)]
struct Passage {
    shape: Shape,
    /// The text, and whether this call wrote it rather than passed over it.
    lines: Vec<(String, bool)>,
}

/// What the calls wrote into the file named by `paths`, oldest first. A path counts only when it
/// leads into one of `roots`, the names the repository's folder goes by.
pub fn edits(calls: &[Call], roots: &[String], paths: &[&str]) -> Vec<Edit> {
    let mut edits: Vec<Edit> = calls
        .iter()
        .filter_map(|call| {
            let ours = |path: &str| {
                let inside = roots.iter().find_map(|root| relative(path, &call.directory, root));
                inside.is_some_and(|inside| paths.contains(&inside.as_str()))
            };
            let passages = passages(&call.part, ours);
            let at = call.part.time.completed.unwrap_or(call.part.time.created);
            (!passages.is_empty()).then(|| Edit { session: call.session.clone(), at, passages })
        })
        .collect();
    edits.sort_by(|a, b| a.at.total_cmp(&b.at));
    edits
}

/// The names the repository's folder goes by: where git says it is, and the way there that the
/// session uses, which can lead through a link.
pub fn roots(git: &Git, directory: &str) -> Vec<String> {
    let mut roots = vec![git.root.display().to_string()];
    let here = Git { root: directory.into() };
    if let Ok(prefix) = here.read(&["rev-parse", "--show-prefix"]) {
        let directory = slashes(directory);
        let inside = prefix.trim_end_matches(['\r', '\n']).trim_end_matches('/');
        if let Some(root) = directory.strip_suffix(inside) {
            roots.push(root.trim_end_matches('/').to_owned());
        }
    }
    roots
}

fn slashes(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_owned()
}

/// A path a tool was given, relative to the repository. Nothing when it leads somewhere else.
fn relative(path: &str, directory: &str, root: &str) -> Option<String> {
    let path = slashes(path);
    let drive = path.as_bytes().get(1) == Some(&b':');
    let full = if drive || path.starts_with('/') { path } else { format!("{}/{path}", slashes(directory)) };
    let mut parts: Vec<&str> = Vec::new();
    for part in full.split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let root = slashes(root);
    let root: Vec<&str> = root.split('/').collect();
    // Windows writes the same folder in more than one case.
    let windows = root.first().is_some_and(|first| first.ends_with(':'));
    let same = |a: &str, b: &str| if windows { a.eq_ignore_ascii_case(b) } else { a == b };
    let inside = parts.len() > root.len() && root.iter().zip(&parts).all(|(a, b)| same(a, b));
    inside.then(|| parts[root.len()..].join("/"))
}

fn passages(part: &ToolPart, ours: impl Fn(&str) -> bool) -> Vec<Passage> {
    let ToolState::Completed { input, metadata, .. } = &part.state else { return Vec::new() };
    let path = text(input, &PATH);
    // The tool's own report of the result is exact, so the input only counts without one.
    let listed = metadata.get("files").and_then(Value::as_array).into_iter().flatten();
    let mut patches: Vec<&str> = listed
        .filter(|file| text(file, &PATH).is_some_and(&ours))
        .filter_map(|file| text(file, &["patch", "diff"]))
        .collect();
    if patches.is_empty() && path.is_some_and(&ours) {
        patches.extend(text(metadata, &["diff", "patch"]));
    }
    let hunks: Vec<Passage> = patches.into_iter().flat_map(hunks).collect();
    if !hunks.is_empty() {
        return hunks;
    }
    if !path.is_some_and(ours) {
        return Vec::new();
    }
    if let Some(content) = text(input, &["content"]) {
        let lines = content.lines().map(|line| (line.to_owned(), true)).collect();
        return vec![Passage { shape: Shape::Whole, lines }];
    }
    let several = input.get("edits").and_then(Value::as_array).into_iter().flatten();
    several
        .chain(std::iter::once(input))
        .filter_map(|edit| {
            let new = text(edit, &["newString", "newText", "new_string"])?;
            let old = text(edit, &["oldString", "oldText", "old_string"]).unwrap_or_default();
            let old: HashSet<&str> = old.lines().collect();
            let lines = new.lines().map(|line| (line.to_owned(), !old.contains(line))).collect();
            Some(Passage { shape: Shape::Piece, lines })
        })
        .collect()
}

fn hunks(patch: &str) -> Vec<Passage> {
    let files = change::parse(patch);
    let hunks = files.iter().flat_map(|file| &file.hunks);
    hunks
        .map(|hunk| {
            let kept = hunk.lines.iter().filter(|line| line.kind != LineKind::Removed);
            let lines = kept.map(|line| (line.text.clone(), line.kind == LineKind::Added)).collect();
            Passage { shape: Shape::Hunk, lines }
        })
        .filter(|passage| passage.lines.iter().any(|line| line.1))
        .collect()
}

/// Which edit wrote a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    /// Index into the edits.
    pub edit: usize,
    /// The edit wrote only a part of the line.
    pub part: bool,
}

/// How much a line says. Brackets and blank lines are everywhere, so alone they prove nothing.
fn weight(line: &str) -> usize {
    line.chars().filter(|c| c.is_alphanumeric()).count()
}

const TELLING: usize = 8;

/// Finds the edit behind each line that is not committed. Only text the session really wrote
/// counts: a line matches when it is the same, and a line that says little only matches beside
/// one that says enough. Everything else stays without an answer.
pub fn attribute(blame: &Blame, edits: &[Edit]) -> Vec<Option<Found>> {
    let mut best: Vec<Option<(usize, Found)>> = vec![None; blame.lines.len()];
    let open = |ix: usize| blame.lines.get(ix).is_some_and(|line| line.commit.is_none());
    let is = |ix: usize, text: &str| blame.lines.get(ix).is_some_and(|line| line.text == text);
    for (edit, passage) in edits.iter().enumerate().flat_map(|(ix, edit)| edit.passages.iter().map(move |p| (ix, p))) {
        let mut places: HashMap<&str, Vec<usize>> = HashMap::new();
        for (at, (text, _)) in passage.lines.iter().enumerate().filter(|(_, line)| weight(&line.0) >= TELLING) {
            places.entry(text).or_default().push(at);
        }
        let mut seen = HashSet::new();
        for line in (0..blame.lines.len()).filter(|&ix| open(ix)) {
            for &at in places.get(blame.lines[line].text.as_str()).into_iter().flatten() {
                let back = (1..=line.min(at)).take_while(|&n| is(line - n, &passage.lines[at - n].0)).count();
                let (from, start) = (line - back, at - back);
                if !seen.insert((from, start)) {
                    continue;
                }
                let run = passage.lines[start..].iter().enumerate();
                let run: Vec<bool> = run.take_while(|(n, l)| is(from + n, &l.0)).map(|(_, l)| l.1).collect();
                let wrote = |n: usize| run[n] && open(from + n);
                let score = (0..run.len()).map(|n| weight(&blame.lines[from + n].text)).sum::<usize>();
                if !(0..run.len()).any(|n| wrote(n) && weight(&blame.lines[from + n].text) >= TELLING) {
                    continue;
                }
                for n in (0..run.len()).filter(|&n| wrote(n)) {
                    let slot = &mut best[from + n];
                    // A whole file repeats what others wrote before, so it never takes a line over.
                    if slot.is_none_or(|(known, _)| passage.shape != Shape::Whole && score >= known) {
                        *slot = Some((score, Found { edit, part: false }));
                    }
                }
            }
        }
    }
    for (edit, passage) in edits.iter().enumerate().flat_map(|(ix, edit)| edit.passages.iter().map(move |p| (ix, p))) {
        let [(only, true)] = passage.lines.as_slice() else { continue };
        if passage.shape != Shape::Piece || weight(only) < TELLING {
            continue;
        }
        for line in (0..blame.lines.len()).filter(|&ix| open(ix)) {
            if best[line].is_none() && blame.lines[line].text.contains(only.trim()) {
                best[line] = Some((0, Found { edit, part: true }));
            }
        }
    }
    best.into_iter().map(|found| found.map(|(_, found)| found)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_trailers_renames_and_merges_from_a_log() {
        let text = "\u{1}c3\u{1f}c2 x1\u{1f}Mara\u{1f}m@x\u{1f}30\u{1f}merge\u{1f}\0\
            \u{1}c2\u{1f}c1\u{1f}Theo\u{1f}t@x\u{1f}20\u{1f}move\u{1f}Claude Opus <a@b>\u{1d}Mara <m@x>\0\n\
            :100644 100644 1 2 R066\0old é.ts\0new.ts\x001\t2\t\0old é.ts\0new.ts\0\
            \u{1}c1\u{1f}\u{1f}Mara\u{1f}m@x\u{1f}10\u{1f}start\u{1f}\0\n:000000 100644 0 1 A\0old é.ts\0-\t-\told é.ts\0";
        let entries = parse_log(text, "new.ts");
        assert_eq!(entries.len(), 3);
        assert_eq!((entries[0].path.as_str(), entries[0].counts), ("new.ts", None));
        assert_eq!(entries[1].with, ["Claude Opus", "Mara"]);
        assert_eq!(entries[1].counts, Some((1, 2)));
        assert_eq!(entries[1].before(), Some(("c1".into(), "old é.ts".into())));
        assert_eq!((entries[2].status, entries[2].before()), (FileStatus::Added, None));
    }

    #[test]
    fn a_path_counts_only_inside_the_repository() {
        let inside = |path, directory, root| relative(path, directory, root);
        assert_eq!(inside("src/a.ts", "/w/repo", "/w/repo").as_deref(), Some("src/a.ts"));
        assert_eq!(inside("../b.ts", "/w/repo/app", "/w/repo/").as_deref(), Some("b.ts"));
        assert_eq!(inside("d:\\w\\Repo\\src\\a.ts", "", "D:/w/repo").as_deref(), Some("src/a.ts"));
        assert_eq!(inside("src/a.ts", "/w/repo-two", "/w/repo"), None);
        assert_eq!(inside("/w/repo-two/a.ts", "/w/repo", "/w/repo"), None);
    }

    #[test]
    fn colours_stay_apart_and_stay_the_same() {
        let names: Vec<String> = ["Mara", "Theo", "Agent", "Ana", "Bo", "Cy"].map(str::to_owned).to_vec();
        let all = slots(&names, 6);
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), 6);
        assert_eq!(slots(&names[..1], 6)[0], all[0]);
        assert_eq!(slots(&names, 4).len(), 6);
    }
}
