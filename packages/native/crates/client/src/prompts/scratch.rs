//! The scratchpad: a plain Markdown file per project, read as a list of thoughts.

use std::collections::HashSet;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::{Folders, keep, load, save, slug};

/// What a passage was written as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Paragraph,
    Bullet,
    Check { done: bool },
}

/// One thought in the pad.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// The lines it takes up in the pad.
    pub lines: Range<usize>,
    pub kind: Kind,
    /// Without its bullet or check box, as it goes to the draft.
    pub text: String,
}

impl Item {
    pub fn done(&self) -> bool {
        self.kind == Kind::Check { done: true }
    }
}

/// A list line taken apart: how far it is indented, its marker, its check box, and the rest.
struct Marked<'a> {
    indent: usize,
    marker: &'a str,
    done: Option<bool>,
    rest: &'a str,
}

fn marked(line: &str) -> Option<Marked<'_>> {
    let body = line.trim_start();
    let indent = line.len() - body.len();
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    let marker = match body.as_bytes().get(digits)? {
        b'-' | b'*' | b'+' if digits == 0 => 1,
        b'.' | b')' if (1..=9).contains(&digits) => digits + 1,
        _ => return None,
    };
    let (marker, rest) = body.split_at(marker);
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let rest = rest.trim();
    let (done, rest) = [("[ ]", false), ("[x]", true), ("[X]", true)]
        .into_iter()
        .find_map(|(mark, done)| {
            let after = rest.strip_prefix(mark)?;
            (after.is_empty() || after.starts_with([' ', '\t'])).then_some((Some(done), after.trim()))
        })
        .unwrap_or((None, rest));
    Some(Marked { indent, marker, done, rest })
}

fn heading(line: &str) -> bool {
    let line = line.trim_start();
    let marks = line.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&marks) && (line.len() == marks || line[marks..].starts_with(' '))
}

fn rule(line: &str) -> bool {
    let line = line.trim();
    line.len() >= 3 && ['-', '*', '_'].iter().any(|&mark| line.chars().all(|c| c == mark || c == ' '))
}

fn fence(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = line.len() - line.trim_start_matches(mark).len();
    (length >= 3).then(|| &line[..length])
}

/// Removes the indent of a list item from a line that belongs to it.
fn outdented(line: &str, by: usize) -> &str {
    let spaces = line.bytes().take(by).take_while(|b| matches!(b, b' ' | b'\t')).count();
    &line[spaces..]
}

/// Every paragraph, bullet and check box line, in the pad's order. Headings and rules only divide it.
pub fn items(pad: &str) -> Vec<Item> {
    let lines: Vec<&str> = pad.lines().collect();
    let mut items = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let first = lines[at];
        if first.trim().is_empty() || heading(first) || rule(first) {
            at += 1;
            continue;
        }
        let list = marked(first);
        let inside = list.as_ref().map_or(0, |list| list.indent + list.marker.len() + 1);
        let start = at;
        let mut text = list.as_ref().map_or(first, |list| list.rest).trim_end().to_owned();
        let mut open = fence(list.as_ref().map_or(first, |list| list.rest));
        at += 1;
        while let Some(&line) = lines.get(at) {
            if let Some(mark) = open {
                // Blank lines and bullets inside code are code.
                if fence(line).is_some_and(|end| end.starts_with(mark)) && line.trim() == fence(line).unwrap_or("") {
                    open = None;
                }
            } else if line.trim().is_empty() || heading(line) || rule(line) || marked(line).is_some() {
                break;
            } else {
                open = fence(line);
            }
            text.push('\n');
            text.push_str(outdented(line, inside).trim_end());
            at += 1;
        }
        let text = text.trim().to_owned();
        let kind = match list {
            None => Kind::Paragraph,
            Some(Marked { done: Some(done), .. }) => Kind::Check { done },
            Some(_) => Kind::Bullet,
        };
        if !text.is_empty() {
            items.push(Item { lines: start..at, kind, text });
        }
    }
    items
}

/// The pad with one item ticked off, or open again. A bullet or paragraph gets a check box.
/// `None` when the pad no longer holds the item where it was.
pub fn tick(pad: &str, item: &Item, done: bool) -> Option<String> {
    let mark = if done { "[x]" } else { "[ ]" };
    let mut out = String::with_capacity(pad.len() + 8);
    if !items(pad).iter().any(|found| found.lines == item.lines && found.text == item.text) {
        return None;
    }
    for (ix, line) in pad.split_inclusive('\n').enumerate() {
        if ix != item.lines.start {
            // The rest of a paragraph must stay inside its new list item.
            if item.kind == Kind::Paragraph && item.lines.contains(&ix) && !line.trim().is_empty() {
                out.push_str("  ");
            }
            out.push_str(line);
            continue;
        }
        let (body, end) = line.strip_suffix('\n').map_or((line, ""), |body| (body, "\n"));
        match marked(body) {
            Some(list) => {
                out.push_str(&body[..list.indent]);
                out.push_str(list.marker);
                out.push_str(&format!(" {mark} {}", list.rest));
            }
            None => out.push_str(&format!("- {mark} {}", body.trim())),
        }
        out.push_str(end);
    }
    Some(out)
}

