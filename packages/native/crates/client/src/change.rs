//! A diff as data: files, hunks and numbered lines.

use crate::model::FileDiff;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeLine {
    pub kind: LineKind,
    /// Without the marker and without a trailing `\r`.
    pub text: String,
    /// One-based line numbers in the old and the new file.
    pub old: Option<u32>,
    pub new: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeHunk {
    pub old_start: u32,
    pub new_start: u32,
    /// The enclosing function or heading git names after the `@@`.
    pub section: String,
    pub lines: Vec<ChangeLine>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FileStatus {
    Added,
    Deleted,
    Renamed,
    #[default]
    Modified,
}

impl FileStatus {
    pub fn letter(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Modified => "M",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileChange {
    /// Relative to the repository, with forward slashes. A deleted file keeps its old path.
    pub path: String,
    /// Where a renamed file came from.
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub binary: bool,
    pub hunks: Vec<ChangeHunk>,
}

impl FileChange {
    pub fn lines(&self) -> impl Iterator<Item = &ChangeLine> {
        self.hunks.iter().flat_map(|hunk| &hunk.lines)
    }

    pub fn count(&self, kind: LineKind) -> usize {
        self.lines().filter(|line| line.kind == kind).count()
    }

    pub fn added(&self) -> usize {
        self.count(LineKind::Added)
    }

    pub fn removed(&self) -> usize {
        self.count(LineKind::Removed)
    }

    /// One file of a session's changes as the server sends them.
    pub fn from_server(diff: &FileDiff) -> Self {
        let mut file = parse(&diff.patch).into_iter().next().unwrap_or_default();
        file.path = diff.file.replace('\\', "/");
        file.status = match diff.status.as_str() {
            "added" => FileStatus::Added,
            "deleted" => FileStatus::Deleted,
            _ => file.status,
        };
        file
    }
}

/// Reads unified diffs, with or without git's headers.
pub fn parse(text: &str) -> Vec<FileChange> {
    let mut files: Vec<FileChange> = Vec::new();
    let (mut old, mut new, mut old_left, mut new_left) = (0u32, 0u32, 0u32, 0u32);
    // Whether the current file was opened by a `diff --git` line, so `---` belongs to it.
    let mut headed = false;
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if old_left > 0 || new_left > 0 {
            let (kind, body) = match line.as_bytes().first() {
                Some(b'+') => (LineKind::Added, &line[1..]),
                Some(b'-') => (LineKind::Removed, &line[1..]),
                Some(b' ') => (LineKind::Context, &line[1..]),
                Some(b'\\') => continue,
                None => (LineKind::Context, line),
                _ => {
                    (old_left, new_left) = (0, 0);
                    continue;
                }
            };
            let Some(hunk) = files.last_mut().and_then(|file| file.hunks.last_mut()) else { continue };
            let (in_old, in_new) = (kind != LineKind::Added, kind != LineKind::Removed);
            hunk.lines.push(ChangeLine {
                kind,
                text: body.to_owned(),
                old: in_old.then_some(old),
                new: in_new.then_some(new),
            });
            old += u32::from(in_old);
            new += u32::from(in_new);
            old_left = old_left.saturating_sub(u32::from(in_old));
            new_left = new_left.saturating_sub(u32::from(in_new));
            continue;
        }
        if let Some((o, ol, n, nl, section)) = header(line) {
            // An empty side is written with the line before it.
            (old, new) = (o + u32::from(ol == 0), n + u32::from(nl == 0));
            (old_left, new_left) = (ol, nl);
            if files.is_empty() {
                files.push(FileChange::default());
            }
            if let Some(file) = files.last_mut() {
                let lines = Vec::with_capacity((ol + nl).min(4096) as usize);
                file.hunks.push(ChangeHunk { old_start: old, new_start: new, section: section.to_owned(), lines });
            }
            continue;
        }
        if let Some(names) = line.strip_prefix("diff --git ") {
            files.push(FileChange { path: name_of_both(names), ..Default::default() });
            headed = true;
            continue;
        }
        if let Some(name) = line.strip_prefix("--- ") {
            if !headed || files.last().is_some_and(|file| !file.hunks.is_empty()) {
                files.push(FileChange::default());
            }
            headed = false;
            let Some(file) = files.last_mut() else { continue };
            match side(name, "a/") {
                Some(path) => file.path = path,
                None => file.status = FileStatus::Added,
            }
            continue;
        }
        let Some(file) = files.last_mut() else { continue };
        if let Some(name) = line.strip_prefix("+++ ") {
            match side(name, "b/") {
                Some(path) => file.path = path,
                None => file.status = FileStatus::Deleted,
            }
        } else if line.starts_with("new file mode") {
            file.status = FileStatus::Added;
        } else if line.starts_with("deleted file mode") {
            file.status = FileStatus::Deleted;
        } else if let Some(name) = line.strip_prefix("rename from ") {
            file.old_path = Some(unquote(name));
            file.status = FileStatus::Renamed;
        } else if let Some(name) = line.strip_prefix("rename to ") {
            file.path = unquote(name);
        } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            file.binary = true;
        }
    }
    files
}

/// `@@ -a,b +c,d @@ section`.
fn header(line: &str) -> Option<(u32, u32, u32, u32, &str)> {
    let (ranges, section) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let pair = |range: &str| {
        let (start, len) = range.split_once(',').unwrap_or((range, "1"));
        Some((start.parse::<u32>().ok()?, len.parse::<u32>().ok()?))
    };
    let (old, new) = (pair(old)?, pair(new)?);
    Some((old.0, old.1, new.0, new.1, section.trim()))
}

/// The path of a `---` or `+++` line, or nothing for `/dev/null`.
fn side(name: &str, prefix: &str) -> Option<String> {
    let name = unquote(name.split('\t').next().unwrap_or(name));
    if name == "/dev/null" {
        return None;
    }
    Some(name.strip_prefix(prefix).unwrap_or(&name).to_owned())
}

/// `a/x b/x` names one file twice unless it was renamed, and then other lines name it.
fn name_of_both(names: &str) -> String {
    if let Some(inner) = names.strip_prefix('"') {
        let end = inner.find("\" ").map_or(names.len(), |at| at + 2);
        let name = unquote(&names[..end]);
        return name.strip_prefix("a/").unwrap_or(&name).to_owned();
    }
    let half = names.len() / 2;
    let name = names.get(..half).unwrap_or(names);
    name.strip_prefix("a/").unwrap_or(name).to_owned()
}

/// Git quotes names that hold control characters, quotes or backslashes.
fn unquote(name: &str) -> String {
    let Some(inner) = name.strip_prefix('"').and_then(|name| name.strip_suffix('"')) else {
        return name.to_owned();
    };
    let mut bytes = Vec::with_capacity(inner.len());
    let mut rest = inner.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        rest = tail;
        if first != b'\\' {
            bytes.push(first);
            continue;
        }
        let Some((&code, tail)) = rest.split_first() else { break };
        let octal = rest.get(..3).and_then(|digits| std::str::from_utf8(digits).ok());
        if let Some(byte) = octal.and_then(|digits| u8::from_str_radix(digits, 8).ok()) {
            bytes.push(byte);
            rest = &rest[3..];
            continue;
        }
        bytes.push(match code {
            b'n' => b'\n',
            b't' => b'\t',
            b'r' => b'\r',
            other => other,
        });
        rest = tail;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
