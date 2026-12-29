//! Unified patches: read them, cut them into small pieces, and write a piece back out for git.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

/// Unchanged lines kept around each piece, the same as git's default.
const CONTEXT: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Context,
    Add,
    Delete,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: Kind,
    /// Without the marker. A trailing `\r` stays, so CRLF files round-trip.
    pub text: String,
    /// The file ends here without a newline.
    pub no_newline: bool,
    /// One-based line numbers in the old and new file.
    pub old: Option<u32>,
    pub new: Option<u32>,
}

/// One small change with its surrounding lines.
#[derive(Clone, Debug, PartialEq)]
pub struct Hunk {
    /// Survives a reload: made from the content, not the line numbers.
    pub id: u64,
    lines: Vec<Line>,
}

impl Hunk {
    pub fn count(&self, kind: Kind) -> usize {
        self.lines.iter().filter(|line| line.kind == kind).count()
    }

    pub fn first_change(&self) -> Option<&Line> {
        self.lines.iter().find(|line| line.kind != Kind::Context)
    }

    pub fn places(&self, text: &str, with_change: bool) -> (bool, usize) {
        let skip = if with_change { Kind::Delete } else { Kind::Add };
        let image: Vec<&str> =
            self.lines.iter().filter(|line| line.kind != skip).map(|line| line.text.trim_end_matches('\r')).collect();
        if image.is_empty() {
            return (true, 1);
        }
        let file: Vec<&str> = text.split('\n').map(|line| line.trim_end_matches('\r')).collect();
        let at = self.start() as usize;
        let fits = |start: &usize| file[*start..].starts_with(&image);
        let found: Vec<usize> = (0..file.len()).filter(fits).collect();
        (found.contains(&(at - 1)), found.len())
    }

    fn start(&self) -> u32 {
        self.lines.iter().find_map(|line| line.new).unwrap_or(1).max(1)
    }

