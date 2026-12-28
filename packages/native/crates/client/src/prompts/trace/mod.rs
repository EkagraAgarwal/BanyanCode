//! Turns an error into a prompt that says what went wrong, where, and with which code.

use std::fmt::Write as _;

use serde_json::Value;

use crate::model::{Message, MessageBody, Millis, Part, ToolKind, ToolState};

mod place;
mod read;
mod sample;

pub use place::{Place, file_name, inside, is_library, matching, whole, within};
pub use read::read;
pub use sample::{EXAMPLE, sample_text};

/// Minified files have lines that would fill a prompt.
const LONGEST_LINE: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub place: Place,
    pub name: Option<String>,
    /// Installed software, not the project's own code.
    pub library: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Problem {
    pub message: String,
    /// More lines of the message, such as what was expected and received.
    pub detail: Vec<String>,
    /// The test that failed.
    pub test: Option<String>,
    /// Innermost first.
    pub frames: Vec<Frame>,
    /// How often the same error is in the text.
    pub times: usize,
}

impl Problem {
    pub fn text(&self) -> String {
        let mut text = self.message.clone();
        for line in &self.detail {
            text.push('\n');
            text.push_str(line);
        }
        text
    }

    pub fn own(&self) -> impl Iterator<Item = &Frame> {
        self.frames.iter().filter(|frame| !frame.library)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub problems: Vec<Problem>,
    /// The command, when the text shows it.
    pub command: Option<String>,
    /// Only the end of a very long text was read.
    pub cut: bool,
    pub warnings_only: bool,
}

/// Puts errors with the same message together. Their places are kept, each once.
fn grouped(problems: Vec<Problem>) -> Vec<Problem> {
    let mut kept: Vec<Problem> = Vec::new();
    for problem in problems {
        // Two stacks that differ are two ways to get there, unless they start at the same place.
        let same = kept.iter_mut().find(|old| {
            old.message == problem.message
                && old.detail == problem.detail
                && ((old.frames.len() <= old.times && problem.frames.len() <= 1)
                    || old.own().next().map(|frame| &frame.place) == problem.own().next().map(|frame| &frame.place))
        });
        let Some(same) = same else {
            kept.push(problem);
            continue;
        };
        same.times += 1;
        same.test = same.test.take().or(problem.test);
        for frame in problem.frames {
            if !same.frames.iter().any(|old| old.place == frame.place) {
                same.frames.push(frame);
            }
        }
    }
    kept
}

/// A command that ended badly, with what it printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed {
    pub command: Option<String>,
    pub output: String,
}

/// The last command in a session, up to a moment, that failed.
pub fn last_failed(messages: &[Message], until: Millis) -> Option<Failed> {
    messages.iter().rev().filter(|message| message.time.created <= until).find_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => assistant.content.iter().rev().find_map(|part| {
            let Part::Tool(tool) = part else { return None };
            let runs = matches!(ToolKind::of(&tool.name), ToolKind::Shell | ToolKind::Verify);
            (runs && tool.time.created <= until).then(|| failure(&tool.state))?
        }),
        MessageBody::Shell { command, exit: Some(exit), output, .. } if *exit != 0.0 => Some(Failed {
            command: Some(command.clone()).filter(|command| !command.is_empty()),
            output: output.as_ref().map(|output| output.output.clone()).unwrap_or_default(),
        }),
        _ => None,
    })
}

fn failure(state: &ToolState) -> Option<Failed> {
    let exit = state.metadata().and_then(|metadata| metadata.get("exit").or_else(|| metadata.get("exitCode")));
    let failed = exit.and_then(Value::as_f64).is_some_and(|code| code != 0.0);
    let said = match state {
        ToolState::Error { error, .. } => Some(error.message.as_str()),
        ToolState::Completed { .. } if failed => None,
        _ => return None,
    };
    let command = state.input().and_then(|input| input.get("command")).and_then(Value::as_str).map(str::to_owned);
    let mut output = state.text();
    if output.trim().is_empty() {
        output = said.unwrap_or_default().to_owned();
    }
    (command.is_some() || !output.trim().is_empty()).then_some(Failed { command, output })
}

/// A few lines of a file around the one that matters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    /// The number of the first line shown.
    pub first: u32,
    pub text: String,
}