/// The pad with a new open item at its end.
pub fn append(pad: &str, thought: &str) -> String {
    let thought = thought.split_whitespace().collect::<Vec<_>>().join(" ");
    let pad = pad.trim_end();
    if thought.is_empty() {
        return pad.to_owned();
    }
    // Directly under a list it joins the list.
    let gap = match pad.lines().last() {
        None => "",
        Some(last) if marked(last).is_some() => "\n",
        Some(_) => "\n\n",
    };
    format!("{pad}{gap}- [ ] {thought}\n")
}

/// Items as one passage for the draft: single lines as a list, anything longer as a paragraph of its own.
pub fn passage(items: &[&Item]) -> String {
    if let [only] = items {
        return only.text.clone();
    }
    let mut out = String::new();
    let mut listing = false;
    for item in items {
        let lists = item.kind != Kind::Paragraph && !item.text.contains('\n');
        if !out.is_empty() {
            out.push_str(if lists && listing { "\n" } else { "\n\n" });
        }
        if lists {
            out.push_str("- ");
        }
        out.push_str(&item.text);
        listing = lists;
    }
    out
}

/// Whether a text holds this item, whatever the text's line breaks and bullets look like around it.
pub fn holds(text: &str, item: &Item) -> bool {
    let mut from = 0;
    while let Some(found) = text[from..].find(item.text.as_str()) {
        let (start, end) = (from + found, from + found + item.text.len());
        // "Fix login" is not in "Fix login page".
        let clear = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        let line = text[end..].split('\n').next().unwrap_or("").trim();
        if clear(text[..start].chars().next_back()) && line.is_empty() {
            return true;
        }
        from = start + item.text.chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Items that match every word of the search, open ones first.
pub fn shown(items: &[Item], search: &str) -> Vec<usize> {
    let search = search.to_lowercase();
    let words: Vec<&str> = search.split_whitespace().collect();
    let mut found: Vec<usize> = (0..items.len())
        .filter(|&ix| {
            let text = items[ix].text.to_lowercase();
            words.iter().all(|word| text.contains(word))
        })
        .collect();
    found.sort_by_key(|&ix| items[ix].done());
    found
}

/// Two edits of the same text brought together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merged {
    pub text: String,
    /// Both changed the same lines, so both versions are in the text, ours first.
    pub doubled: bool,
}

/// The lines a side changed: this range of the base became this range of the side.
fn hunk(base: &[&str], side: &[&str]) -> (Range<usize>, Range<usize>) {
    let head = base.iter().zip(side).take_while(|(a, b)| a == b).count();
    let tail = base[head..].iter().rev().zip(side[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    (head..base.len() - tail, head..side.len() - tail)
}

struct Edit<'a> {
    at: Range<usize>,
    new: &'a [&'a str],
}

impl<'a> Edit<'a> {
    fn of(base: &[&str], side: &'a [&'a str]) -> Self {
        let (at, new) = hunk(base, side);
        Self { at, new: &side[new] }
    }

    /// These lines of the base with the edit made.
    fn over(&self, base: &[&'a str], from: usize, to: usize) -> Vec<&'a str> {
        [&base[from..self.at.start], self.new, &base[self.at.end..to]].concat()
    }
}

/// Brings two edits of `base` together. No line that either side wrote is ever dropped.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Merged {
    if ours == theirs || theirs == base {
        return Merged { text: ours.to_owned(), doubled: false };
    }
    if ours == base {
        return Merged { text: theirs.to_owned(), doubled: false };
    }
    let (base, ours, theirs): (Vec<&str>, Vec<&str>, Vec<&str>) =
        (base.lines().collect(), ours.lines().collect(), theirs.lines().collect());
    let (our, their) = (Edit::of(&base, &ours), Edit::of(&base, &theirs));
    let mut out: Vec<&str> = Vec::new();
    let mut doubled = false;
    let (first, second) = if their.at.end <= our.at.start { (&their, &our) } else { (&our, &their) };
    // Two insertions in one place have no order of their own, so they count as the same place.
    let together = first.at.is_empty() && second.at == first.at;
    if first.at.end <= second.at.start && !together {
        out.extend(&base[..first.at.start]);
        out.extend(first.new);
        out.extend(&base[first.at.end..second.at.start]);
        out.extend(second.new);
        out.extend(&base[second.at.end..]);
    } else {
        let (from, to) = (our.at.start.min(their.at.start), our.at.end.max(their.at.end));
        let (mine, other) = (our.over(&base, from, to), their.over(&base, from, to));
        let (cut_mine, cut_other) = hunk(&mine, &other);
        out.extend(&base[..from]);
        out.extend(&mine[..cut_mine.end]);
        if !cut_mine.is_empty() && !cut_other.is_empty() {
            out.push("");
            doubled = !together;
        }
        out.extend(&other[cut_other]);
        out.extend(&mine[cut_mine.end..]);
        out.extend(&base[to..]);
    }
    let mut text = out.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    Merged { text, doubled }
}

/// What a look at the file came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    /// Nobody else changed it.
    Quiet,
    /// It was changed elsewhere, and that version is in the text now.
    Newer,
    /// Both changed different places, and both changes are in.
    Joined,
    /// Both changed the same place, and both versions are in.
    Doubled,
    /// The file was removed elsewhere, and what was on screen is written again.
    Restored,
}