    /// The unchanged line just above the change, where its action bar hangs.
    pub fn lead(&self) -> Option<u32> {
        let at = self.lines.iter().position(|line| line.kind != Kind::Context)?;
        self.lines[..at].last()?.new
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    Added,
    Deleted,
    #[default]
    Modified,
}

impl Status {
    pub fn letter(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Modified => "M",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilePatch {
    /// Relative to the repository, with forward slashes.
    pub path: String,
    pub status: Status,
    mode: String,
    pub additions: u32,
    pub deletions: u32,
    pub hunks: Vec<Hunk>,
    /// The whole patch rewritten with a git header, for the viewer.
    pub text: String,
}

/// Reads one file's patch. Accepts git and `diff` library headers; line counts in `@@` are
/// recomputed, so a slightly wrong header does not lose lines.
pub fn parse(file: &str, status: &str, patch: &str) -> FilePatch {
    let path = if cfg!(windows) { file.replace('\\', "/") } else { file.to_owned() };
    let mut blocks: Vec<(u32, u32, Vec<Line>)> = Vec::new();
    let (mut old, mut new, mut old_left, mut new_left) = (0, 0, 0u32, 0u32);
    let mut body = patch.split('\n').peekable();
    while let Some(raw) = body.next() {
        if let Some((o, ol, n, nl)) = header(raw) {
            // An empty side is written with the line before it.
            (old, new) = (o + u32::from(ol == 0), n + u32::from(nl == 0));
            (old_left, new_left) = (ol, nl);
            blocks.push((old, new, Vec::new()));
            continue;
        }
        let Some((_, _, lines)) = blocks.last_mut() else { continue };
        if raw.starts_with('\\') {
            if let Some(last) = lines.last_mut() {
                last.no_newline = true;
            }
            continue;
        }
        let counting = old_left > 0 || new_left > 0;
        let next_file = raw.starts_with("--- ") && body.peek().is_some_and(|next| next.starts_with("+++ "));
        let (kind, text) = match raw.as_bytes().first() {
            _ if next_file && !counting => break,
            Some(b' ') => (Kind::Context, &raw[1..]),
            Some(b'+') => (Kind::Add, &raw[1..]),
            Some(b'-') => (Kind::Delete, &raw[1..]),
            None if counting && body.peek().is_some() => (Kind::Context, raw),
            _ => continue,
        };
        let in_old = kind != Kind::Add;
        let in_new = kind != Kind::Delete;
        lines.push(Line {
            kind,
            text: text.to_owned(),
            no_newline: false,
            old: in_old.then_some(old),
            new: in_new.then_some(new),
        });
        if in_old {
            old += 1;
            old_left = old_left.saturating_sub(1);
        }
        if in_new {
            new += 1;
            new_left = new_left.saturating_sub(1);
        }
    }

    let status = match status {
        "added" => Status::Added,
        "deleted" => Status::Deleted,
        _ => Status::Modified,
    };
    let mode = patch
        .lines()
        .take_while(|line| header(line).is_none())
        .find_map(|line| line.strip_prefix("new file mode ").or_else(|| line.strip_prefix("deleted file mode ")))
        .unwrap_or("100644")
        .to_owned();
    let count = |kind| blocks.iter().flat_map(|block| &block.2).filter(|line| line.kind == kind).count() as u32;
    let (additions, deletions) = (count(Kind::Add), count(Kind::Delete));
    let mut text = file_header(&path, status, &mode);
    for (old_start, new_start, lines) in &blocks {
        write_block(&mut text, *old_start, *new_start, lines);
    }
    if blocks.is_empty() {
        text = format!("diff --git {} {}\n", named("a/", &path), named("b/", &path));
        let known = ["old mode ", "new mode ", "new file mode ", "deleted file mode ", "index ", "Binary files "];
        let before = text.len();
        for line in patch.lines().filter(|line| known.iter().any(|start| line.starts_with(start))) {
            text.push_str(line);
            text.push('\n');
        }
        if text.len() == before {
            text.push_str("Not shown here: the change is too large, or the file is not text.\n");
        }
    }
    let mut hunks: Vec<Hunk> = blocks.iter().flat_map(|(_, _, lines)| split(&path, lines)).collect();
    let mut twins: HashMap<u64, u32> = HashMap::new();
    for hunk in &mut hunks {
        let earlier = twins.entry(hunk.id).or_default();
        if *earlier > 0 {
            let mut hasher = DefaultHasher::new();
            (hunk.id, *earlier).hash(&mut hasher);
            hunk.id = hasher.finish();
        }
        *earlier += 1;
    }
    FilePatch { path, status, mode, additions, deletions, hunks, text }
}

/// The patch for one piece, ready for `git apply`.
pub fn hunk_patch(file: &FilePatch, hunk: &Hunk, undone: impl Fn(u64) -> bool) -> String {
    let shift: i64 = file
        .hunks
        .iter()
        .take_while(|other| other.id != hunk.id)
        .filter(|other| undone(other.id))
        .map(|other| other.count(Kind::Delete) as i64 - other.count(Kind::Add) as i64)
        .sum();
    let at = u32::try_from(i64::from(hunk.start()) + shift).unwrap_or(1).max(1);
    let mut text = file_header(&file.path, file.status, &file.mode);
    write_block(&mut text, at, at, &hunk.lines);
    text
}

fn file_header(path: &str, status: Status, mode: &str) -> String {
    let (a, b) = (named("a/", path), named("b/", path));
    // git marks the end of a name that holds spaces with a tab.
    let end = if path.contains(' ') { "\t" } else { "" };
    let (mode, old, new) = match status {
        Status::Added => (format!("new file mode {mode}\n"), "/dev/null".to_owned(), format!("{b}{end}")),
        Status::Deleted => (format!("deleted file mode {mode}\n"), format!("{a}{end}"), "/dev/null".to_owned()),
        Status::Modified => (String::new(), format!("{a}{end}"), format!("{b}{end}")),
    };
    format!("diff --git {a} {b}\n{mode}--- {old}\n+++ {new}\n")
}

fn named(side: &str, path: &str) -> String {
    if !path.contains(|c: char| c.is_ascii_control() || c == '"' || c == '\\') {
        return format!("{side}{path}");
    }
    let mut out = format!("\"{side}");
    for c in path.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_ascii_control() => out.push_str(&format!("\\{:03o}", c as u32)),
            c => out.push(c),
        }
    }
    out + "\""
}

fn write_block(out: &mut String, old_start: u32, new_start: u32, lines: &[Line]) {
    let old_len = lines.iter().filter(|line| line.kind != Kind::Add).count() as u32;
    let new_len = lines.iter().filter(|line| line.kind != Kind::Delete).count() as u32;
    let old_start = old_start.saturating_sub(u32::from(old_len == 0));
    let new_start = new_start.saturating_sub(u32::from(new_len == 0));
    out.push_str(&format!("@@ -{old_start},{old_len} +{new_start},{new_len} @@\n"));
    for line in lines {
        out.push(match line.kind {
            Kind::Context => ' ',
            Kind::Add => '+',
            Kind::Delete => '-',
        });
        out.push_str(&line.text);
        out.push('\n');
        if line.no_newline {
            out.push_str("\\ No newline at end of file\n");
        }
    }
}

/// `@@ -a,b +c,d @@` as (a, b, c, d).
fn header(line: &str) -> Option<(u32, u32, u32, u32)> {
    let ranges = line.strip_prefix("@@ -")?.split(" @@").next()?;
    let (old, new) = ranges.split_once(" +")?;
    let pair = |range: &str| {
        let (start, len) = range.split_once(',').unwrap_or((range, "1"));
        Some((start.parse().ok()?, len.parse().ok()?))
    };
    let (old, new): ((u32, u32), (u32, u32)) = (pair(old)?, pair(new)?);
    Some((old.0, old.1, new.0, new.1))
}

/// Cuts a block into pieces: changes closer than two contexts stay together.
fn split(path: &str, lines: &[Line]) -> Vec<Hunk> {
    let mut groups: Vec<Range<usize>> = Vec::new();
    for (ix, _) in lines.iter().enumerate().filter(|(_, line)| line.kind != Kind::Context) {
        match groups.last_mut() {
            Some(group) if ix - group.end <= CONTEXT * 2 => group.end = ix + 1,
            _ => groups.push(ix..ix + 1),
        }
    }
    groups
        .into_iter()
        .map(|group| {
            let lines = lines[group.start.saturating_sub(CONTEXT)..(group.end + CONTEXT).min(lines.len())].to_vec();
            let mut hasher = DefaultHasher::new();
            path.hash(&mut hasher);
            for line in &lines {
                (line.kind as u8, &line.text).hash(&mut hasher);
            }
            Hunk { id: hasher.finish(), lines }
        })
        .collect()
}

#[cfg(test)]
pub fn without(file: &FilePatch, undone: impl Fn(u64) -> bool) -> String {
    let owner = |kind, old, new| {
        let same = |line: &Line| (line.kind, line.old, line.new) == (kind, old, new);
        file.hunks.iter().find(|hunk| hunk.lines.iter().any(same)).is_some_and(|hunk| undone(hunk.id))
    };
    let (mut old, mut new, mut out) = (0, 0, String::new());
    for raw in file.text.split_inclusive('\n').skip_while(|line| !line.starts_with("@@")).skip(1) {
        let stays = match raw.as_bytes()[0] {
            b'+' => {
                new += 1;
                !owner(Kind::Add, None, Some(new))
            }
            b'-' => {
                old += 1;
                owner(Kind::Delete, Some(old), None)
            }
            _ => {
                (old, new) = (old + 1, new + 1);
                true
            }
        };
        if stays {
            out.push_str(&raw[1..]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: &str = "Index: a.txt\n===\n--- a.txt\t\n+++ a.txt\t\n@@ -1,14 +1,14 @@\n 1\n-2\n+two\n 3\n 4\n 5\n 6\n 7\n 8\n 9\n 10\n 11\n-12\n+twelve\n 13\n 14\n";

    #[test]
    fn cuts_far_changes_into_two_pieces() {
        let file = parse("a.txt", "modified", TWO);
        assert_eq!((file.additions, file.deletions, file.hunks.len()), (2, 2, 2));
        assert_eq!(file.hunks[1].first_change().and_then(|line| line.old), Some(12));
        assert_eq!(file.hunks[1].lead(), Some(11));
    }

    #[test]
    fn writes_one_piece_as_a_patch() {
        let file = parse("a.txt", "modified", TWO);
        assert_eq!(
            hunk_patch(&file, &file.hunks[1], |_| false),
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -9,6 +9,6 @@\n 9\n 10\n 11\n-12\n+twelve\n 13\n 14\n"
        );
    }

    #[test]
    fn keeps_missing_newlines_and_new_files() {
        let file =
            parse("n.txt", "added", "--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1 @@\n+x\n\\ No newline at end of file\n");
        assert!(
            hunk_patch(&file, &file.hunks[0], |_| false)
                .ends_with("@@ -0,0 +1,1 @@\n+x\n\\ No newline at end of file\n")
        );
        assert!(file.text.contains("new file mode"));
    }

    #[test]
    fn binary_changes_have_no_pieces() {
        // The service sends no patch for a binary file, so there is nothing to undo.
        let bare = parse("bin.dat", "modified", "");
        assert!(bare.hunks.is_empty() && bare.additions == 0 && bare.deletions == 0);
        let told = parse("bin.dat", "modified", "Binary files a/bin.dat and b/bin.dat differ\n");
        assert!(told.hunks.is_empty());
    }

    #[test]
    fn identity_ignores_line_numbers() {
        let moved = TWO.replace("@@ -1,14 +1,14 @@", "@@ -5,14 +5,14 @@");
        assert_eq!(parse("a.txt", "modified", TWO).hunks[0].id, parse("a.txt", "modified", &moved).hunks[0].id);
    }

    #[test]
    fn says_why_a_file_has_no_lines() {
        let binary = |to| {
            let patch =
                format!("diff --git a/a.png b/a.png\nindex 1..{to} 100644\nBinary files a/a.png and b/a.png differ\n");
            parse("a.png", "modified", &patch).text
        };
        assert!(binary(2).contains("Binary files"));
        assert_ne!(binary(2), binary(3), "a file that changed again is not seen yet");
        let mode = parse("a.sh", "modified", "diff --git a/a.sh b/a.sh\nold mode 100644\nnew mode 100755\n");
        assert!(mode.text.contains("new mode 100755"));
        let capped = parse("a", "modified", "Index: a\n===\n--- a\n+++ a\n");
        assert!(capped.text.contains("too large"));
        for text in [binary(2), mode.text, capped.text] {
            let shown = gpui_kit::component::diff::DiffFile::parse(&text).unwrap();
            assert!(shown.len() == 1 && shown[0].has_changes() && !shown[0].extended_headers().is_empty(), "{text}");
        }
    }
}