/// The lines around `line`, numbered, with a mark on the line itself. A line past the end is no excerpt.
pub fn excerpt(text: &str, line: u32, around: u32) -> Option<Excerpt> {
    let first = line.checked_sub(around).unwrap_or(1).max(1);
    let last = line.saturating_add(around);
    let lines: Vec<(u32, &str)> =
        (1..).zip(text.lines()).skip(first as usize - 1).take((last - first) as usize + 1).collect();
    if line == 0 || !lines.iter().any(|(number, _)| *number == line) {
        return None;
    }
    let width = lines.last().map_or(1, |(number, _)| number.to_string().len());
    let common = lines
        .iter()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(_, line)| line.len() - line.trim_start_matches(' ').len())
        .min()
        .unwrap_or(0);
    let mut out = String::new();
    for (number, content) in lines {
        let mark = if number == line { '>' } else { ' ' };
        let content = content.get(common..).unwrap_or_default().trim_end();
        let content = match content.char_indices().nth(LONGEST_LINE) {
            Some((end, _)) => format!("{}…", &content[..end]),
            None => content.to_owned(),
        };
        out.push_str(format!("{mark} {number:>width$} | {content}").trim_end());
        out.push('\n');
    }
    out.pop();
    Some(Excerpt { first, text: out })
}

/// One place that goes into the prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    pub label: String,
    pub name: Option<String>,
    pub code: Option<String>,
}

/// One error that goes into the prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    pub text: String,
    pub test: Option<String>,
    pub times: usize,
    pub spots: Vec<Spot>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Around {
    pub did: String,
    pub expected: String,
    pub command: String,
    /// Everything that was pasted, when the user wants it in.
    pub whole: Option<String>,
}

/// A fence longer than any in the text, so the text cannot end it.
fn fenced(text: &str, language: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}{language}\n{}\n{fence}", text.trim_matches('\n'))
}

fn language(path: &str) -> &str {
    let name = path.split(':').next().unwrap_or(path);
    match file_name(name).rsplit_once('.') {
        Some((_, extension)) if extension.chars().all(|c| c.is_ascii_alphanumeric()) => extension,
        _ => "",
    }
}

fn inline(command: &str) -> String {
    if command.contains('`') { command.to_owned() } else { format!("`{command}`") }
}

pub fn prompt(told: &[Told], around: &Around) -> String {
    if told.is_empty() {
        return String::new();
    }
    let command = around.command.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut parts = Vec::new();
    let (did, expected) = (around.did.trim(), around.expected.trim());
    let count = if told.len() == 1 { "an error".to_owned() } else { format!("{} errors", told.len()) };
    parts.push(match command.is_empty() {
        true => format!("I get {count}."),
        false => format!("{} gives {count}.", inline(&command)),
    });
    if !did.is_empty() {
        parts.push(format!("What I did: {did}"));
    }
    if !expected.is_empty() {
        parts.push(format!("What I expected: {expected}"));
    }
    let mut shown: Vec<&str> = Vec::new();
    for (ix, problem) in told.iter().enumerate() {
        let mut head = if told.len() == 1 { "The error".to_owned() } else { format!("Error {}", ix + 1) };
        if problem.times > 1 {
            let _ = write!(head, ", {} times", problem.times);
        }
        if let Some(test) = &problem.test {
            let _ = write!(head, ", in the test \"{test}\"");
        }
        parts.push(format!("{head}:\n\n{}", fenced(&problem.text, "")));
        let bare: Vec<&Spot> = problem.spots.iter().filter(|spot| spot.code.is_none()).collect();
        let order = if problem.spots.len() > 1 && problem.times == 1 { ", innermost first" } else { "" };
        if bare.len() == problem.spots.len() {
            if !bare.is_empty() {
                let lines: Vec<String> = bare.iter().map(|spot| format!("- {}", titled(spot))).collect();
                parts.push(format!("Where{order}:\n{}", lines.join("\n")));
            }
            continue;
        }
        parts.push(format!("Where{order}:"));
        for spot in &problem.spots {
            parts.push(match &spot.code {
                Some(_) if shown.contains(&spot.label.as_str()) => format!("{} (shown above)", titled(spot)),
                Some(code) => format!("{}\n{}", titled(spot), fenced(code, language(&spot.label))),
                None => titled(spot),
            });
            shown.push(&spot.label);
        }
    }
    if let Some(whole) = around.whole.as_deref().map(str::trim).filter(|whole| !whole.is_empty()) {
        parts.push(format!("The whole output:\n\n{}", fenced(whole, "")));
    }
    let them = if told.len() == 1 { "it" } else { "them" };
    parts.push(match command.is_empty() {
        true => format!("Find the cause before you change anything, then fix {them} and check that it works."),
        false => {
            format!("Find the cause before you change anything, then fix {them} and run {} again.", inline(&command))
        }
    });
    parts.join("\n\n")
}

fn titled(spot: &Spot) -> String {
    match &spot.name {
        Some(name) => format!("{} in `{name}`", spot.label),
        None => spot.label.clone(),
    }
}
