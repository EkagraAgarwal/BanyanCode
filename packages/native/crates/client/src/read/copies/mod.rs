//! New code that repeats code the repository already has. Names and literals are reduced to
//! classes, so a copy with other names is still found; how alike two places are counts the words.

mod names;
mod tokens;

use std::collections::HashSet;
use std::ops::Range;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::change::{FileChange, FileStatus, LineKind};
use crate::git::Git;
use tokens::{TEXT, Token, cut};

/// How short a repeat may be and still count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Reach {
    Short,
    #[default]
    Normal,
    Long,
}

struct Limits {
    tokens: usize,
    lines: usize,
    /// Tokens in one fingerprint, and how many fingerprints compete for one place in the index.
    gram: usize,
    window: usize,
    /// The least share of words that must be the same, below which only the shape repeats.
    alike: f32,
    /// The same for less than `SHORT` tokens, where the same shape comes about by chance.
    short_alike: f32,
}

impl Reach {
    pub fn lines(self) -> usize {
        self.limits().lines
    }

    pub fn tokens(self) -> usize {
        self.limits().tokens
    }

    fn limits(self) -> Limits {
        match self {
            Self::Short => Limits { tokens: 16, lines: 1, gram: 8, window: 4, alike: 0.4, short_alike: 0.45 },
            Self::Normal => Limits { tokens: 30, lines: 4, gram: 12, window: 8, alike: 0.35, short_alike: 0.6 },
            Self::Long => Limits { tokens: 90, lines: 10, gram: 14, window: 12, alike: 0.3, short_alike: 0.6 },
        }
    }
}

/// Files above this size are rarely written by hand.
const FILE_LIMIT: u64 = 300_000;
/// What one search reads at most, so a very large repository stays bearable.
const TOTAL_LIMIT: u64 = 80_000_000;
/// Two matches this many tokens and lines apart belong to one repeat.
const GAP: usize = 18;
const LINE_GAP: u32 = 10;
/// Places looked at for one fingerprint in one file. More than this is a table, not a copy.
const HITS: usize = 48;
/// Pairs returned at most, largest first.
pub const PAIRS: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// One-based number in the file.
    pub number: u32,
    /// Without the indentation that the whole block shares.
    pub text: String,
    /// Words that the other place does not have here.
    pub differs: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: String,
    pub lines: Vec<Line>,
    /// The first function that starts inside.
    pub function: Option<String>,
}

impl Place {
    pub fn first(&self) -> u32 {
        self.lines.first().map_or(1, |line| line.number)
    }

    pub fn last(&self) -> u32 {
        self.lines.last().map_or(1, |line| line.number)
    }
}

/// Where else the same new code stands.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Spot {
    pub path: String,
    pub first: u32,
    pub last: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    /// The place this change added.
    pub new: Place,
    pub old: Place,
    /// Whether `old` was added by the same change.
    pub both_new: bool,
    /// Lines beside each other, as indices into the two places.
    pub rows: Vec<(Option<usize>, Option<usize>)>,
    pub tokens: usize,
    /// Share of the words and signs that are the same, 0 to 1.
    pub alike: f32,
    pub more: Vec<Spot>,
}

impl Pair {
    pub fn percent(&self) -> u32 {
        // Only a true copy may say 100.
        if self.alike >= 1.0 { 100 } else { ((self.alike * 100.0).round() as u32).min(99) }
    }

    /// Stays the same while neither block changes, wherever they move to.
    pub fn key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = rustc_hash::FxHasher::default();
        for place in [&self.new, &self.old] {
            place.path.hash(&mut hasher);
            place.lines.iter().for_each(|line| line.text.hash(&mut hasher));
        }
        hasher.finish()
    }
}

/// A new function whose name means about the same as that of an existing one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimilarName {
    pub new: Named,
    pub old: Named,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub name: String,
    pub path: String,
    pub line: u32,
}

/// What a search looked at, so an empty answer can be judged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub files: usize,
    pub lines: usize,
    /// Files with new code, and the new lines in them that hold code.
    pub new_files: usize,
    pub new_lines: usize,
    /// Documents, data and settings.
    pub data: usize,
    pub generated: usize,
    pub large: usize,
    /// Binary, or gone by the time it was read.
    pub unreadable: usize,
    /// Files left out because the repository is very large.
    pub beyond: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Largest first.
    pub pairs: Vec<Pair>,
    pub names: Vec<SimilarName>,
    pub seen: Seen,
    /// Blocks that repeat code which this change removed somewhere else.
    pub moved: usize,
    /// Pairs beyond the limit.
    pub left_out: usize,
    /// Files whose content on disk is not what the change says.
    pub stale: Vec<String>,
}

/// Compares the added lines of a change with each other and with the rest of the repository.
pub fn find(git: &Git, changes: &[FileChange], reach: Reach) -> Result<Report, String> {
    let files = git.files()?;
    let read = |path: &str| {
        let path = git.root.join(path);
        let size = std::fs::metadata(&path).ok()?.len();
        if size > FILE_LIMIT {
            return Some(Content::Large);
        }
        std::fs::read(path).ok().map(Content::Bytes)
    };
    Ok(compare(&files, read, changes, reach))
}

