//! Saved prompts: Markdown files with named blanks, and how they become text or slash commands.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

use super::{Folders, list, load, save, slug};
use crate::model::{Message, MessageBody, Outcome, Part, ToolState};

/// A file above this is not a prompt somebody wrote.
const LARGEST: u64 = 256 * 1024;
const LONGEST_BLANK: usize = 400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    /// In the project's folder, so it can be committed.
    #[default]
    Project,
    /// The user's own, in every project.
    Shared,
}

impl Place {
    pub fn folder(self, folders: &Folders) -> PathBuf {
        match self {
            Self::Project => folders.project.join("library"),
            Self::Shared => folders.shared.join("library"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Project => "Project",
            Self::Shared => "Shared",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    pub name: String,
    pub about: String,
    pub body: String,
    /// Front matter this app does not use. It is written back as it was.
    pub extra: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub place: Place,
    pub path: PathBuf,
    pub saved: Saved,
}

impl Saved {
    /// Reads a file. `stem` names it when the file has no name of its own.
    pub fn parse(text: &str, stem: &str) -> Self {
        let text = text.replace("\r\n", "\n");
        let text = text.trim_start_matches('\u{feff}');
        let mut saved = Self::default();
        let front = text.strip_prefix("---\n").and_then(|rest| {
            let mut at = 0;
            for line in rest.split_inclusive('\n') {
                if line.trim_end() == "---" {
                    return Some((&rest[..at], &rest[at + line.len()..]));
                }
                at += line.len();
            }
            None
        });
        // A prompt may open with a rule of its own. Only "key: value" lines are front matter.
        let front = front.filter(|(head, _)| {
            head.lines()
                .all(|line| line.trim().is_empty() || line.starts_with([' ', '\t', '#', '-']) || key_of(line).is_some())
        });
        let Some((head, body)) = front else {
            saved.name = stem.to_owned();
            saved.body = text.trim().to_owned();
            return saved;
        };
        saved.body = body.trim().to_owned();
        let mut lines = head.lines().peekable();
        while let Some(line) = lines.next() {
            let Some((key, value)) = key_of(line).filter(|(key, _)| matches!(*key, "name" | "about")) else {
                saved.extra.push(line.to_owned());
                continue;
            };
            let mut value = unquoted(value);
            if matches!(value.as_str(), "|" | "|-" | ">" | ">-") {
                value.clear();
                while let Some(more) = lines.next_if(|line| line.starts_with([' ', '\t'])) {
                    if !value.is_empty() {
                        value.push(' ');
                    }
                    value.push_str(more.trim());
                }
            }
            if key == "name" {
                saved.name = value;
            } else {
                saved.about = value;
            }
        }
        if saved.name.is_empty() {
            saved.name = stem.to_owned();
        }
        saved
    }

    pub fn write(&self) -> String {
        let mut out = format!("---\nname: {}\n", quoted(&self.name));
        if !self.about.trim().is_empty() {
            let _ = writeln!(out, "about: {}", quoted(&self.about));
        }
        for line in &self.extra {
            let _ = writeln!(out, "{line}");
        }
        let _ = write!(out, "---\n\n{}\n", self.body.trim());
        out
    }

    /// Whether every word of the search is somewhere in the prompt.
    pub fn matches(&self, query: &str) -> bool {
        let text = format!("{}\n{}\n{}", self.name, self.about, self.body).to_lowercase();
        query.to_lowercase().split_whitespace().all(|word| text.contains(word))
    }
}

fn key_of(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once(':')?;
    let plain = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    (plain && (value.is_empty() || value.starts_with([' ', '\t']))).then(|| (key, value.trim()))
}

fn unquoted(value: &str) -> String {
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        return serde_json::from_str(value).unwrap_or_else(|_| value[1..value.len() - 1].to_owned());
    }
    if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
        return value[1..value.len() - 1].replace("''", "'");
    }
    value.to_owned()
}

/// One line of YAML. Quotes only where a plain value would read as something else.
fn quoted(value: &str) -> String {
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let plain = value.chars().next().is_some_and(char::is_alphabetic)
        && !value.contains([':', '#', '"', '\\'])
        && !matches!(value.to_lowercase().as_str(), "true" | "false" | "null" | "yes" | "no" | "on" | "off");
    if plain { value } else { serde_json::Value::String(value).to_string() }
}

/// Every saved prompt, the project's first, and what could not be read.
pub fn read_all(folders: &Folders) -> (Vec<Entry>, Vec<String>) {
    let (mut entries, mut problems) = (Vec::new(), Vec::new());
    for place in [Place::Project, Place::Shared] {
        let folder = place.folder(folders);
        let files = match list(&folder, "md") {
            Ok(files) => files,
            Err(error) => {
                problems.push(format!("Could not read {}: {error}", folder.display()));
                continue;
            }
        };
        let mut found = Vec::new();
        for path in files {
            let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > LARGEST) {
                problems.push(format!("{file} is too large for a prompt, so it is not listed."));
                continue;
            }
            match load(&path) {
                Ok(Some(text)) => {
                    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    found.push(Entry { place, saved: Saved::parse(&text, &stem), path });
                }
                Ok(None) => {}
                Err(error) => problems.push(format!("Could not read {file}: {error}")),
            }
        }
        found.sort_by_cached_key(|entry: &Entry| entry.saved.name.to_lowercase());
        entries.extend(found);
    }
    (entries, problems)
}

