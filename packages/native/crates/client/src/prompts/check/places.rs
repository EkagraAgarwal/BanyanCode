//! The files a draft names, and whether the project has them.

use std::ops::Range;

use super::read::{Reading, chunks, trimmed};

/// What the project says about a path in the draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    There,
    /// More than one file has this name.
    Several(Vec<String>),
    /// No such file. The nearest one, if any comes near.
    Missing(Option<String>),
}

/// A path the user wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub range: Range<usize>,
    /// With `/` between folders, and no `@` or line number.
    pub path: String,
    /// The draft asks for this file to be made, so it need not exist.
    pub new: bool,
}

const ENDINGS: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "java", "kt", "swift", "c", "h", "cc", "cpp", "hpp",
    "cs", "rb", "php", "scala", "zig", "lua", "sh", "ps1", "bat", "sql", "prisma", "graphql", "proto", "json", "jsonc",
    "yaml", "yml", "toml", "xml", "html", "css", "scss", "less", "vue", "svelte", "astro", "md", "mdx", "txt", "lock",
    "ini", "cfg", "conf", "env", "csv", "ipynb", "tf", "ex", "exs", "erl", "hs", "ml", "dart", "wgsl", "glsl",
];

/// Names of tools that look like files.
const TOOLS: &[&str] = &[
    "node.js",
    "next.js",
    "vue.js",
    "react.js",
    "three.js",
    "express.js",
    "d3.js",
    "nuxt.js",
    "ember.js",
    "nest.js",
    "alpine.js",
    "chart.js",
    "solid.js",
    "discord.js",
    "backbone.js",
    "moment.js",
    "day.js",
    "socket.io",
    "asp.net",
];

const MAKING: &[&str] = &[
    "create", "new", "called", "named", "into", "save", "generate", "output", "rename", "write", "extract", "export",
    "scaffold", "copy",
];

pub fn named(text: &str, reading: &Reading) -> Vec<Named> {
    let mut found: Vec<Named> = Vec::new();
    for sentence in &reading.sentences {
        let mut making = false;
        for chunk in chunks(text, sentence.range.clone()) {
            let raw = &text[chunk.clone()];
            let inner = trimmed(raw);
            let core = &raw[inner.clone()];
            let low = core.to_lowercase();
            let Some(path) = path(core) else {
                making |= MAKING.contains(&low.as_str());
                continue;
            };
            let start = chunk.start + inner.start;
            if found.len() >= 40 {
                return found;
            }
            found.push(Named { range: start..start + core.len(), path, new: making });
        }
    }
    found
}

/// The path in a chunk, if it names one file inside the project.
fn path(core: &str) -> Option<String> {
    let mention = core.starts_with('@');
    let core = core.strip_prefix('@').unwrap_or(core);
    if core.contains("://") || core.starts_with("www.") || core.contains(['*', '{', '(', '=', '$', '<', '|']) {
        return None;
    }
    let core = core.split('#').next()?;
    let mut path = core.replace('\\', "/");
    // A line number after the name: `session.ts:42:7`.
    while let Some((before, after)) = path.rsplit_once(':') {
        if after.is_empty() || !after.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            break;
        }
        path = before.to_owned();
    }
    if path.contains(':') || path.starts_with(['/', '~']) || path.starts_with("../") {
        return None;
    }
    let path = path.trim_start_matches("./");
    let name = path.rsplit('/').next()?;
    let (stem, ending) = name.rsplit_once('.')?;
    let known = ENDINGS.contains(&ending.to_lowercase().as_str());
    let plain = !path.contains('/') && !mention;
    if !known || (stem.is_empty() && plain) || TOOLS.contains(&name.to_lowercase().as_str()) {
        return None;
    }
    // "v1.2.c" and "e.g" are no files.
    (!stem.chars().all(|c| c.is_ascii_digit() || c == '.') || path.contains('/')).then(|| path.to_owned())
}

/// What to ask the project's file search for, from the closest question to the loosest.
pub fn searches(path: &str) -> Vec<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.split('.').next().filter(|stem| !stem.is_empty()).unwrap_or(name);
    let word = stem.split(['-', '_']).max_by_key(|word| word.chars().count()).unwrap_or(stem);
    let start: String = word.chars().take(4).collect();
    let mut searches = vec![name.to_owned(), stem.to_owned(), word.to_owned(), start];
    searches.dedup();
    searches
}

/// Judges a path by the files the project's search gave back.
pub fn look(path: &str, files: &[String]) -> Seen {
    let wanted = path.to_lowercase();
    let end = format!("/{wanted}");
    let norm: Vec<String> = files.iter().map(|file| file.replace('\\', "/")).collect();
    if norm.iter().any(|file| file.to_lowercase() == wanted) {
        return Seen::There;
    }
    let mut same: Vec<String> = norm.iter().filter(|file| file.to_lowercase().ends_with(&end)).cloned().collect();
    same.sort();
    same.dedup();
    match same.len() {
        0 => {}
        1 => return Seen::There,
        _ => return Seen::Several(same),
    }
    let near = norm
        .iter()
        .map(|file| (likeness(&wanted, &file.to_lowercase()), file))
        .filter(|(like, _)| *like >= 0.6)
        .max_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.cmp(a.1)));
    Seen::Missing(near.map(|(_, file)| file.clone()))
}

/// 1 for the same path, 0 for nothing in common. The file name counts most.
fn likeness(a: &str, b: &str) -> f32 {
    let split =
        |path: &str| path.rsplit_once('/').map_or((String::new(), path.to_owned()), |(f, n)| (f.into(), n.into()));
    let ((folder_a, name_a), (folder_b, name_b)) = (split(a), split(b));
    let names = close(&name_a, &name_b);
    if folder_a.is_empty() { names } else { names * 0.8 + close(&folder_a, &folder_b) * 0.2 }
}

fn close(a: &str, b: &str) -> f32 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().take(120).collect(), b.chars().take(120).collect());
    let longest = a.len().max(b.len());
    if longest == 0 {
        return 1.;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (corner + usize::from(x != y)).min(row[j] + 1).min(row[j + 1] + 1);
            corner = row[j + 1];
            row[j + 1] = next;
        }
    }
    1. - row[b.len()] as f32 / longest as f32
}
