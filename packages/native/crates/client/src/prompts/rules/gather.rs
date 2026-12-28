//! Finds the rule files on disk, the way the service does.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::prompts::{Size, load};

/// Rule files are short. A longer one is cut, so that a stray log cannot stall the app.
const MOST: usize = 400_000;
const NAMES: [&str; 2] = ["banyancode.json", "banyancode.jsonc"];

/// Why a file is in the list. The first three are sent with every prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The user's own, for every project.
    Everywhere,
    /// In the project's folder or one above it.
    Folder,
    /// Named under `instructions` in a settings file.
    Settings,
    /// Below the project's folder, next to a file the draft names. Not sent.
    Nearby,
    /// A rule file of another tool. Not sent.
    Other,
}

impl Why {
    pub fn is_sent(self) -> bool {
        matches!(self, Self::Everywhere | Self::Folder | Self::Settings)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// Short where it can be: relative to the project, or from `~`.
    pub name: String,
    pub why: Why,
    pub text: String,
    /// Why there is no text, such as a web address that is not opened here.
    pub problem: Option<String>,
}

impl Source {
    pub fn size(&self) -> Size {
        Size::of(&self.text)
    }
}

/// Where to look.
#[derive(Clone, Debug, Default)]
pub struct Roots {
    pub directory: PathBuf,
    pub home: Option<PathBuf>,
    /// The service's settings folder.
    pub config: Option<PathBuf>,
}

impl Roots {
    /// The folders the service uses on this computer.
    pub fn here(directory: &str) -> Self {
        let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let home = set(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
        let config = set("BANYANCODE_CONFIG_DIR").or_else(|| set("OPENCODE_CONFIG_DIR")).or_else(|| {
            let base = set("XDG_CONFIG_HOME").or_else(|| Some(home.as_ref()?.join(".config")))?;
            Some(base.join("banyancode"))
        });
        Self { directory: PathBuf::from(directory), home, config }
    }

    fn name(&self, path: &Path) -> String {
        let short = |path: &Path| path.to_string_lossy().replace('\\', "/");
        if let Ok(inside) = path.strip_prefix(&self.directory) {
            return short(inside);
        }
        match self.home.as_ref().and_then(|home| path.strip_prefix(home).ok()) {
            Some(inside) => format!("~/{}", short(inside)),
            None => path.display().to_string(),
        }
    }

    /// The project's folder and those above it that count, nearest first.
    fn above(&self) -> Vec<PathBuf> {
        let start = &self.directory;
        let root = start.ancestors().find(|folder| folder.join(".git").exists()).unwrap_or(start);
        // Below the home folder the service looks all the way up to it, past the repository.
        let stop = self.home.as_deref().filter(|home| start.starts_with(home)).unwrap_or(root);
        start.ancestors().take_while(|folder| folder.starts_with(stop)).map(Path::to_path_buf).collect()
    }
}

/// Reads every rule file that bears on the draft: the ones that are sent, in the order they are
/// sent, then the ones that are not. `paths` are the project files the draft names.
pub fn gather(roots: &Roots, paths: &[String]) -> Vec<Source> {
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut found: Vec<Source> = Vec::new();
    let mut read = |path: PathBuf, why: Why, found: &mut Vec<Source>| {
        if seen.contains(&path) {
            return;
        }
        let (text, problem) = match load(&path) {
            Ok(None) => return,
            Ok(Some(text)) if text.trim().is_empty() => return,
            Ok(Some(text)) if text.len() > MOST => {
                let end = (0..=MOST).rev().find(|end| text.is_char_boundary(*end)).unwrap_or(0);
                (text[..end].to_owned(), Some("This file is very long. Only its start is shown.".to_owned()))
            }
            Ok(Some(text)) => (text, None),
            Err(_) if path.is_dir() => return,
            Err(error) => (String::new(), Some(format!("It could not be read: {error}"))),
        };
        found.push(Source { name: roots.name(&path), why, text, problem });
        seen.push(path);
    };
    if let Some(config) = &roots.config {
        read(config.join("AGENTS.md"), Why::Everywhere, &mut found);
    }
    let above = roots.above();
    for folder in &above {
        read(folder.join("AGENTS.md"), Why::Folder, &mut found);
    }
    for entry in configured(roots) {
        if entry.starts_with("http://") || entry.starts_with("https://") {
            let problem = Some("A web address. The service loads it, this list does not.".to_owned());
            found.push(Source { name: entry, why: Why::Settings, text: String::new(), problem });
            continue;
        }
        let matches = matching(roots, &above, &entry);
        if matches.is_empty() {
            let problem = Some("No file was found for this entry.".to_owned());
            found.push(Source { name: entry, why: Why::Settings, text: String::new(), problem });
        }
        for path in matches {
            read(path, Why::Settings, &mut found);
        }
    }
    for path in paths {
        let file = roots.directory.join(path);
        let folders = file.ancestors().skip(usize::from(!file.is_dir()));
        for folder in folders.take_while(|folder| folder.starts_with(&roots.directory) && *folder != roots.directory) {
            read(folder.join("AGENTS.md"), Why::Nearby, &mut found);
        }
    }
    for name in ["CLAUDE.md", ".cursorrules", ".github/copilot-instructions.md"] {
        read(roots.directory.join(name), Why::Other, &mut found);
    }
    found
}

/// The `instructions` entries of every settings file that applies.
fn configured(roots: &Roots) -> Vec<String> {
    let project = roots.directory.ancestors().flat_map(|folder| [folder.join(".banyancode"), folder.to_path_buf()]);
    let mut entries: Vec<String> = Vec::new();
    for folder in roots.config.iter().cloned().chain(project) {
        for name in NAMES {
            let Ok(Some(text)) = load(&folder.join(name)) else { continue };
            let Ok(value) = serde_json::from_str::<Value>(&plain_json(&text)) else { continue };
            let list = value.get("instructions").and_then(Value::as_array).into_iter().flatten();
            for entry in list.filter_map(Value::as_str) {
                if !entries.iter().any(|known| known == entry) {
                    entries.push(entry.to_owned());
                }
            }
        }
    }
    entries
}

/// The files an entry stands for. `*` works in the last part of a path; the service also knows `**`.
fn matching(roots: &Roots, above: &[PathBuf], entry: &str) -> Vec<PathBuf> {
    let entry = match (entry.strip_prefix("~/"), &roots.home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(entry),
    };
    let bases = if entry.is_absolute() { vec![PathBuf::new()] } else { above.to_vec() };
    let mut found = Vec::new();
    for base in bases {
        let path = base.join(&entry);
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        if !name.contains('*') {
            found.extend(path.is_file().then_some(path));
            continue;
        }
        let Some(folder) = path.parent().and_then(|folder| std::fs::read_dir(folder).ok()) else { continue };
        let mut files: Vec<PathBuf> = folder
            .filter_map(|file| Some(file.ok()?.path()))
            .filter(|file| file.is_file() && file.file_name().is_some_and(|it| fits(&name, &it.to_string_lossy())))
            .collect();
        files.sort();
        found.extend(files);
    }
    found
}

fn fits(pattern: &str, name: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else { return pattern == name };
    let Some(mut left) = name.strip_prefix(start) else { return false };
    let mut parts = rest.split('*').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return left.ends_with(part);
        }
        let Some(at) = left.find(part) else { return false };
        left = &left[at + part.len()..];
    }
    true
}