/// Saves a prompt. `old` is the file it was read from, which moves when the place changes.
pub fn store(folders: &Folders, place: Place, saved: &Saved, old: Option<&Entry>) -> io::Result<PathBuf> {
    if let Some(old) = old.filter(|old| old.place == place) {
        save(&old.path, &saved.write())?;
        return Ok(old.path.clone());
    }
    let path = free(&place.folder(folders), &slug(&saved.name));
    save(&path, &saved.write())?;
    if let Some(old) = old {
        std::fs::remove_file(&old.path)?;
    }
    Ok(path)
}

/// A file name nothing uses yet, so two prompts with one name both stay.
fn free(folder: &Path, stem: &str) -> PathBuf {
    let first = folder.join(format!("{stem}.md"));
    if !first.exists() {
        return first;
    }
    (2..).map(|n| folder.join(format!("{stem}-{n}.md"))).find(|path| !path.exists()).unwrap_or(first)
}

/// Something the app can fill in by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Known {
    Branch,
    ChangedFiles,
    Project,
    LastAnswer,
    LastError,
}

impl Known {
    pub const ALL: [(Self, &'static str); 5] = [
        (Self::Branch, "branch"),
        (Self::ChangedFiles, "changed files"),
        (Self::Project, "project"),
        (Self::LastAnswer, "last answer"),
        (Self::LastError, "last error"),
    ];

    pub fn of(name: &str) -> Option<Self> {
        let name = key(name);
        Self::ALL.into_iter().find(|(_, known)| *known == name).map(|(known, _)| known)
    }

    /// What to say when there is nothing to fill in.
    pub fn missing(self) -> &'static str {
        match self {
            Self::Branch => "The branch is not known here. Type it in.",
            Self::ChangedFiles => "No changed files were found. Type them in.",
            Self::Project => "The project is not known here. Type it in.",
            Self::LastAnswer => "There is no finished answer in this session. Type it in.",
            Self::LastError => "There is no error in this session. Type it in.",
        }
    }
}

/// What the app knows right now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub branch: Option<String>,
    pub changed: Vec<String>,
    pub project: Option<String>,
    pub answer: Option<String>,
    pub error: Option<String>,
}

impl Facts {
    pub fn get(&self, known: Known) -> Option<String> {
        let found = match known {
            Known::Branch => self.branch.clone(),
            Known::ChangedFiles => {
                Some(self.changed.iter().map(|file| format!("- {file}")).collect::<Vec<_>>().join("\n"))
            }
            Known::Project => self.project.clone(),
            Known::LastAnswer => self.answer.clone(),
            Known::LastError => self.error.clone(),
        };
        found.filter(|text| !text.trim().is_empty())
    }
}