impl Found {
    pub fn note(self) -> Option<&'static str> {
        match self {
            Self::Quiet => None,
            Self::Newer => Some("The file was changed elsewhere. You see the new version."),
            Self::Joined => Some("The file was also changed elsewhere. Both changes are here."),
            Self::Doubled => {
                Some("The file was changed elsewhere in the same place. Both versions are here, yours first.")
            }
            Self::Restored => Some("The file was removed elsewhere, so it was written again from what is here."),
        }
    }
}

/// Brings the pad on screen and the file together, and writes the file when it is behind.
/// `base` is what the file held when it was last read or written.
pub fn sync(path: &Path, base: &str, ours: &str) -> io::Result<(String, Found)> {
    let Some(disk) = read(path)? else {
        if ours.trim().is_empty() {
            return Ok((ours.to_owned(), Found::Quiet));
        }
        save(path, ours)?;
        let found = if base.trim().is_empty() { Found::Quiet } else { Found::Restored };
        return Ok((ours.to_owned(), found));
    };
    let merged = merge(base, ours, &disk);
    if merged.text != disk {
        keep(path, &merged.text)?;
    }
    let found = if disk == base || disk == ours {
        Found::Quiet
    } else if ours == base {
        Found::Newer
    } else if merged.doubled {
        Found::Doubled
    } else {
        Found::Joined
    };
    Ok((merged.text, found))
}

/// Refuses a file that is not text: writing it back would destroy it.
fn read(path: &Path) -> io::Result<Option<String>> {
    match std::fs::read(path) {
        Ok(bytes) if std::str::from_utf8(&bytes).is_err() => {
            Err(io::Error::new(io::ErrorKind::InvalidData, "the file holds something other than plain text"))
        }
        Ok(_) => load(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Where a project's pad is, and where the app remembers which items went to a draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub pad: PathBuf,
    pub used: PathBuf,
}

impl Place {
    /// `directory` is empty while no project is open. The pad is the user's own then.
    pub fn new(folders: &Folders, directory: &str) -> Self {
        let home = if directory.trim().is_empty() { &folders.shared } else { &folders.project };
        let name = home.to_string_lossy();
        // The end of a path tells projects apart, and a slug keeps only the start.
        let tail: String = name.chars().skip(name.chars().count().saturating_sub(70)).collect();
        Self {
            pad: home.join("scratchpad.md"),
            used: folders.shared.join("scratchpad").join(format!("{}.json", slug(&tail))),
        }
    }
}

/// Only this many are remembered. The oldest go first.
const REMEMBER: usize = 500;

/// The texts of the items that went to a draft, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Used {
    order: Vec<String>,
    known: HashSet<String>,
}

impl Used {
    /// A list that cannot be read only means that nothing is marked as added.
    pub fn load(path: &Path) -> Self {
        let text = load(path).ok().flatten().unwrap_or_default();
        let mut used = Self::default();
        serde_json::from_str::<Vec<String>>(&text).unwrap_or_default().into_iter().for_each(|text| used.add(text));
        used
    }

    pub fn add(&mut self, text: String) {
        if !self.known.insert(text.clone()) {
            return;
        }
        self.order.push(text);
        if self.order.len() > REMEMBER {
            let oldest = self.order.remove(0);
            self.known.remove(&oldest);
        }
    }

    pub fn has(&self, item: &Item) -> bool {
        self.known.contains(&item.text)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        save(path, &serde_json::to_string_pretty(&self.order).map_err(io::Error::other)?)
    }
}

/// What the demo's pad starts with.
pub const SAMPLE: &str = "\
## While the agents work

- [ ] The retry test only checks the happy path. Ask for one where the server never answers.
- [ ] Rename `backoff` to `retry_delay` everywhere, the review keeps tripping over it
- [x] Check that the lock file is committed
- Ask why the queue is drained twice on shutdown

The settings page should keep its scroll position when you come back to it.
It jumps to the top now, which is annoying when you change three things in a row.

## Later

- [ ] Write down how to run the end to end tests on Windows
";
