//! A brief: the parts of a clear prompt, kept apart until they become one text.

mod read;

use super::{Size, grouped};
use crate::model::{Message, MessageBody, Part, ToolKind, ToolState};

pub use read::{is_command, read};

/// The parts of a brief, in the order the agent reads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Goal,
    Why,
    Where,
    Keep,
    Limits,
    Ask,
    Checks,
}

impl Section {
    pub const ALL: [Self; 7] = [Self::Goal, Self::Why, Self::Where, Self::Keep, Self::Limits, Self::Ask, Self::Checks];

    pub fn title(self) -> &'static str {
        match self {
            Self::Goal => "Goal",
            Self::Why => "Why it matters",
            Self::Where => "Where to work",
            Self::Keep => "What must not change",
            Self::Limits => "Limits",
            Self::Ask => "When to stop and ask",
            Self::Checks => "How to check it is done",
        }
    }

    /// The line above a list, so the agent knows what to do with it.
    pub fn lead(self) -> Option<&'static str> {
        match self {
            Self::Goal | Self::Why => None,
            Self::Where => Some("Start in these places:"),
            Self::Keep => Some("Leave these as they are:"),
            Self::Limits => Some("Stay within these limits:"),
            Self::Ask => Some("Stop and ask me first in these cases:"),
            Self::Checks => Some("Before you say it is done, go through each of these and tell me the result:"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Goal => "the goal",
            Self::Why => "why it matters",
            Self::Where => "where to work",
            Self::Keep => "what must not change",
            Self::Limits => "limits",
            Self::Ask => "when to stop and ask",
            Self::Checks => "how to check it",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Check {
    /// A command to run. Otherwise something to look at.
    pub run: bool,
    pub text: String,
    pub met: bool,
    /// What the user saw instead, for the follow-up.
    pub saw: String,
}

impl Check {
    pub fn run(command: impl Into<String>) -> Self {
        Self { run: true, text: command.into(), ..Self::default() }
    }

    pub fn look(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    fn instruction(&self) -> String {
        let text = line(&self.text);
        if self.run { format!("Run {}. It has to pass.", code(&text)) } else { text }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Brief {
    pub goal: String,
    pub why: String,
    pub places: Vec<String>,
    pub keep: Vec<String>,
    pub limits: Vec<String>,
    pub ask: Vec<String>,
    pub checks: Vec<Check>,
}

impl Brief {
    /// The lines of a plain list. Text and checks have shapes of their own.
    pub fn list(&self, section: Section) -> &[String] {
        match section {
            Section::Where => &self.places,
            Section::Keep => &self.keep,
            Section::Limits => &self.limits,
            Section::Ask => &self.ask,
            Section::Goal | Section::Why | Section::Checks => &[],
        }
    }

    pub fn list_mut(&mut self, section: Section) -> Option<&mut Vec<String>> {
        match section {
            Section::Where => Some(&mut self.places),
            Section::Keep => Some(&mut self.keep),
            Section::Limits => Some(&mut self.limits),
            Section::Ask => Some(&mut self.ask),
            Section::Goal | Section::Why | Section::Checks => None,
        }
    }

    /// How many entries a part has. A text counts as one.
    pub fn count(&self, section: Section) -> usize {
        match section {
            Section::Goal => usize::from(!self.goal.trim().is_empty()),
            Section::Why => usize::from(!self.why.trim().is_empty()),
            Section::Checks => self.checks.iter().filter(|check| !check.text.trim().is_empty()).count(),
            list => self.list(list).iter().filter(|item| !item.trim().is_empty()).count(),
        }
    }

    pub fn is_empty(&self) -> bool {
        Section::ALL.into_iter().all(|section| self.count(section) == 0)
    }

    /// Which parts are filled, in words. Why it matters is optional, so it is never missed.
    pub fn summary(&self) -> String {
        let (filled, open): (Vec<_>, Vec<_>) = Section::ALL.into_iter().partition(|section| self.count(*section) > 0);
        let open: Vec<_> = open.into_iter().filter(|section| *section != Section::Why).collect();
        if filled.is_empty() {
            return "Nothing filled in yet. The goal alone is enough to start.".into();
        }
        let missing = sentence(&open);
        if self.count(Section::Goal) == 0 {
            return format!("Nothing yet on {missing}.");
        }
        match (filled.len(), open.is_empty()) {
            (_, true) => "Every part is filled in.".into(),
            (1, _) => "Only the goal is filled in. That is enough for a small job.".into(),
            _ => format!("Nothing yet on {missing}. Leave out what does not matter here."),
        }
    }

    /// The finished prompt: the goal first, the checks last, empty parts left out.
    pub fn prompt(&self) -> String {
        let goal = text(&self.goal);
        if Section::ALL.into_iter().all(|section| section == Section::Goal || self.count(section) == 0) {
            return goal;
        }
        let mut parts = Vec::with_capacity(Section::ALL.len());
        for section in Section::ALL {
            if self.count(section) == 0 {
                continue;
            }
            let body = match section {
                Section::Goal => goal.clone(),
                Section::Why => text(&self.why),
                Section::Checks => {
                    let checks = self.checks.iter().filter(|check| !check.text.trim().is_empty());
                    numbered(checks.map(Check::instruction))
                }
                list => self
                    .list(list)
                    .iter()
                    .map(|item| line(item))
                    .filter(|item| !item.is_empty())
                    .map(|item| if is_path(&item) { format!("- {}", code(&item)) } else { format!("- {item}") })
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            let lead = section.lead().map(|lead| format!("{lead}\n")).unwrap_or_default();
            parts.push(format!("## {}\n{lead}{body}", section.title()));
        }
        parts.join("\n\n")
    }

    /// Asks only for the checks that are not met. `None` when all of them are.
    pub fn follow_up(&self) -> Option<String> {
        let open: Vec<_> = self.checks.iter().filter(|check| !check.met && !check.text.trim().is_empty()).collect();
        if open.is_empty() {
            return None;
        }
        let (first, last) = if open.len() == 1 {
            ("This check is not met yet:", "Then do this check again and tell me the result.")
        } else {
            ("These checks are not met yet:", "Then go through these checks again and tell me the result of each.")
        };
        let list = numbered(open.into_iter().map(|check| {
            let saw = line(&check.saw);
            let saw = saw.trim_end_matches('.');
            let instruction = check.instruction();
            match (saw.is_empty(), instruction.ends_with(['.', '!', '?', ':'])) {
                (true, _) => instruction,
                (_, true) => format!("{instruction} What I saw: {saw}."),
                _ => format!("{instruction}. What I saw: {saw}."),
            }
        }));
        Some(format!("{first}\n{list}\n\nFix what is missing and keep what already works. {last}"))
    }

    /// The form as a plain file, with everything the prompt leaves out.
    pub fn to_file(&self) -> String {
        let mut out = String::new();
        for section in Section::ALL {
            if self.count(section) == 0 {
                continue;
            }
            out.push_str(&format!("## {}\n\n", section.title()));
            match section {
                Section::Goal => out.push_str(&guarded(&self.goal)),
                Section::Why => out.push_str(&guarded(&self.why)),
                Section::Checks => {
                    for check in self.checks.iter().filter(|check| !check.text.trim().is_empty()) {
                        let (mark, kind) = (if check.met { 'x' } else { ' ' }, if check.run { "Run" } else { "Look" });
                        out.push_str(&format!("- [{mark}] {kind}: {}\n", line(&check.text)));
                        if !check.saw.trim().is_empty() {
                            out.push_str(&format!("  Saw: {}\n", line(&check.saw)));
                        }
                    }
                }
                list => {
                    for item in self.list(list).iter().map(|item| line(item)).filter(|item| !item.is_empty()) {
                        out.push_str(&format!("- {item}\n"));
                    }
                }
            }
            out.push('\n');
        }
        out
    }

    /// Reads what [`Self::to_file`] wrote. Lines it does not know are left out.
    pub fn from_file(file: &str) -> Self {
        let mut brief = Self::default();
        let mut at = None;
        for raw in file.lines() {
            if let Some(title) = raw.strip_prefix("## ")
                && let Some(section) = Section::ALL.into_iter().find(|section| section.title() == title.trim())
            {
                at = Some(section);
                continue;
            }
            match at {
                None => {}
                Some(Section::Goal) => push_line(&mut brief.goal, raw.strip_prefix('\\').unwrap_or(raw)),
                Some(Section::Why) => push_line(&mut brief.why, raw.strip_prefix('\\').unwrap_or(raw)),
                Some(Section::Checks) => {
                    if let Some(saw) = raw.trim_start().strip_prefix("Saw: ")
                        && let Some(check) = brief.checks.last_mut()
                    {
                        check.saw = saw.trim().to_owned();
                    } else if let Some(item) = raw.strip_prefix("- ") {
                        let met = item.starts_with("[x] ");
                        let item = item.strip_prefix("[x] ").or_else(|| item.strip_prefix("[ ] ")).unwrap_or(item);
                        let run = item.starts_with("Run: ");
                        let text = item.strip_prefix("Run: ").or_else(|| item.strip_prefix("Look: ")).unwrap_or(item);
                        brief.checks.push(Check { run, met, text: text.trim().to_owned(), saw: String::new() });
                    }
                }
                Some(section) => {
                    if let Some(item) = raw.strip_prefix("- ")
                        && let Some(list) = brief.list_mut(section)
                    {
                        list.push(item.trim().to_owned());
                    }
                }
            }
        }
        brief.goal = text(&brief.goal);
        brief.why = text(&brief.why);
        brief
    }
}

/// "840 characters, about 210 tokens, 4 checks".
pub fn size_label(prompt: &str, checks: usize) -> String {
    let size = Size::of(prompt).label();
    match checks {
        0 => size,
        1 => format!("{size}, 1 check"),
        many => format!("{size}, {} checks", grouped(many)),
    }
}

/// How a command that is a check went, as far as the loaded messages show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ran {
    /// What the agent typed, which may hold more than the check.
    pub command: String,
    pub end: End,
    /// A file was edited after it, so the result may no longer hold.
    pub stale: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Running,
    Passed,
    Failed,
    /// It ended, but the exit code is not known.
    Unknown,
}

/// Finds the last time the agent ran this command.
pub fn last_run(messages: &[Message], command: &str) -> Option<Ran> {
    let wanted = line(command);
    if wanted.is_empty() {
        return None;
    }
    let mut stale = false;
    for message in messages.iter().rev() {
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        for part in assistant.content.iter().rev() {
            let Part::Tool(tool) = part else { continue };
            if ToolKind::of(&tool.name) == ToolKind::Edit {
                stale = true;
                continue;
            }
            let Some(typed) = tool.state.input().and_then(|input| input.get("command")?.as_str()) else { continue };
            let typed = line(typed);
            if !holds(&typed, &wanted) {
                continue;
            }
            let exit = tool
                .state
                .metadata()
                .and_then(|data| data.get("exit").or_else(|| data.get("exitCode")).and_then(serde_json::Value::as_f64));
            let end = match (&tool.state, exit) {
                (ToolState::Streaming { .. } | ToolState::Running { .. }, _) => End::Running,
                (ToolState::Error { .. }, _) => End::Failed,
                (_, Some(0.0)) => End::Passed,
                (_, Some(_)) => End::Failed,
                (_, None) => End::Unknown,
            };
            return Some(Ran { command: typed, end, stale });
        }
    }
    None
}

/// Whether `typed` holds `wanted` as whole words.
fn holds(typed: &str, wanted: &str) -> bool {
    typed.match_indices(wanted).any(|(at, _)| {
        let before = typed[..at].chars().next_back();
        let after = typed[at + wanted.len()..].chars().next();
        let edge = |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '/' | '.')));
        edge(before) && edge(after)
    })
}

/// One path and nothing else, so it can be marked as one.
pub fn is_path(item: &str) -> bool {
    if item.is_empty() || item.contains(char::is_whitespace) || item.contains("://") || item.contains('`') {
        return false;
    }
    let extension = item.rsplit_once('.').is_some_and(|(name, extension)| {
        !name.is_empty() && !extension.is_empty() && extension.chars().all(char::is_alphanumeric)
    });
    extension || item.contains(['/', '\\'])
}

/// Text that comes from an input or a file, on one line.
fn line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Text of more than one line, without the blank lines around it.
fn text(text: &str) -> String {
    let lines: Vec<_> = text.lines().map(str::trim_end).collect();
    let first = lines.iter().position(|line| !line.is_empty()).unwrap_or(lines.len());
    let last = lines.iter().rposition(|line| !line.is_empty()).map_or(first, |last| last + 1);
    lines[first..last].join("\n")
}

fn push_line(text: &mut String, line: &str) {
    text.push_str(line);
    text.push('\n');
}

/// Keeps a line of the user's own from being read as a heading of the file.
fn guarded(written: &str) -> String {
    let mut out = String::new();
    for line in text(written).lines() {
        if line.starts_with(['#', '\\']) {
            out.push('\\');
        }
        push_line(&mut out, line);
    }
    out
}

fn numbered(items: impl Iterator<Item = String>) -> String {
    items.enumerate().map(|(ix, item)| format!("{}. {item}", ix + 1)).collect::<Vec<_>>().join("\n")
}

/// A code span that holds text with backticks of its own, too.
fn code(text: &str) -> String {
    if text.contains('`') { format!("`` {text} ``") } else { format!("`{text}`") }
}

fn sentence(sections: &[Section]) -> String {
    match sections {
        [] => String::new(),
        [one] => one.name().into(),
        [first @ .., last] => {
            let first: Vec<_> = first.iter().map(|section| section.name()).collect();
            format!("{} or {}", first.join(", "), last.name())
        }
    }
}