pub enum Content {
    Bytes(Vec<u8>),
    Large,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Skip {
    Data,
    Generated,
    Large,
    Unreadable,
}

fn skip_by_name(path: &str) -> Option<Skip> {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let folders = ["node_modules", "vendor", "dist", "build", "target", "generated", "gen", "__generated__", ".git"];
    if lower.split('/').rev().skip(1).any(|folder| folders.contains(&folder))
        || [".min.js", ".min.css", ".gen.ts", ".gen.go", ".pb.go", "_pb2.py", ".g.dart", ".d.ts"]
            .iter()
            .any(|end| name.ends_with(end))
        || name.ends_with(".lock")
        || matches!(name, "package-lock.json" | "pnpm-lock.yaml" | "go.sum" | "bun.lockb")
    {
        return Some(Skip::Generated);
    }
    let end = name.rsplit_once('.').map(|(_, end)| end)?;
    matches!(
        end,
        "json"
            | "jsonc"
            | "json5"
            | "jsonl"
            | "yml"
            | "yaml"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "env"
            | "properties"
            | "plist"
            | "csv"
            | "tsv"
            | "xml"
            | "svg"
            | "txt"
            | "md"
            | "mdx"
            | "rst"
            | "adoc"
            | "snap"
            | "po"
            | "patch"
            | "diff"
            | "log"
            | "tex"
            | "ipynb"
            | "map"
            | "wgsl.bin"
            | "pem"
            | "crt"
    )
    .then_some(Skip::Data)
}

/// Text that a person would read, or why not.
fn readable(content: Option<Content>) -> Result<String, Skip> {
    let bytes = match content {
        Some(Content::Bytes(bytes)) if bytes.len() as u64 <= FILE_LIMIT => bytes,
        Some(_) => return Err(Skip::Large),
        None => return Err(Skip::Unreadable),
    };
    let text = String::from_utf8(bytes).map_err(|_| Skip::Unreadable)?;
    if text.contains('\0') {
        return Err(Skip::Unreadable);
    }
    let head: String = text.lines().take(5).collect::<Vec<_>>().join("\n");
    let marked = ["@generated", "DO NOT EDIT", "Do not edit", "auto-generated", "Autogenerated", "autogenerated"];
    // Minified code has a few very long lines.
    let dense = text.len() > 2_000 && text.len() / (text.bytes().filter(|&byte| byte == b'\n').count() + 1) > 250;
    if dense || marked.iter().any(|mark| head.contains(mark)) {
        return Err(Skip::Generated);
    }
    Ok(text)
}

/// A file cut into tokens.
struct Side {
    path: String,
    text: String,
    /// Where each line of `text` starts.
    starts: Vec<u32>,
    /// Line numbers in the file, when `text` holds only parts of it.
    numbers: Option<Vec<u32>>,
    tokens: Vec<Token>,
    /// Which tokens this change added. Empty for a file that did not change.
    added: Vec<bool>,
}

impl Side {
    fn new(path: &str, text: String, numbers: Option<Vec<u32>>) -> Side {
        let tokens = cut(&text, path);
        let starts = std::iter::once(0)
            .chain(text.bytes().enumerate().filter(|(_, byte)| *byte == b'\n').map(|(ix, _)| ix as u32 + 1))
            .collect();
        Side { path: path.to_owned(), text, starts, numbers, tokens, added: Vec::new() }
    }

    fn is_new(&self, ix: usize) -> bool {
        self.added.get(ix).copied().unwrap_or(false)
    }

    /// How many lines hold these tokens.
    fn filled(&self, range: &Range<usize>) -> usize {
        self.tokens[range.clone()].chunk_by(|a, b| a.line == b.line).count()
    }

    fn number(&self, line: u32) -> u32 {
        match &self.numbers {
            Some(numbers) => numbers.get(line as usize).copied().unwrap_or(1),
            None => line + 1,
        }
    }

    /// The first token on the line of this one.
    fn line_start(&self, mut ix: usize) -> usize {
        while ix > 0 && !self.tokens[ix].first_on_line {
            ix -= 1;
        }
        ix
    }

    /// The last token on the line of this one.
    fn line_end(&self, mut ix: usize) -> usize {
        while self.tokens.get(ix + 1).is_some_and(|next| !next.first_on_line) {
            ix += 1;
        }
        ix
    }

    fn line(&self, line: u32) -> &str {
        let from = self.starts.get(line as usize).copied().unwrap_or(0) as usize;
        let to = self.starts.get(line as usize + 1).map_or(self.text.len(), |&next| next as usize - 1);
        let text = self.text.get(from..to).unwrap_or_default();
        text.strip_suffix('\r').unwrap_or(text)
    }