/// Takes comments and trailing commas out of JSON, and leaves what is inside strings alone.
fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut string = false;
    while let Some(c) = chars.next() {
        if string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                string = true;
                out.push(c);
            }
            ('/', Some('/')) => while chars.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            (']' | '}', _) => {
                let kept = out.trim_end();
                if kept.ends_with(',') {
                    out.truncate(kept.len() - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// The project paths in a draft: anything with a folder in it that stays inside the project.
pub fn mentioned(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for chunk in text.split_whitespace() {
        let edge = |c: char| !c.is_alphanumeric() && !matches!(c, '/' | '\\' | '.' | '_');
        let core = chunk.trim_matches(edge).trim_end_matches('.').replace('\\', "/");
        let core = core.split(':').next().unwrap_or_default().trim_start_matches("./").trim_end_matches('/');
        let inside = core.contains('/') && !chunk.contains("://") && !core.starts_with('/');
        if inside && !core.split('/').any(|part| part.is_empty() || part == "..") && !found.iter().any(|it| it == core)
        {
            found.push(core.to_owned());
        }
        if found.len() == 40 {
            break;
        }
    }
    found
}

/// The rules of the demo's project, which has no folder on disk.
pub fn demo(paths: &[String]) -> Vec<Source> {
    let source = |name: &str, why, text: &str| Source { name: name.into(), why, text: text.into(), problem: None };
    let mut sources =
        vec![source("~/.config/banyancode/AGENTS.md", Why::Everywhere, OWN), source("AGENTS.md", Why::Folder, PROJECT)];
    if paths.iter().any(|path| path.starts_with("src/auth")) {
        sources.push(source("src/auth/AGENTS.md", Why::Nearby, AUTH));
    }
    sources
}

const OWN: &str = "# How I like to work

- Keep answers short. Say what changed and why.
- Never commit or push unless I ask for it.
- Do not add comments that repeat the code.
";

const PROJECT: &str = "# Harbor

Berth booking for marinas. TypeScript, Bun, Prisma and Postgres.

## Commands

- Install with `bun install`, never npm.
- Run the tests with `bun test`. Run one file with `bun test path/to/file`.
- `bun run check` runs the type check and the linter. It must pass before the work is done.

```sh
bun run dev      # the app on port 3000
bun run db:seed  # berths and bookings to try things with
```

## Code

- Use `Result` from `src/lib/result.ts` for things that can fail. Do not throw across modules.
- Money is always an integer number of cents.
- Dates are stored in UTC and shown in the marina's time zone.
- Do not add new dependencies without asking first.
- Named exports only. Do not use default exports.

## Database

- Every schema change needs a migration in `src/db/migrations`.
- Never edit a migration that is already merged.
- Read through a repository. Views and routes must not call Prisma.

## Tests

- Every bug fix starts with a test that fails.
- Tests use the real database from `docker compose`, not mocks.

## Pages

- Every page has a loading, an empty and an error state.
- Colours come from the theme. No literal colours in components.
";

const AUTH: &str = "# Sign-in

- Session cookies are read in `session.ts` and nowhere else.
- Never log a token, a cookie or a credential.
- Keep magic links working for devices without passkeys.
";