/// The text of the newest answer that is finished.
pub fn last_answer(messages: &[Message]) -> Option<String> {
    messages.iter().rev().find_map(|message| {
        let MessageBody::Assistant(answer) = &message.body else { return None };
        message.time.completed?;
        let text: Vec<&str> = answer
            .content
            .iter()
            .filter_map(|part| match part {
                Part::Text { text } if !text.trim().is_empty() => Some(text.trim()),
                _ => None,
            })
            .collect();
        (!text.is_empty()).then(|| text.join("\n\n"))
    })
}

/// The newest thing that failed: a tool, a command, or the model's answer itself.
pub fn last_error(messages: &[Message]) -> Option<String> {
    messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::Assistant(answer) => {
            if let Some(error) = &answer.error {
                return Some(error.message.trim().to_owned()).filter(|text| !text.is_empty());
            }
            answer.content.iter().rev().find_map(|part| match part {
                Part::Tool(tool) => match &tool.state {
                    ToolState::Error { error, .. } => {
                        Some(format!("{}: {}", tool.name, error.message.trim())).filter(|_| !error.message.is_empty())
                    }
                    // A command that ran and failed counts as completed. Its exit code says otherwise.
                    ToolState::Completed { input, metadata, .. }
                        if metadata.get("exit").and_then(serde_json::Value::as_f64).is_some_and(|exit| exit != 0.) =>
                    {
                        let command = input.get("command").and_then(serde_json::Value::as_str).unwrap_or(&tool.name);
                        Some(format!("$ {command}\n{}", tool.state.text().trim()).trim().to_owned())
                    }
                    _ => None,
                },
                _ => None,
            })
        }
        MessageBody::Shell { command, exit: Some(exit), output, .. } if *exit != 0. => {
            let output = output.as_ref().map(|output| output.output.trim()).unwrap_or_default();
            Some(format!("$ {command}\n{output}").trim().to_owned())
        }
        MessageBody::Idle { outcome: Some(Outcome::Failed), error: Some(error) } => {
            Some(error.message.trim().to_owned()).filter(|text| !text.is_empty())
        }
        _ => None,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Free text, with what stands there at first.
    Text(String),
    Choice(Vec<String>),
    Known(Known),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blank {
    pub name: String,
    pub kind: Kind,
}

/// Names are the same whatever their case and spacing.
pub fn key(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Reads what is between the braces. Templates of other tools, such as `{{ user.name }}`, are left alone.
fn blank(inner: &str) -> Option<Blank> {
    let end = inner.find(['=', '|']);
    let name = inner[..end.unwrap_or(inner.len())].split_whitespace().collect::<Vec<_>>().join(" ");
    let plain = name.chars().next().is_some_and(char::is_alphanumeric)
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'));
    if !plain {
        return None;
    }
    let rest = end.map(|end| (inner.as_bytes()[end], &inner[end + 1..]));
    let kind = match rest {
        Some((b'|', choices)) => {
            let mut found: Vec<String> = Vec::new();
            for choice in choices.split('|').map(str::trim).filter(|choice| !choice.is_empty()) {
                if !found.iter().any(|known| known == choice) {
                    found.push(choice.to_owned());
                }
            }
            if found.is_empty() { Kind::Text(String::new()) } else { Kind::Choice(found) }
        }
        Some((_, default)) => Kind::Text(default.trim().to_owned()),
        None => Known::of(&name).map_or_else(|| Kind::Text(String::new()), Kind::Known),
    };
    Some(Blank { name, kind })
}

enum Token<'a> {
    Text(&'a str),
    Blank(&'a str, Blank),
}

fn tokens(body: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let (mut from, mut at) = (0, 0);
    while let Some(open) = body[at..].find("{{").map(|open| at + open) {
        let inner = &body[open + 2..];
        let found = inner
            .find("}}")
            .filter(|&end| end <= LONGEST_BLANK && !inner[..end].contains(['\n', '{']))
            .and_then(|end| Some((end, blank(&inner[..end])?)));
        let Some((end, blank)) = found else {
            at = open + 2;
            continue;
        };
        let close = open + 2 + end + 2;
        if from < open {
            out.push(Token::Text(&body[from..open]));
        }
        out.push(Token::Blank(&body[open..close], blank));
        (from, at) = (close, close);
    }
    if from < body.len() {
        out.push(Token::Text(&body[from..]));
    }
    out
}

/// The blanks of a prompt in reading order. A name that comes back is one blank.
pub fn blanks(body: &str) -> Vec<Blank> {
    let mut found: Vec<Blank> = Vec::new();
    for token in tokens(body) {
        let Token::Blank(_, blank) = token else { continue };
        let Some(known) = found.iter_mut().find(|known| key(&known.name) == key(&blank.name)) else {
            found.push(blank);
            continue;
        };
        // The default or the choices may be written at any of the places.
        if matches!(&known.kind, Kind::Text(text) if text.is_empty()) {
            known.kind = blank.kind;
        }
    }
    found
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece {
    Plain,
    Filled,
    /// A blank that has nothing yet, shown as it is written.
    Open,
}

/// The prompt with its blanks filled in, piece by piece. `None` leaves a blank open.
pub fn fill(body: &str, value: impl Fn(&str) -> Option<String>) -> Vec<(Piece, String)> {
    tokens(body)
        .into_iter()
        .map(|token| match token {
            Token::Text(text) => (Piece::Plain, text.to_owned()),
            Token::Blank(raw, blank) => match value(&blank.name).filter(|text| !text.trim().is_empty()) {
                Some(text) => (Piece::Filled, text.trim().to_owned()),
                None => (Piece::Open, raw.to_owned()),
            },
        })
        .collect()
}

pub fn text_of(pieces: &[(Piece, String)]) -> String {
    pieces.iter().map(|(_, text)| text.as_str()).collect()
}

/// A prompt as the server's slash command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    /// The whole file.
    pub text: String,
    /// What to type, such as `/review <file> <focus>`.
    pub usage: String,
    /// What the user should know before it is written.
    pub notes: Vec<String>,
}

/// Writes blanks the way the server reads them: `$ARGUMENTS` for one, `$1`, `$2` and so on for more.
pub fn command(saved: &Saved, name: &str, project: Option<&str>) -> Command {
    let blanks = blanks(&saved.body);
    let asked: Vec<&Blank> = blanks.iter().filter(|blank| !matches!(blank.kind, Kind::Known(_))).collect();
    let mut notes = own_syntax(&saved.body);
    let mut body = String::new();
    for token in tokens(&saved.body) {
        match token {
            Token::Text(text) => body.push_str(text),
            Token::Blank(_, blank) => {
                let place = asked.iter().position(|known| key(&known.name) == key(&blank.name));
                match (place, Known::of(&blank.name)) {
                    (Some(_), _) if asked.len() == 1 => body.push_str("$ARGUMENTS"),
                    (Some(place), _) => {
                        let _ = write!(body, "${}", place + 1);
                    }
                    (None, Some(Known::Branch)) => body.push_str("!`git branch --show-current`"),
                    (None, Some(Known::ChangedFiles)) => body.push_str("!`git status --short`"),
                    (None, Some(Known::Project)) => body.push_str(project.unwrap_or("this project")),
                    (None, Some(Known::LastAnswer)) => body.push_str("(your last answer in this conversation)"),
                    (None, Some(Known::LastError)) => body.push_str("(the last error in this conversation)"),
                    (None, None) => {}
                }
            }
        }
    }
    let usage = asked.iter().fold(format!("/{name}"), |usage, blank| format!("{usage} <{}>", blank.name));
    if asked.len() > 1 {
        notes.push("Put a part in quotes when it has spaces. The last part takes the rest of the line.".into());
    }
    for blank in &asked {
        match &blank.kind {
            Kind::Text(default) if !default.is_empty() => {
                notes.push(format!(
                    "A command has no defaults, so type the {} each time. Here it was: {default}",
                    blank.name
                ));
            }
            Kind::Choice(choices) => notes.push(format!("{} is typed: {}.", blank.name, choices.join(", "))),
            _ => {}
        }
    }
    if blanks.iter().any(|blank| matches!(blank.kind, Kind::Known(Known::Branch | Known::ChangedFiles))) {
        notes.push("The branch and the changed files are read with git each time the command runs.".into());
    }
    let about = if saved.about.trim().is_empty() { &saved.name } else { &saved.about };
    let choices = asked.iter().map(|blank| match &blank.kind {
        Kind::Choice(choices) => format!("{} ({})", blank.name, choices.join(", ")),
        _ => blank.name.clone(),
    });
    let mut description = about.trim().trim_end_matches('.').to_owned();
    let give = choices.collect::<Vec<_>>().join(", ");
    if !give.is_empty() {
        let _ = write!(description, ". Give: {give}");
    }
    let text = format!("---\ndescription: {}\n---\n\n{}\n", quoted(&description), body.trim());
    Command { text, usage, notes }
}

/// Warns about text the server would replace or run in a command, which a saved prompt leaves alone.
fn own_syntax(body: &str) -> Vec<String> {
    let mut notes = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for (at, _) in body.match_indices('$') {
        let rest = &body[at + 1..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let length = if rest.starts_with("ARGUMENTS") {
            "ARGUMENTS".len()
        } else if digits > 0 && !rest.starts_with('0') {
            digits
        } else {
            continue;
        };
        let found = &body[at..at + 1 + length];
        if !seen.contains(&found) {
            seen.push(found);
            notes.push(format!(
                "The text has {found} in it. A command replaces that with what you type after its name."
            ));
        }
    }
    let mut rest = body;
    while let Some(at) = rest.find("!`") {
        let inner = &rest[at + 2..];
        let Some(end) = inner.find('`') else { break };
        if end > 0 {
            notes.push(format!("The command runs this in the project folder each time: {}", inner[..end].trim()));
        }
        rest = &inner[end + 1..];
    }
    notes
}

/// Offered while the library is empty.
pub fn starters() -> Vec<Saved> {
    let saved = |name: &str, about: &str, body: &str| Saved {
        name: name.into(),
        about: about.into(),
        body: body.into(),
        extra: Vec::new(),
    };
    vec![
        saved(
            "Fix a bug",
            "Find the cause first, then the smallest fix.",
            "This is wrong: {{what happens}}\nIt should do this: {{what should happen}}\n\n\
             The last error was:\n{{last error}}\n\n\
             Reproduce it first and tell me the cause in one or two sentences. Then make the smallest change that \
             fixes the cause, and add a test that fails without it.",
        ),
        saved(
            "Plan before code",
            "A short plan to agree on, with nothing changed yet.",
            "I want to {{goal}}.\n\nDo not change any file yet. Read what you need, then give me:\n\
             1. The files you would touch, and why.\n2. The order you would work in.\n\
             3. Anything that is unclear or could break.\n\nKeep it under {{length=20 lines}}.",
        ),
        saved(
            "Review my changes",
            "A second look at what is not committed.",
            "Review the uncommitted changes on {{branch}}:\n{{changed files}}\n\n\
             Look for {{focus|bugs|security problems|missing tests|unclear code}} first. For each finding give the \
             file and line, what goes wrong, and how sure you are. Do not fix anything yet.",
        ),
        saved(
            "Write tests",
            "Tests for behaviour, not for lines.",
            "Write tests for {{file or function}} in {{project}}.\n\n\
             Cover the normal case, the edges and at least one failure. Follow the style of the tests that are \
             already there and use no new packages. Run them and show me the result.",
        ),
        saved(
            "Explain this code",
            "What it does and what to know before changing it.",
            "Explain {{file or function}} to {{reader|someone new to the project|an experienced developer|a manager}}.\n\n\
             Say what it is for, what calls it, and what would break if it changed. Quote short pieces of code only \
             where they help.",
        ),
        saved(
            "Commit message",
            "One message for what changed.",
            "Write a commit message for the changes in these files:\n{{changed files}}\n\n\
             The first line is at most 72 characters and says what changed. Then say why, in at most \
             {{length=three}} short lines. Do not commit.",
        ),
    ]
}
