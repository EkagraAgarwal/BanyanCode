//! Playbooks: Markdown files whose headings are prompts that run one after another.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

use super::{Folders, list, load, save, slug};
use crate::model::{InboxItem, Message, MessageBody, Part, ToolState};

const LARGEST: u64 = 512 * 1024;
const LONGEST_BLANK: usize = 400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Project,
    Shared,
}

impl Place {
    pub fn folder(self, folders: &Folders) -> PathBuf {
        match self {
            Self::Project => folders.project.join("playbooks"),
            Self::Shared => folders.shared.join("playbooks"),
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
pub struct Step {
    pub title: String,
    pub body: String,
}

impl Step {
    /// What is sent. A heading with nothing under it is a prompt by itself.
    pub fn prompt(&self) -> &str {
        if self.body.is_empty() { &self.title } else { &self.body }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Playbook {
    pub name: String,
    /// Front matter this app does not use. It is written back as it was.
    pub extra: Vec<String>,
    /// Text above the first step. It is a note for people and is never sent.
    pub intro: String,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub place: Place,
    pub path: PathBuf,
    pub book: Playbook,
}

impl Playbook {
    /// Reads a file. `stem` names it when the file has no name of its own.
    pub fn parse(text: &str, stem: &str) -> Self {
        let text = text.replace("\r\n", "\n");
        let text = text.trim_start_matches('\u{feff}');
        let mut book = Self { name: stem.to_owned(), ..Self::default() };
        let front = text
            .strip_prefix("---\n")
            .and_then(|rest| rest.split_once("\n---\n").or_else(|| Some((rest.strip_suffix("\n---")?, ""))))
            .filter(|(head, _)| {
                head.lines()
                    .all(|line| line.trim().is_empty() || line.starts_with([' ', '\t', '#', '-']) || line.contains(':'))
            });
        let Some((head, body)) = front else {
            book.read_steps(text);
            return book;
        };
        for line in head.lines() {
            match line.strip_prefix("name:").map(|name| unquoted(name.trim())) {
                Some(name) if !name.is_empty() => book.name = name,
                Some(_) => {}
                None => book.extra.push(line.to_owned()),
            }
        }
        book.read_steps(body);
        book
    }

    /// Reads the notes and the steps from Markdown without front matter.
    pub fn read_steps(&mut self, text: &str) {
        self.intro.clear();
        self.steps.clear();
        let mut fence: Option<&str> = None;
        for line in text.lines() {
            let start = line.trim_start();
            let mark = ["```", "~~~"].into_iter().find(|mark| start.starts_with(mark));
            // A heading inside a code block belongs to the code.
            let title = if fence.is_none() { heading(line) } else { None };
            match (fence, mark) {
                (None, Some(mark)) => fence = Some(mark),
                (Some(open), Some(mark)) if open == mark => fence = None,
                _ => {}
            }
            if let Some(title) = title {
                let title = if title.is_empty() { format!("Step {}", self.steps.len() + 1) } else { title.to_owned() };
                self.steps.push(Step { title, body: String::new() });
                continue;
            }
            let part = self.steps.last_mut().map_or(&mut self.intro, |step| &mut step.body);
            part.push_str(line);
            part.push('\n');
        }
        for part in std::iter::once(&mut self.intro).chain(self.steps.iter_mut().map(|step| &mut step.body)) {
            *part = part.trim().to_owned();
        }
    }

    /// The notes and the steps as Markdown, for the editor and the file.
    pub fn steps_text(&self) -> String {
        let mut out = String::new();
        if !self.intro.is_empty() {
            let _ = write!(out, "{}\n\n", self.intro);
        }
        for step in &self.steps {
            let _ = write!(out, "## {}\n\n", step.title);
            if !step.body.is_empty() {
                let _ = write!(out, "{}\n\n", step.body);
            }
        }
        out.trim_end().to_owned()
    }

    pub fn write(&self) -> String {
        let mut out = format!("---\nname: {}\n", serde_json::Value::String(self.name.trim().to_owned()));
        for line in &self.extra {
            let _ = writeln!(out, "{line}");
        }
        let _ = write!(out, "---\n\n{}\n", self.steps_text());
        out
    }

    pub fn matches(&self, query: &str) -> bool {
        let text = format!("{}\n{}", self.name, self.steps_text()).to_lowercase();
        query.to_lowercase().split_whitespace().all(|word| text.contains(word))
    }

    /// "Plan, Build, Test".
    pub fn outline(&self) -> String {
        self.steps.iter().map(|step| step.title.as_str()).collect::<Vec<_>>().join(", ")
    }
}

fn heading(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("##")?;
    (rest.is_empty() || rest.starts_with([' ', '\t'])).then(|| rest.trim().trim_end_matches('#').trim_end())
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

/// Every playbook, the project's first, and what could not be read.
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
                problems.push(format!("{file} is too large for a playbook, so it is not listed."));
                continue;
            }
            match load(&path) {
                Ok(Some(text)) => {
                    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    found.push(Entry { place, book: Playbook::parse(&text, &stem), path });
                }
                Ok(None) => {}
                Err(error) => problems.push(format!("Could not read {file}: {error}")),
            }
        }
        found.sort_by_cached_key(|entry: &Entry| entry.book.name.to_lowercase());
        entries.extend(found);
    }
    (entries, problems)
}

/// Saves a playbook. `old` is the file it was read from, which moves when the place changes.
pub fn store(folders: &Folders, place: Place, book: &Playbook, old: Option<&Entry>) -> io::Result<PathBuf> {
    if let Some(old) = old.filter(|old| old.place == place) {
        save(&old.path, &book.write())?;
        return Ok(old.path.clone());
    }
    let path = free(&place.folder(folders), &slug(&book.name));
    save(&path, &book.write())?;
    if let Some(old) = old {
        std::fs::remove_file(&old.path)?;
    }
    Ok(path)
}

fn free(folder: &Path, stem: &str) -> PathBuf {
    let first = folder.join(format!("{stem}.md"));
    if !first.exists() {
        return first;
    }
    (2..).map(|n| folder.join(format!("{stem}-{n}.md"))).find(|path| !path.exists()).unwrap_or(first)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blank {
    pub name: String,
    /// What stands there at first: the default, or the first choice.
    pub default: String,
    pub choices: Vec<String>,
}

pub fn key(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Reads what is between the braces. Templates of other tools, such as `{{ user.name }}`, are left alone.
fn blank(inner: &str) -> Option<Blank> {
    let end = inner.find(['=', '|']).unwrap_or(inner.len());
    let name = inner[..end].split_whitespace().collect::<Vec<_>>().join(" ");
    let plain = name.chars().next().is_some_and(char::is_alphanumeric)
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'));
    if !plain {
        return None;
    }
    if let Some(default) = inner[end..].strip_prefix('=') {
        return Some(Blank { name, default: default.trim().to_owned(), choices: Vec::new() });
    }
    let mut choices: Vec<String> = Vec::new();
    for choice in inner[end..].split('|').map(str::trim).filter(|choice| !choice.is_empty()) {
        if !choices.iter().any(|known| known == choice) {
            choices.push(choice.to_owned());
        }
    }
    Some(Blank { name, default: choices.first().cloned().unwrap_or_default(), choices })
}

/// Calls back for every piece of plain text, and for every blank with how it is written.
fn walk<'a>(text: &'a str, mut each: impl FnMut(&'a str, Option<Blank>)) {
    let (mut from, mut at) = (0, 0);
    while let Some(open) = text[at..].find("{{").map(|open| at + open) {
        let inner = &text[open + 2..];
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
            each(&text[from..open], None);
        }
        each(&text[open..close], Some(blank));
        (from, at) = (close, close);
    }
    if from < text.len() {
        each(&text[from..], None);
    }
}

/// The blanks of all steps in reading order. A name that comes back in a later step is one blank.
pub fn blanks<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<Blank> {
    let mut found: Vec<Blank> = Vec::new();
    for text in texts {
        walk(text, |_, blank| {
            let Some(blank) = blank else { return };
            match found.iter_mut().find(|known| key(&known.name) == key(&blank.name)) {
                None => found.push(blank),
                Some(known) if known.default.is_empty() => {
                    (known.default, known.choices) = (blank.default, blank.choices);
                }
                Some(_) => {}
            }
        });
    }
    found
}

/// One step with its blanks filled in, and the names of those that have nothing yet.
pub fn fill(text: &str, value: impl Fn(&str) -> Option<String>) -> (String, Vec<String>) {
    let (mut out, mut open) = (String::new(), Vec::new());
    walk(text, |raw, blank| {
        let Some(blank) = blank else { return out.push_str(raw) };
        match value(&key(&blank.name)).filter(|value| !value.trim().is_empty()) {
            Some(value) => out.push_str(value.trim()),
            None => {
                out.push_str(raw);
                if !open.contains(&blank.name) {
                    open.push(blank.name);
                }
            }
        }
    });
    (out, open)
}

/// What the app can fill in by itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub branch: Option<String>,
    pub changed: Vec<String>,
    pub project: Option<String>,
    pub answer: Option<String>,
    pub error: Option<String>,
}

impl Facts {
    pub const NAMES: [&'static str; 5] = ["branch", "changed files", "project", "last answer", "last error"];

    pub fn get(&self, name: &str) -> Option<String> {
        let found = match key(name).as_str() {
            "branch" => self.branch.clone(),
            "changed files" => Some(self.changed.iter().map(|file| format!("- {file}")).collect::<Vec<_>>().join("\n")),
            "project" => self.project.clone(),
            "last answer" => self.answer.clone(),
            "last error" => self.error.clone(),
            _ => None,
        };
        found.filter(|text| !text.trim().is_empty())
    }

    /// Takes the newest finished answer and the newest error from a transcript.
    pub fn read(&mut self, messages: &[Message]) {
        let answers = || {
            messages.iter().rev().filter_map(|message| match &message.body {
                MessageBody::Assistant(answer) => Some((message.time.completed.is_some(), answer)),
                _ => None,
            })
        };
        self.answer = answers().filter(|(done, _)| *done).find_map(|(_, answer)| {
            let texts: Vec<&str> = answer
                .content
                .iter()
                .filter_map(|part| match part {
                    Part::Text { text } if !text.trim().is_empty() => Some(text.trim()),
                    _ => None,
                })
                .collect();
            (!texts.is_empty()).then(|| texts.join("\n\n"))
        });
        self.error = answers().find_map(|(_, answer)| {
            if let Some(error) = &answer.error {
                return Some(error.message.trim().to_owned()).filter(|text| !text.is_empty());
            }
            answer.content.iter().rev().find_map(|part| {
                let Part::Tool(tool) = part else { return None };
                match &tool.state {
                    ToolState::Error { error, .. } if !error.message.is_empty() => {
                        Some(format!("{}: {}", tool.name, error.message.trim()))
                    }
                    ToolState::Completed { metadata, .. }
                        if metadata.get("exit").and_then(serde_json::Value::as_f64).is_some_and(|exit| exit != 0.) =>
                    {
                        Some(tool.state.text().trim().to_owned()).filter(|text| !text.is_empty())
                    }
                    _ => None,
                }
            })
        });
    }
}

/// The prompts the server holds until the agent is idle, oldest first.
pub fn waiting(inbox: &[InboxItem]) -> impl Iterator<Item = &InboxItem> {
    inbox.iter().filter(|item| item.kind == "user" && item.delivery == "queue")
}

/// Offered while there is no playbook.
pub fn starters() -> Vec<Playbook> {
    let book = |name: &str, text: &str| {
        let mut book = Playbook { name: name.into(), ..Default::default() };
        book.read_steps(text);
        book
    };
    vec![
        book(
            "Plan, build, test, tidy",
            "For a change that is clear enough to run without you.\n\n\
             ## Plan\n\nI want to {{goal}}. Read what you need and write a short plan: the files to touch, the order, \
             and what could break. Do not change any file yet.\n\n\
             ## Build\n\nCarry out the plan. Keep to it, and tell me where you had to leave it.\n\n\
             ## Test\n\nRun {{test command=the project's tests}}. Add tests for the new behaviour. If something \
             fails, fix the cause and run them again.\n\n\
             ## Tidy\n\nRead your whole change once more. Remove leftovers and repetition, and check the names. Then \
             sum up what changed in at most five lines.",
        ),
        book(
            "Find and fix a bug",
            "One step to understand it before any step that changes code.\n\n\
             ## Reproduce\n\nThis goes wrong: {{what happens}}. Write a test or a short script that shows it. Do not \
             fix it yet.\n\n\
             ## Find the cause\n\nFind out why it happens and tell me in a few sentences, with the file and line.\n\n\
             ## Fix\n\nMake the smallest change that removes the cause. Your test must pass now.\n\n\
             ## Look around\n\nCheck whether the same mistake is anywhere else in {{project}}. List the places. Do \
             not change them.",
        ),
        book(
            "Get ready to merge",
            "Run this when the work on a branch is done.\n\n\
             ## Review\n\nReview everything on this branch as a {{strictness|careful|very strict}} colleague would. \
             List what you find, the most serious first.\n\n\
             ## Repair\n\nFix the findings that are real problems. Say why you leave the others.\n\n\
             ## Check\n\nRun the tests, the type check and the linter. Fix what fails.\n\n\
             ## Describe\n\nWrite the text of the pull request: what changed, why, and how to try it. Do not open it.",
        ),
    ]
}
