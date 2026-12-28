//! Writing prompts: everything that needs no window, so it can be tested alone.
//!
//! Each tool of the prompt desk keeps its logic in a module of its own here and
//! depends on no other tool, so any of them can be left out.

pub mod brief;
pub mod check;
pub mod compare;
pub mod context;
pub mod files;
pub mod followups;
pub mod handoff;
pub mod history;
pub mod library;
pub mod lines;
pub mod outbox;
pub mod picture;
pub mod playbook;
pub mod reply;
pub mod rules;
pub mod scratch;
pub mod sketch;
pub mod split;
pub mod terms;
pub mod tidy;
pub mod trace;
pub mod versions;

use std::io;
use std::path::{Path, PathBuf};

/// How much a text adds to what the model reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub characters: usize,
    pub lines: usize,
    /// An estimate: about four characters each. Only the model's own tokenizer knows.
    pub tokens: usize,
}

impl Size {
    pub fn of(text: &str) -> Self {
        let characters = text.chars().count();
        Self { characters, lines: text.lines().count(), tokens: characters.div_ceil(4) }
    }

    /// "1,240 characters, about 310 tokens".
    pub fn label(self) -> String {
        let noun = if self.characters == 1 { "character" } else { "characters" };
        format!("{} {noun}, about {} tokens", grouped(self.characters), grouped(self.tokens))
    }
}

/// "12,400".
pub fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Where the tools keep their files. All of them are plain text the user can edit elsewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folders {
    /// The user's own, for every project.
    pub shared: PathBuf,
    /// The open project's, which can be committed with it.
    pub project: PathBuf,
}

impl Folders {
    pub fn draft(&self, key: &str) -> PathBuf {
        self.shared.join("drafts").join(format!("{}.md", slug(key)))
    }
}

/// A file name that works on every system, made from any text.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_alphanumeric() || c == '_' {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.chars().count() >= 80 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_owned();
    // Windows opens a device instead of a file for these, whatever the extension.
    let device = matches!(out.as_str(), "con" | "prn" | "aux" | "nul")
        || (out.chars().count() == 4 && (out.starts_with("com") || out.starts_with("lpt")));
    if out.is_empty() || device { format!("{out}-file").trim_start_matches('-').to_owned() } else { out }
}

/// Reads a text file. A file that is not there is `None`, not an error.
pub fn load(path: &Path) -> io::Result<Option<String>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).replace("\r\n", "\n"))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Writes a text file whole or not at all, so closing the app halfway cannot cut it short.
pub fn save(path: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".new");
    let fresh = path.with_file_name(name);
    std::fs::write(&fresh, text)?;
    std::fs::rename(&fresh, path)
}

/// Like [`save`], and removes the file when there is nothing left to keep.
pub fn keep(path: &Path, text: &str) -> io::Result<()> {
    if !text.trim().is_empty() {
        return save(path, text);
    }
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The files in a folder with this extension, by name. No folder means no files.
pub fn list(folder: &Path, extension: &str) -> io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.is_file() && path.extension().is_some_and(|found| found == extension))
        .collect();
    files.sort();
    Ok(files)
}

/// Adds a passage to a text as a paragraph of its own.
pub fn joined(text: &str, passage: &str) -> String {
    let (text, passage) = (text.trim_end(), passage.trim());
    match (text.is_empty(), passage.is_empty()) {
        (true, _) => passage.to_owned(),
        (_, true) => text.to_owned(),
        _ => format!("{text}\n\n{passage}"),
    }
}