    /// A changed file with its new tokens marked. The second value says that the disk disagrees.
    fn changed(change: &FileChange, disk: Option<String>) -> (Side, bool) {
        let shown = |text: &str| {
            let lines: Vec<&str> = text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
            change.lines().all(|line| {
                line.new.is_none_or(|number| lines.get(number as usize - 1).is_some_and(|text| *text == line.text))
            })
        };
        let disk = disk.filter(|text| shown(text));
        let stale = disk.is_none();
        let mut side = match disk {
            Some(text) => Side::new(&change.path, text, None),
            None => {
                let new = || change.lines().filter(|line| line.new.is_some());
                let text = new().map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n");
                Side::new(&change.path, text, Some(new().filter_map(|line| line.new).collect()))
            }
        };
        let mut added: FxHashSet<u32> = FxHashSet::default();
        for hunk in &change.hunks {
            let lines: Vec<_> = hunk.lines.iter().filter(|line| line.kind != LineKind::Removed).collect();
            // Git likes to call the closing bracket of a new block unchanged.
            let filler = |text: &str| text.chars().all(|c| c.is_whitespace() || "{}()[];,".contains(c));
            for (ix, line) in lines.iter().enumerate() {
                let near =
                    |line: Option<&&&crate::change::ChangeLine>| line.is_some_and(|line| line.kind == LineKind::Added);
                let between = || {
                    filler(&line.text)
                        && near(lines[..ix].iter().rfind(|line| !filler(&line.text)).as_ref())
                        && near(lines[ix..].iter().find(|line| !filler(&line.text)).as_ref())
                };
                if line.kind == LineKind::Added || between() {
                    added.extend(line.new);
                }
            }
        }
        side.added = side.tokens.iter().map(|token| added.contains(&side.number(token.line))).collect();
        let (mut run, mut last) = (0, None::<(u32, bool, u32)>);
        for ix in 0..side.tokens.len() {
            let token = side.tokens[ix];
            let number = side.number(token.line);
            let here = (token.run, side.added[ix], number);
            // Parts of a file that were not beside each other must not read as one.
            let apart = side.numbers.is_some() && last.is_some_and(|last| number > last.2 + 1);
            if last.is_some_and(|last| (last.0, last.1) != (here.0, here.1)) || apart {
                run += 1;
            }
            last = Some(here);
            side.tokens[ix].run = run;
        }
        (side, stale)
    }
}

const BASE: u64 = 0x100_0000_01b3;

/// The hash of every run of `gram` tokens, by the index it starts at.
fn grams(tokens: &[Token], gram: usize, of: impl Fn(&Token) -> u32, mut each: impl FnMut(usize, u64)) {
    if tokens.len() < gram {
        return;
    }
    let lead = (1..gram).fold(1u64, |power, _| power.wrapping_mul(BASE));
    let mut sum = 0u64;
    for (ix, token) in tokens.iter().enumerate() {
        if ix >= gram {
            sum = sum.wrapping_sub(lead.wrapping_mul(u64::from(of(&tokens[ix - gram])) + 1));
        }
        sum = sum.wrapping_mul(BASE).wrapping_add(u64::from(of(token)) + 1);
        if ix + 1 >= gram && tokens[ix + 1 - gram].run == token.run {
            // Mixed, so that the smallest value of a window is a fair pick.
            let mixed = (sum ^ (sum >> 29)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            each(ix + 1 - gram, mixed ^ (mixed >> 32));
        }
    }
}

/// Fingerprints of the new code: file and token.
type Index = FxHashMap<u64, Vec<(u32, u32)>>;

/// Keeps the smallest hash of every window, so any repeat longer than a window is seen.
fn index(sides: &[Side], limits: &Limits) -> Index {
    let mut index = Index::default();
    for (file, side) in sides.iter().enumerate() {
        let mut found: Vec<(usize, u64)> = Vec::new();
        grams(
            &side.tokens,
            limits.gram,
            |token| token.class,
            |at, hash| {
                let mut classes: Vec<u32> = side.tokens[at..at + limits.gram].iter().map(|token| token.class).collect();
                classes.sort_unstable();
                classes.dedup();
                if side.is_new(at) && classes.len() > 3 {
                    found.push((at, hash));
                }
            },
        );
        let mut last = None;
        for start in 0..found.len() {
            let window = &found[start..found.len().min(start + limits.window)];
            // The first windows of a run are shorter when the run is.
            let Some(&(at, hash)) = window.iter().min_by_key(|(at, hash)| (*hash, std::cmp::Reverse(*at))) else {
                continue;
            };
            if last != Some(at) {
                index.entry(hash).or_default().push((file as u32, at as u32));
                last = Some(at);
            }
        }
    }
    index.values_mut().for_each(|places| {
        places.sort_unstable();
        places.dedup();
    });
    index
}

/// The same classes in both files, `len` tokens long.
#[derive(Clone, Copy, Debug)]
struct Match {
    new: usize,
    old: usize,
    len: usize,
}

#[derive(Clone, Debug)]
struct Chain {
    file: usize,
    parts: Vec<Match>,
}

impl Chain {
    fn new_range(&self) -> Range<usize> {
        let (first, last) = (self.parts[0], self.parts[self.parts.len() - 1]);
        first.new..last.new + last.len
    }

    fn old_range(&self) -> Range<usize> {
        let (first, last) = (self.parts[0], self.parts[self.parts.len() - 1]);
        first.old..last.old + last.len
    }
}

/// Finds where `old` repeats the new code. `same` is its place among the changed files.
fn scan(old: &Side, same: Option<usize>, news: &[Side], index: &Index, limits: &Limits) -> Vec<Chain> {
    let mut matches: Vec<(usize, Match)> = Vec::new();
    // For each diagonal, up to which new token it is already matched.
    let mut done: FxHashMap<(u32, i64), usize> = FxHashMap::default();
    let mut hits: FxHashMap<u64, usize> = FxHashMap::default();
    grams(
        &old.tokens,
        limits.gram,
        |token| token.class,
        |at, hash| {
            let Some(places) = index.get(&hash) else { return };
            let count = hits.entry(hash).or_default();
            *count += 1;
            if *count > HITS {
                return;
            }
            for &(file, new_at) in places.iter().take(HITS) {
                let (new_at, side) = (new_at as usize, &news[file as usize]);
                let own = same == Some(file as usize);
                // Two new blocks meet twice. Only the later one counts as the repeat.
                if old.is_new(at) && same.is_some_and(|same| (same, at) >= (file as usize, new_at)) {
                    continue;
                }
                let diagonal = (file, new_at as i64 - at as i64);
                if done.get(&diagonal).is_some_and(|&end| new_at < end) {
                    continue;
                }
                let alike = |a: usize, b: usize| {
                    let (Some(x), Some(y)) = (side.tokens.get(a), old.tokens.get(b)) else { return false };
                    x.class == y.class
                };
                if !(0..limits.gram).all(|step| alike(new_at + step, at + step)) {
                    continue;
                }
                // A block must not grow into the one it is compared with.
                let room = if own { new_at.abs_diff(at) } else { usize::MAX };
                if room < limits.gram {
                    continue;
                }
                let (new_run, old_run) = (side.tokens[new_at].run, old.tokens[at].run);
                let same_run = |a: usize, b: usize| {
                    side.tokens.get(a).is_some_and(|t| t.run == new_run)
                        && old.tokens.get(b).is_some_and(|t| t.run == old_run)
                };
                let mut len = limits.gram;
                while len < room && same_run(new_at + len, at + len) && alike(new_at + len, at + len) {
                    len += 1;
                }
                let mut back = 0;
                while len + back < room
                    && back < new_at.min(at)
                    && same_run(new_at - back - 1, at - back - 1)
                    && alike(new_at - back - 1, at - back - 1)
                {
                    back += 1;
                }
                done.insert(diagonal, new_at + len);
                matches.push((file as usize, Match { new: new_at - back, old: at - back, len: len + back }));
            }
        },
    );
    chain(matches, old, same, news)
}

/// Joins matches that follow each other in both files with little between them.
fn chain(mut matches: Vec<(usize, Match)>, old: &Side, same: Option<usize>, news: &[Side]) -> Vec<Chain> {
    matches.sort_by_key(|(file, found)| (*file, found.new, std::cmp::Reverse(found.len)));
    let mut chains: Vec<Chain> = Vec::new();
    for (file, found) in matches {
        let side = &news[file];
        let mut joined = false;
        for chain in chains.iter_mut().rev().take(24).filter(|chain| chain.file == file) {
            let last = chain.parts[chain.parts.len() - 1];
            // Two matches may share a few tokens at the seam.
            let shared =
                (last.new + last.len).saturating_sub(found.new).max((last.old + last.len).saturating_sub(found.old));
            if found.new < last.new || found.old < last.old || shared + 5 > found.len {
                continue;
            }
            let part = Match { new: found.new + shared, old: found.old + shared, len: found.len - shared };
            let (gap_new, gap_old) = (part.new - last.new - last.len, part.old - last.old - last.len);
            let apart = |side: &Side, from: usize, to: usize| {
                side.number(side.tokens[to].line).saturating_sub(side.number(side.tokens[from].line))
            };
            if gap_new > GAP
                || gap_old > GAP
                || apart(side, last.new + last.len - 1, part.new) > LINE_GAP
                || apart(old, last.old + last.len - 1, part.old) > LINE_GAP
            {
                continue;
            }
            let (new, old) = (chain.parts[0].new..part.new + part.len, chain.parts[0].old..part.old + part.len);
            if same == Some(file) && new.start < old.end && old.start < new.end {
                continue;
            }
            chain.parts.push(part);
            joined = true;
            break;
        }
        if !joined {
            chains.push(Chain { file, parts: vec![found] });
        }
    }
    chains
}

/// Most tokens at the end or the start of a line that may differ without losing the line.
const EDGE: usize = 8;

/// Makes a chain cover whole lines in both files, and blocks that close what they open.
fn trim(chain: &Chain, new: &Side, old: &Side) -> Option<Chain> {
    let mut pairs: Vec<(usize, usize)> =
        chain.parts.iter().flat_map(|part| (0..part.len).map(|step| (part.new + step, part.old + step))).collect();
    let (&start, &end) = (pairs.first()?, pairs.last()?);
    // How much of its line a token has before and after it.
    let split = |side: &Side, ix: usize| (ix - side.line_start(ix), side.line_end(ix) - ix);
    let fits = |ours: (usize, usize), theirs: (usize, usize)| {
        [ours, theirs].iter().all(|&(rest, matched)| rest <= EDGE && rest <= matched)
    };
    let back = |(before, after): (usize, usize)| (after, before);
    let whole_start = fits(split(new, start.0), split(old, start.1));
    let whole_end = fits(back(split(new, end.0)), back(split(old, end.1)));
    // `export function` and `function` begin the same line of thought.
    let first = |side: &Side, ix: usize| side.tokens[side.line_start(ix)..ix].iter().all(Token::is_keyword);
    let last = |side: &Side, ix: usize| side.line_end(ix) == ix;
    let closer = |token: &Token| b"})];,".iter().any(|&sign| token.is(sign));
    let from = pairs.iter().enumerate().position(|(ix, &(a, b))| {
        !closer(&new.tokens[a]) && ((ix == 0 && whole_start) || (first(new, a) && first(old, b)))
    })?;
    let ends = |ix: usize| {
        let (a, b) = pairs[ix];
        (ix + 1 == pairs.len() && whole_end) || (last(new, a) && last(old, b))
    };
    let mut to = (from..pairs.len()).rfind(|&ix| ends(ix))? + 1;
    // A repeat often runs on into the first line of whatever follows, which opens and never closes.
    let mut depth = 0i32;
    let (mut lowest, mut cut) = (i32::MAX, to);
    for (ix, &(a, _)) in pairs.iter().enumerate().take(to).skip(from) {
        let token = &new.tokens[a];
        if [b'{', b'(', b'['].iter().any(|&sign| token.is(sign)) {
            depth += 1;
        } else if [b'}', b')', b']'].iter().any(|&sign| token.is(sign)) {
            depth -= 1;
        }
        if depth <= lowest && ends(ix) {
            (lowest, cut) = (depth, ix + 1);
        }
    }
    if depth > lowest && (cut - from) * 10 >= (to - from) * 6 {
        to = cut;
    }
    pairs.truncate(to);
    let mut parts: Vec<Match> = Vec::new();
    // Empty matches at both ends make the chain reach to where the lines do.
    let (a, b) = pairs[from];
    parts.push(Match { new: new.line_start(a), old: old.line_start(b), len: 0 });
    for &(a, b) in &pairs[from..] {
        match parts.last_mut() {
            Some(part) if part.new + part.len == a && part.old + part.len == b => part.len += 1,
            _ => parts.push(Match { new: a, old: b, len: 1 }),
        }
    }
    let (a, b) = pairs[pairs.len() - 1];
    parts.push(Match { new: new.line_end(a) + 1, old: old.line_end(b) + 1, len: 0 });
    Some(Chain { file: chain.file, parts })
}

/// Tokens beside each other: those of the chain, and equal words in the gaps between its parts.
fn align(chain: &Chain, new: &Side, old: &Side) -> Vec<(usize, usize)> {
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut end: Option<(usize, usize)> = None;
    for part in &chain.parts {
        if let Some((a, b)) = end {
            pairs.extend(common(&new.tokens[a..part.new], &old.tokens[b..part.old]).iter().map(|p| (a + p.0, b + p.1)));
        }
        pairs.extend((0..part.len).map(|step| (part.new + step, part.old + step)));
        end = Some((part.new + part.len, part.old + part.len));
    }
    pairs
}

/// The longest common sequence of words. The gaps are short, so the plain way is quick.
fn common(a: &[Token], b: &[Token]) -> Vec<(usize, usize)> {
    let width = b.len() + 1;
    let mut best = vec![0u16; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            best[i * width + j] = if a[i].word == b[j].word {
                best[(i + 1) * width + j + 1] + 1
            } else {
                best[(i + 1) * width + j].max(best[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j, mut found) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        if a[i].word == b[j].word {
            found.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if best[(i + 1) * width + j] >= best[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    found
}

/// Whether a block does something. Tables, lists and settings repeat by nature.
fn is_code(tokens: &[Token]) -> bool {
    let acts = tokens
        .windows(2)
        .filter(|pair| pair[0].is_keyword() || pair[0].is(b'=') || (pair[0].class == tokens::NAME && pair[1].is(b'(')))
        .count();
    let texts = tokens.iter().filter(|token| matches!(token.class, TEXT | tokens::NUMBER)).count();
    acts >= 3 && acts * 12 >= tokens.len() && texts * 3 < tokens.len()
}

/// Exact code that the change removed: how often each run of words went away.
struct Removed {
    gram: usize,
    counts: FxHashMap<u64, u8>,
}

impl Removed {
    fn new(changes: &[FileChange], gram: usize) -> Removed {
        let mut counts: FxHashMap<u64, u8> = FxHashMap::default();
        for change in changes {
            for hunk in &change.hunks {
                let lines: Vec<&str> = hunk
                    .lines
                    .iter()
                    .filter(|line| line.kind == LineKind::Removed)
                    .map(|line| line.text.as_str())
                    .collect();
                let tokens = cut(&lines.join("\n"), &change.path);
                grams(
                    &tokens,
                    gram,
                    |token| token.word,
                    |_, hash| {
                        let count = counts.entry(hash).or_default();
                        *count = count.saturating_add(1);
                    },
                );
            }
        }
        Removed { gram, counts }
    }

    /// Whether most of these tokens went away `times` times somewhere.
    fn covers(&self, tokens: &[Token], times: u8) -> bool {
        let mut end = 0;
        let mut covered = 0;
        grams(
            tokens,
            self.gram,
            |token| token.word,
            |at, hash| {
                if self.counts.get(&hash).is_some_and(|&count| count >= times) {
                    covered += at + self.gram - at.max(end);
                    end = at + self.gram;
                }
            },
        );
        covered * 10 >= tokens.len() * 7
    }
}

/// A repeat before its text is cut out, because most of them are folded into another one.
struct Candidate {
    /// Index of the file with the new code.
    file: usize,
    chain: Chain,
    range: Range<usize>,
    old_range: Range<usize>,
    old: Spot,
    /// Index of the other file, when it changed too.
    old_file: Option<usize>,
    both_new: bool,
    tokens: usize,
    alike: f32,
}

impl Candidate {
    fn weight(&self) -> f32 {
        self.tokens as f32 * self.alike
    }
}

const SHORT: usize = 50;

fn judge(chain: &Chain, news: &[Side], old: &Side, old_file: Option<usize>, limits: &Limits) -> Option<Candidate> {
    if chain.parts.iter().map(|part| part.len).sum::<usize>() < limits.tokens {
        return None;
    }
    let new = &news[chain.file];
    let chain = trim(chain, new, old)?;
    let (range, old_range) = (chain.new_range(), chain.old_range());
    let tokens: usize = chain.parts.iter().map(|part| part.len).sum();
    if tokens < limits.tokens || !is_code(&new.tokens[range.clone()]) {
        return None;
    }
    if new.filled(&range).min(old.filled(&old_range)) < limits.lines {
        return None;
    }
    let pairs = align(&chain, new, old);
    let equal = pairs.iter().filter(|pair| new.tokens[pair.0].word == old.tokens[pair.1].word);
    let shared = equal.clone().filter(|pair| new.tokens[pair.0].is_word()).count() as f32;
    let words =
        |side: &Side, range: &Range<usize>| side.tokens[range.clone()].iter().filter(|token| token.is_word()).count();
    let all = words(new, &range).max(words(old, &old_range)).max(1) as f32;
    let least = if tokens < SHORT { limits.short_alike } else { limits.alike };
    if shared < least * all && !renamed(&pairs, new, old, limits) {
        return None;
    }
    let number = |ix: usize| old.number(old.tokens[ix].line);
    Some(Candidate {
        file: chain.file,
        old: Spot { path: old.path.clone(), first: number(old_range.start), last: number(old_range.end - 1) },
        old_file,
        both_new: old_range.clone().filter(|&ix| old.is_new(ix)).count() * 2 > old_range.len(),
        tokens,
        alike: (equal.count() * 2) as f32 / (range.len() + old_range.len()) as f32,
        chain,
        range,
        old_range,
    })
}

fn pair(found: Candidate, more: Vec<Spot>, new: &Side, old: &Side) -> Pair {
    let pairs = align(&found.chain, new, old);
    let equal = || pairs.iter().filter(|pair| new.tokens[pair.0].word == old.tokens[pair.1].word);
    let new_place = place(new, found.range.clone(), &equal().map(|pair| pair.0).collect());
    let old_place = place(old, found.old_range.clone(), &equal().map(|pair| pair.1).collect());
    let base = (new.tokens[found.range.start].line, old.tokens[found.old_range.start].line);
    let anchors: Vec<(usize, usize)> = pairs
        .iter()
        .map(|&(a, b)| ((new.tokens[a].line - base.0) as usize, (old.tokens[b].line - base.1) as usize))
        .collect();
    Pair {
        rows: rows(&anchors, new_place.lines.len(), old_place.lines.len()),
        new: new_place,
        old: old_place,
        both_new: found.both_new,
        tokens: found.tokens,
        alike: found.alike,
        more,
    }
}

/// Whether one place is the other with its names changed throughout. Only names that come back
/// say anything, and it takes several of them.
fn renamed(pairs: &[(usize, usize)], new: &Side, old: &Side, limits: &Limits) -> bool {
    if pairs.len() < limits.tokens.max(40) {
        return false;
    }
    let mut known: FxHashMap<u32, u32> = FxHashMap::default();
    let (mut kept, mut broken, mut names) = (0usize, 0usize, FxHashSet::default());
    for &(a, b) in pairs {
        let (a, b) = (new.tokens[a], old.tokens[b]);
        if a.class != tokens::NAME || b.class != tokens::NAME {
            continue;
        }
        match known.insert(a.word, b.word) {
            Some(before) if before == b.word => {
                kept += 1;
                names.insert(a.word);
            }
            Some(_) => broken += 1,
            None => {}
        }
    }
    names.len() >= 4 && kept >= 8 && broken * 8 <= kept
}

fn place(side: &Side, range: Range<usize>, kept: &FxHashSet<usize>) -> Place {
    let (first, last) = (side.tokens[range.start], side.tokens[range.end - 1]);
    let end = side.text.get(last.from as usize..last.to as usize).map_or(0, |text| text.matches('\n').count());
    let mut lines: Vec<Line> = (first.line..=last.line + end as u32)
        .map(|line| Line { number: side.number(line), text: side.line(line).to_owned(), differs: Vec::new() })
        .collect();
    for ix in range.clone().filter(|ix| !kept.contains(ix)) {
        let token = side.tokens[ix];
        let start = side.starts[token.line as usize] as usize;
        let Some(line) = lines.get_mut((token.line - first.line) as usize) else { continue };
        let (from, to) = (token.from as usize - start, (token.to as usize - start).min(line.text.len()));
        match line.differs.last_mut() {
            // Words apart by a space read better as one mark.
            Some(before) if from <= before.end + 1 => before.end = to,
            _ => line.differs.push(from..to),
        }
    }
    outdent(&mut lines);
    let function = names::functions(&side.tokens[range], &side.text).first().map(|found| found.name.to_owned());
    Place { path: side.path.clone(), lines, function }
}

/// Removes the indentation all lines share and turns leading tabs into spaces.
fn outdent(lines: &mut [Line]) {
    for line in lines.iter_mut() {
        let tabs = line.text.bytes().take_while(|&byte| byte == b'\t').count();
        if tabs > 0 {
            line.text = format!("{}{}", "    ".repeat(tabs), &line.text[tabs..]);
            line.differs.iter_mut().for_each(|range| *range = range.start + tabs * 3..range.end + tabs * 3);
        }
    }
    let indent = |line: &Line| line.text.bytes().take_while(|&byte| byte == b' ').count();
    let shared = lines.iter().filter(|line| !line.text.trim().is_empty()).map(indent).min().unwrap_or(0);
    for line in lines {
        let cut = shared.min(indent(line));
        line.text.drain(..cut);
        line.differs
            .iter_mut()
            .for_each(|range| *range = range.start.saturating_sub(cut)..range.end.saturating_sub(cut));
    }
}

/// Lays two blocks beside each other: lines that share a word stand in one row.
fn rows(anchors: &[(usize, usize)], new: usize, old: usize) -> Vec<(Option<usize>, Option<usize>)> {
    let mut rows = Vec::with_capacity(new.max(old));
    let (mut a, mut b) = (0, 0);
    let fill = |rows: &mut Vec<_>, a: &mut usize, b: &mut usize, to: (usize, usize)| {
        while *a < to.0 || *b < to.1 {
            let left = (*a < to.0).then_some(*a);
            let right = (*b < to.1).then_some(*b);
            rows.push((left, right));
            *a += usize::from(left.is_some());
            *b += usize::from(right.is_some());
        }
    };
    for &(x, y) in anchors {
        if x < a || y < b || x >= new || y >= old {
            continue;
        }
        fill(&mut rows, &mut a, &mut b, (x, y));
        rows.push((Some(x), Some(y)));
        (a, b) = (x + 1, y + 1);
    }
    fill(&mut rows, &mut a, &mut b, (new, old));
    rows
}

/// The part of `find` without git: `read` gives a file by path.
pub fn compare(
    files: &[String],
    read: impl Fn(&str) -> Option<Content> + Sync,
    changes: &[FileChange],
    reach: Reach,
) -> Report {
    let limits = reach.limits();
    let mut report = Report::default();
    let mut news: Vec<Side> = Vec::new();
    for change in changes.iter().filter(|change| change.status != FileStatus::Deleted && change.added() > 0) {
        if change.binary || skip_by_name(&change.path).is_some() {
            continue;
        }
        let disk = match readable(read(&change.path)) {
            Ok(text) => Some(text),
            Err(Skip::Unreadable) => None,
            Err(_) => continue,
        };
        let (side, stale) = Side::changed(change, disk);
        if stale {
            report.stale.push(change.path.clone());
        }
        news.push(side);
    }
    let index = index(&news, &limits);
    let fresh = new_functions(&news, changes);
    let changed: HashSet<&str> = news.iter().map(|side| side.path.as_str()).collect();

    let mut seen = Seen::default();
    for side in &news {
        let lines: HashSet<u32> =
            side.tokens.iter().zip(&side.added).filter(|(_, added)| **added).map(|(token, _)| token.line).collect();
        seen.new_files += usize::from(!lines.is_empty());
        seen.new_lines += lines.len();
        seen.files += 1;
        seen.lines += side.starts.len();
    }
    let others: Vec<&String> = files.iter().filter(|path| !changed.contains(path.as_str())).collect();
    let spent = std::sync::atomic::AtomicU64::new(0);
    let work = |paths: &[&String]| {
        let mut part = Part::default();
        for path in paths {
            let skip = match skip_by_name(path) {
                Some(skip) => Err(skip),
                None if spent.load(std::sync::atomic::Ordering::Relaxed) > TOTAL_LIMIT => {
                    part.seen.beyond += 1;
                    continue;
                }
                None => readable(read(path)),
            };
            match skip {
                Ok(text) => {
                    spent.fetch_add(text.len() as u64, std::sync::atomic::Ordering::Relaxed);
                    let side = Side::new(path, text, None);
                    part.seen.files += 1;
                    part.seen.lines += side.starts.len();
                    part.take(&side, None, &news, &index, &limits, &fresh);
                }
                Err(Skip::Data) => part.seen.data += 1,
                Err(Skip::Generated) => part.seen.generated += 1,
                Err(Skip::Large) => part.seen.large += 1,
                Err(Skip::Unreadable) => part.seen.unreadable += 1,
            }
        }
        part
    };
    let mut parts: Vec<Part> = Vec::new();
    let mut own = Part::default();
    for (ix, side) in news.iter().enumerate() {
        own.take(side, Some(ix), &news, &index, &limits, &fresh);
    }
    parts.push(own);
    // Nothing new to look for means nothing to read.
    if !index.is_empty() || !fresh.is_empty() {
        let threads = std::thread::available_parallelism().map_or(2, |count| count.get()).clamp(1, 6);
        std::thread::scope(|scope| {
            let running: Vec<_> =
                others.chunks(others.len().div_ceil(threads).max(1)).map(|paths| scope.spawn(|| work(paths))).collect();
            parts.extend(running.into_iter().filter_map(|thread| thread.join().ok()));
        });
    }
    let mut candidates = Vec::new();
    let mut close = Vec::new();
    for part in parts {
        seen.add(&part.seen);
        candidates.extend(part.candidates);
        close.extend(part.names);
    }
    report.seen = seen;
    let removed = Removed::new(changes, limits.gram.min(10));
    settle(&mut report, candidates, &news, &removed, &read);
    names_into(&mut report, close);
    report
}

impl Seen {
    fn add(&mut self, other: &Seen) {
        self.files += other.files;
        self.lines += other.lines;
        self.data += other.data;
        self.generated += other.generated;
        self.large += other.large;
        self.unreadable += other.unreadable;
        self.beyond += other.beyond;
    }

    pub fn skipped(&self) -> usize {
        self.data + self.generated + self.large + self.unreadable + self.beyond
    }
}

/// New functions by what their name means.
type Fresh = FxHashMap<String, Vec<Named>>;

/// Files that can call each other. A name in another language is no reason to look.
fn language(path: &str) -> &str {
    match path.rsplit_once('.').map_or("", |(_, end)| end) {
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte" => "js",
        "java" | "kt" => "jvm",
        "c" | "h" | "cc" | "cpp" | "hpp" => "c",
        end => end,
    }
}

fn is_test(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    path.split('/').any(|part| matches!(part, "test" | "tests" | "spec" | "specs" | "__tests__" | "e2e" | "fixtures"))
        || path.contains(".test.")
        || path.contains(".spec.")
        || path.contains("_test.")
}

fn new_functions(news: &[Side], changes: &[FileChange]) -> Fresh {
    let mut gone: FxHashSet<String> = FxHashSet::default();
    for change in changes {
        let removed: Vec<&str> =
            change.lines().filter(|line| line.kind == LineKind::Removed).map(|line| line.text.as_str()).collect();
        let text = removed.join("\n");
        gone.extend(names::functions(&cut(&text, &change.path), &text).iter().map(|found| found.name.to_owned()));
    }
    let mut fresh = Fresh::default();
    for side in news.iter().filter(|side| !is_test(&side.path)) {
        for found in names::functions(&side.tokens, &side.text) {
            // A name that also went away was moved or edited.
            if !side.is_new(found.at) || gone.contains(found.name) {
                continue;
            }
            let Some(meaning) = names::meaning(found.name) else { continue };
            fresh.entry(meaning).or_default().push(named(side, found));
        }
    }
    fresh
}

fn named(side: &Side, found: names::Named) -> Named {
    Named { name: found.name.to_owned(), path: side.path.clone(), line: side.number(side.tokens[found.at].line) }
}

#[derive(Default)]
struct Part {
    candidates: Vec<Candidate>,
    names: Vec<SimilarName>,
    seen: Seen,
}

impl Part {
    fn take(&mut self, old: &Side, same: Option<usize>, news: &[Side], index: &Index, limits: &Limits, fresh: &Fresh) {
        let chains = scan(old, same, news, index, limits);
        self.candidates.extend(chains.iter().filter_map(|chain| judge(chain, news, old, same, limits)));
        if fresh.is_empty() || is_test(&old.path) {
            return;
        }
        for found in names::functions(&old.tokens, &old.text) {
            if old.is_new(found.at) {
                continue;
            }
            let Some(places) = names::meaning(found.name).and_then(|meaning| fresh.get(&meaning)) else { continue };
            let old = named(old, found);
            let places = places.iter().filter(|new| language(&new.path) == language(&old.path));
            self.names.extend(places.map(|new| SimilarName { new: new.clone(), old: old.clone() }));
        }
    }
}

/// Orders the candidates, drops moves and folds the places of one new block into one pair.
fn settle(
    report: &mut Report,
    mut candidates: Vec<Candidate>,
    news: &[Side],
    removed: &Removed,
    read: &impl Fn(&str) -> Option<Content>,
) {
    candidates.sort_by(|a, b| b.weight().total_cmp(&a.weight()).then_with(|| a.old.cmp(&b.old)));
    let mut kept: Vec<(Candidate, Vec<Spot>)> = Vec::new();
    let mut moves: Vec<(usize, Range<usize>)> = Vec::new();
    let mostly = |a: &Range<usize>, b: &Range<usize>| {
        let shared = a.end.min(b.end).saturating_sub(a.start.max(b.start));
        shared * 10 >= a.len().min(b.len()) * 6
    };
    for found in candidates {
        let same = kept.iter_mut().find(|(other, _)| other.file == found.file && mostly(&other.range, &found.range));
        if let Some((whole, more)) = same {
            let near = |spot: &Spot| {
                spot.path == found.old.path && spot.first <= found.old.last && found.old.first <= spot.last
            };
            // A small part of the block that also stands elsewhere is no second copy of it.
            if found.tokens * 2 >= whole.tokens && !near(&whole.old) && !more.iter().any(near) {
                more.push(found.old);
            }
            continue;
        }
        if moves.iter().any(|(file, range)| *file == found.file && mostly(range, &found.range)) {
            continue;
        }
        let block = &news[found.file].tokens[found.range.clone()];
        if removed.covers(block, if found.both_new { 2 } else { 1 }) {
            moves.push((found.file, found.range));
            continue;
        }
        kept.push((found, Vec::new()));
    }
    let size = |found: &Candidate| (news[found.file].filled(&found.range), found.tokens);
    kept.sort_by_key(|(found, _)| std::cmp::Reverse(size(found)));
    report.moved = moves.len();
    report.left_out = kept.len().saturating_sub(PAIRS);
    kept.truncate(PAIRS);
    let mut files: FxHashMap<String, Option<Side>> = FxHashMap::default();
    for (found, more) in kept {
        let new = &news[found.file];
        if let Some(old) = found.old_file {
            report.pairs.push(pair(found, more, new, &news[old]));
            continue;
        }
        let path = &found.old.path;
        let old = files
            .entry(path.clone())
            .or_insert_with(|| readable(read(path)).ok().map(|text| Side::new(path, text, None)));
        // The file may have been saved since it was compared.
        let still = |old: &&mut Side| {
            found.old_range.end <= old.tokens.len()
                && found.chain.parts.iter().all(|part| {
                    (0..part.len).all(|step| new.tokens[part.new + step].class == old.tokens[part.old + step].class)
                })
        };
        if let Some(old) = old.as_mut().filter(still) {
            report.pairs.push(pair(found, more, new, old));
        }
    }
}

/// Keeps the names that say something: not the ones already shown as a copy, not common ones.
fn names_into(report: &mut Report, mut names: Vec<SimilarName>) {
    names.sort_by(|a, b| {
        let exact = |found: &SimilarName| found.new.name != found.old.name;
        (exact(a), &a.new.path, a.new.line, &a.old.path, a.old.line).cmp(&(
            exact(b),
            &b.new.path,
            b.new.line,
            &b.old.path,
            b.old.line,
        ))
    });
    let mut count: FxHashMap<(String, u32), usize> = FxHashMap::default();
    for found in &names {
        *count.entry((found.new.path.clone(), found.new.line)).or_default() += 1;
    }
    let inside =
        |place: &Place, named: &Named| place.path == named.path && (place.first()..=place.last()).contains(&named.line);
    names.retain(|found| {
        // A name that many files use is a habit of the repository, such as a trait's method.
        count.get(&(found.new.path.clone(), found.new.line)).is_none_or(|&count| count <= 3)
            && !report.pairs.iter().any(|pair| inside(&pair.new, &found.new) && inside(&pair.old, &found.old))
    });
    report.names = names;
}
