//! What commands printed in a session, and the lines of it that matter.

use serde_json::Value;

use super::Span;
use crate::model::{Message, MessageBody, Millis, Part, ToolKind, ToolState};

/// Outputs kept in the list. Older ones are rarely what a prompt is about.
const RECENT: usize = 60;

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub id: String,
    pub command: String,
    pub text: String,
    pub failed: bool,
    pub at: Millis,
}

/// Finished commands of a transcript, newest first.
pub fn outputs(messages: &[Message]) -> Vec<Output> {
    let mut found = Vec::new();
    for message in messages.iter().rev() {
        match &message.body {
            MessageBody::Shell { command, exit, output: Some(output), .. } if !output.output.trim().is_empty() => {
                found.push(Output {
                    id: message.id.to_string(),
                    command: command.clone(),
                    text: output.output.clone(),
                    failed: exit.is_some_and(|exit| exit != 0.0),
                    at: message.time.created,
                });
            }
            MessageBody::Assistant(assistant) => {
                for part in assistant.content.iter().rev() {
                    let Part::Tool(tool) = part else { continue };
                    let shell = matches!(ToolKind::of(&tool.name), ToolKind::Shell | ToolKind::Verify);
                    if !shell || tool.state.is_live() {
                        continue;
                    }
                    let mut text = tool.state.text();
                    let mut failed = code(tool.state.metadata()).is_some_and(|code| code != 0.0);
                    if let ToolState::Error { error, .. } = &tool.state {
                        failed = true;
                        if text.trim().is_empty() {
                            text.clone_from(&error.message);
                        }
                    }
                    if text.trim().is_empty() {
                        continue;
                    }
                    let command = tool.state.input().and_then(|input| input.get("command")).and_then(Value::as_str);
                    found.push(Output {
                        id: tool.id.clone(),
                        command: command.unwrap_or(&tool.name).to_owned(),
                        text,
                        failed,
                        at: tool.time.completed.unwrap_or(tool.time.created),
                    });
                }
            }
            _ => {}
        }
        if found.len() >= RECENT {
            break;
        }
    }
    found.truncate(RECENT);
    found
}

fn code(metadata: Option<&Value>) -> Option<f64> {
    let metadata = metadata?;
    ["exitCode", "exit", "code"].into_iter().find_map(|key| metadata.get(key)?.as_f64())
}

/// Files the session's tools named, newest first, relative to the project.
pub fn touched(messages: &[Message], directory: &str, limit: usize) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for message in messages.iter().rev() {
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        for part in assistant.content.iter().rev() {
            let Part::Tool(tool) = part else { continue };
            if !matches!(ToolKind::of(&tool.name), ToolKind::Read | ToolKind::Edit) {
                continue;
            }
            let Some(input) = tool.state.input() else { continue };
            let path = ["path", "filePath", "file_path", "file"].into_iter().find_map(|key| input.get(key)?.as_str());
            let Some(path) = path.and_then(|path| relative(path, directory)) else { continue };
            if !found.contains(&path) {
                found.push(path);
            }
            if found.len() >= limit {
                return found;
            }
        }
    }
    found
}

/// A path inside the project without the project's folder. `None` for one outside it.
fn relative(path: &str, directory: &str) -> Option<String> {
    let (path, directory) = (path.replace('\\', "/"), directory.replace('\\', "/"));
    let directory = directory.trim_end_matches('/');
    let absolute = path.starts_with('/') || path.as_bytes().get(1) == Some(&b':');
    if !absolute {
        return (!path.is_empty() && !path.ends_with('/')).then_some(path);
    }
    let head = path.get(..directory.len())?;
    let rest = path.get(directory.len()..)?.strip_prefix('/')?;
    let same = head == directory || (path.as_bytes().get(1) == Some(&b':') && head.eq_ignore_ascii_case(directory));
    (same && !directory.is_empty() && !rest.is_empty()).then(|| rest.to_owned())
}

/// Output as a person saw it: no colour codes, and only the last state of a line that redrew itself.
pub fn clean(text: &str) -> Vec<String> {
    text.lines()
        .map(|line| {
            let line = line.trim_end_matches('\r');
            let line = plain(line.rsplit('\r').next().unwrap_or(line));
            line.trim_end().to_owned()
        })
        .collect()
}

fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            if c == '\t' || !c.is_control() {
                out.push(c);
            }
            continue;
        }
        match chars.next() {
            Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
            Some(']') => while chars.next().is_some_and(|c| c != '\u{7}' && c != '\\') {},
            _ => {}
        }
    }
    out
}

const BAD: [&str; 14] = [
    "error",
    "failed",
    "failure",
    "fail",
    "failing",
    "panic",
    "panicked",
    "exception",
    "fatal",
    "traceback",
    "denied",
    "segfault",
    "aborted",
    "undefined",
];

/// A word that means trouble, unless the line says there was none of it.
fn is_error(line: &str) -> bool {
    if line.contains(['✗', '✘', '✖', '×']) {
        return true;
    }
    let mut before = String::new();
    for word in line.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()) {
        let word = word.to_lowercase();
        let stem = word.strip_suffix('s').unwrap_or(&word);
        let bad = BAD.contains(&word.as_str())
            || BAD.contains(&stem)
            || (stem.len() > 5 && (stem.ends_with("error") || stem.ends_with("exception")));
        if bad && !matches!(before.as_str(), "0" | "no" | "without" | "zero") {
            return true;
        }
        before = word;
    }
    false
}

/// The lines with errors and what is around them. Blocks that touch are one.
pub fn error_lines(lines: &[String], around: usize) -> Vec<Span> {
    let mut found: Vec<Span> = Vec::new();
    for (ix, _) in lines.iter().enumerate().filter(|(_, line)| is_error(line)) {
        let span = Span { first: (ix + 1).saturating_sub(around).max(1), last: (ix + 1 + around).min(lines.len()) };
        match found.last_mut() {
            Some(last) if span.first <= last.last + 1 => last.last = span.last,
            _ => found.push(span),
        }
    }
    found
}

/// The lines of some spans, with a note where others were left out.
pub fn gather(lines: &[String], spans: &[Span]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut next = 1;
    let gap = |out: &mut Vec<String>, count: usize| {
        if count > 0 {
            let noun = if count == 1 { "line" } else { "lines" };
            out.push(format!("[{count} {noun} left out]"));
        }
    };
    for span in spans {
        gap(&mut out, span.first.saturating_sub(next));
        out.extend_from_slice(span.of(lines));
        next = span.last + 1;
    }
    gap(&mut out, (lines.len() + 1).saturating_sub(next));
    out.join("\n")
}
