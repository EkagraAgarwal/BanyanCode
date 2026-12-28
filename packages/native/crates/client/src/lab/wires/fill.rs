//! Fills the slots of a wire's message from what the store knows.

use serde_json::Value;

use super::{News, What, join, matches_path, name};
use crate::model::*;
use crate::store::Store;

/// Each slot with what it stands for.
pub const SLOTS: [(&str, &str); 7] = [
    ("{name}", "Who it is about"),
    ("{summary}", "The last thing it wrote, shortened"),
    ("{files}", "Files it changed since the wire was made"),
    ("{diff:*}", "Its changes to files that match, trimmed"),
    ("{check}", "The command that passed"),
    ("{error}", "What went wrong"),
    ("{question}", "What it is waiting for"),
];

const SUMMARY: usize = 700;
const DIFF_LINES: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub patch: Vec<String>,
}

/// About how many tokens a text takes. Four characters each is close for English and code.
pub fn tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// Slots in a message that nothing can fill, so the user sees a typing mistake before it is sent.
pub fn unknown_slots(message: &str) -> Vec<String> {
    let mut unknown = Vec::new();
    walk(message, |slot| {
        let known = slot.starts_with("diff:") || SLOTS.iter().any(|(name, _)| name[1..name.len() - 1] == *slot);
        if !known {
            unknown.push(format!("{{{slot}}}"));
        }
        None
    });
    unknown
}

/// Replaces `{slot}` where `with` has a text for it. Everything else stays as typed.
fn walk(message: &str, mut with: impl FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let slot = rest[1..].find('}').map(|end| &rest[1..end + 1]);
        let slot =
            slot.filter(|slot| !slot.is_empty() && !slot.contains(['{', '\n', ' ']) || slot.starts_with("diff:"));
        let Some(slot) = slot else {
            out.push('{');
            rest = &rest[1..];
            continue;
        };
        out.push_str(&with(slot).unwrap_or_else(|| format!("{{{slot}}}")));
        rest = &rest[slot.len() + 2..];
    }
    out.push_str(rest);
    out
}

pub fn fill(message: &str, store: &Store, actors: &[Id], since: Millis, news: Option<&News>) -> String {
    let each = |of: &dyn Fn(&Id) -> String| match actors {
        [one] => of(one),
        many => many.iter().map(|id| format!("{}:\n{}", name(store, id), of(id))).collect::<Vec<_>>().join("\n\n"),
    };
    walk(message, |slot| match slot {
        "name" => Some(join(&actors.iter().map(|id| name(store, id)).collect::<Vec<_>>())),
        "summary" => Some(each(&|id| match news.map(|news| &news.what) {
            Some(What::Said(text)) => shorten(text),
            _ => summary(store, id),
        })),
        "files" => Some(each(&|id| files(&edits(store, id, since)))),
        "error" => Some(each(&|id| error(store, id))),
        "question" => Some(each(&|id| question(store, id))),
        "check" => Some(match news.map(|news| &news.what) {
            Some(What::Passed(command)) => command.clone(),
            _ => "the check that passes".into(),
        }),
        _ => {
            let pattern = slot.strip_prefix("diff:")?;
            Some(each(&|id| diff(&edits(store, id, since), pattern)))
        }
    })
}

fn summary(store: &Store, id: &Id) -> String {
    let messages = store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
    let last = messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => Some(text_of(assistant)).filter(|text| !text.is_empty()),
        _ => None,
    });
    last.map_or_else(|| "It has not written anything yet.".into(), |text| shorten(&text))
}

pub(super) fn text_of(assistant: &Assistant) -> String {
    let texts = assistant.content.iter().filter_map(|part| match part {
        Part::Text { text } => Some(text.trim()).filter(|text| !text.is_empty()),
        _ => None,
    });
    texts.collect::<Vec<_>>().join("\n\n")
}

/// Keeps whole sentences up to the limit.
fn shorten(text: &str) -> String {
    let text = text.trim();
    let Some((limit, _)) = text.char_indices().nth(SUMMARY) else { return text.to_owned() };
    let head = &text[..limit];
    let end = [". ", ".\n", "\n\n"].iter().filter_map(|stop| head.rfind(stop)).max().map(|ix| ix + 1);
    let end = end.filter(|end| *end > SUMMARY / 3).or_else(|| head.rfind(' ')).unwrap_or(limit);
    format!("{} (shortened)", head[..end].trim_end())
}

fn error(store: &Store, id: &Id) -> String {
    let messages = store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
    let found = messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::Idle { error: Some(error), .. } => Some(error.message.clone()),
        MessageBody::Assistant(assistant) => {
            assistant.error.as_ref().map(|error| error.message.clone()).or_else(|| {
                assistant.content.iter().rev().find_map(|part| match part {
                    Part::Tool(ToolPart { state: ToolState::Error { error, .. }, .. }) => Some(error.message.clone()),
                    _ => None,
                })
            })
        }
        _ => None,
    });
    found.filter(|text| !text.is_empty()).map_or_else(|| "It has no error.".into(), |text| shorten(&text))
}

fn question(store: &Store, id: &Id) -> String {
    if let Some(form) = store.forms.iter().rev().find(|form| form.session == *id) {
        let fields = form.fields.iter().filter(|field| !field.hidden).map(|field| {
            let options: Vec<&str> = field.options.iter().map(|option| option.label.as_str()).collect();
            let title = field.title.as_deref().unwrap_or(&field.key);
            if options.is_empty() { format!("- {title}") } else { format!("- {title} ({})", options.join(", ")) }
        });
        return std::iter::once(form.title.clone()).chain(fields).collect::<Vec<_>>().join("\n");
    }
    let Some(ask) = store.permissions.iter().rev().find(|ask| ask.session == *id) else {
        return "It is not waiting for anything.".into();
    };
    let command = ask.metadata.get("command").and_then(Value::as_str);
    let what = command.map_or_else(|| ask.resources.join(", "), str::to_owned);
    let message = ask.message.clone().unwrap_or_else(|| format!("May it use {}?", ask.action));
    if what.is_empty() { message } else { format!("{message}\n{what}") }
}

fn files(edits: &[Edit]) -> String {
    if edits.is_empty() {
        return "- none yet".into();
    }
    let lines = edits.iter().map(|edit| format!("- {} (+{} -{})", edit.path, edit.added, edit.removed));
    lines.collect::<Vec<_>>().join("\n")
}

fn diff(edits: &[Edit], pattern: &str) -> String {
    let found: Vec<&Edit> = edits.iter().filter(|edit| matches_path(pattern, &edit.path)).collect();
    if found.is_empty() {
        return format!("No changes to {pattern} yet.");
    }
    let mut out = Vec::new();
    for edit in found {
        out.push(edit.path.clone());
        out.extend(edit.patch.iter().take(DIFF_LINES).cloned());
        if edit.patch.len() > DIFF_LINES {
            out.push(format!("({} more lines)", edit.patch.len() - DIFF_LINES));
        }
    }
    out.join("\n")
}

/// What a session changed after `since`, one entry a file, in the order it first touched them.
pub fn edits(store: &Store, id: &Id, since: Millis) -> Vec<Edit> {
    let messages = store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
    let mut files: Vec<Edit> = Vec::new();
    let done = messages.iter().flat_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => assistant.content.as_slice(),
        _ => &[],
    });
    for part in done {
        let Part::Tool(tool) = part else { continue };
        let fresh = tool.time.completed.is_some_and(|at| at >= since);
        if !fresh || ToolKind::of(&tool.name) != ToolKind::Edit || !matches!(tool.state, ToolState::Completed { .. }) {
            continue;
        }
        for edit in edits_of(tool) {
            match files.iter_mut().find(|known| known.path == edit.path) {
                Some(known) => {
                    known.added += edit.added;
                    known.removed += edit.removed;
                    known.patch.extend(edit.patch);
                }
                None => files.push(edit),
            }
        }
    }
    files
}

pub(super) fn edits_of(tool: &ToolPart) -> Vec<Edit> {
    let Some(input) = tool.state.input() else { return Vec::new() };
    let text = |keys: &[&str]| keys.iter().find_map(|key| input.get(key)?.as_str());
    if let Some(patch) = text(&["patchText", "patch", "input"]).filter(|patch| patch.contains("*** ")) {
        return of_patch(patch);
    }
    let Some(path) = text(&["path", "filePath", "file_path", "file"]) else { return Vec::new() };
    let pairs = match input.get("edits").and_then(Value::as_array) {
        Some(edits) => edits.iter().map(pair).collect(),
        None => vec![pair(input)],
    };
    let mut edit = Edit { path: path.to_owned(), added: 0, removed: 0, patch: Vec::new() };
    for (old, new) in pairs {
        let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
        let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let room = old.len().min(new.len()) - head;
        let tail = old.iter().rev().zip(new.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
        let (gone, come) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
        edit.removed += gone.len();
        edit.added += come.len();
        edit.patch.extend(gone.iter().map(|line| format!("- {line}")));
        edit.patch.extend(come.iter().map(|line| format!("+ {line}")));
    }
    vec![edit]
}

fn pair(input: &Value) -> (&str, &str) {
    let text = |keys: &[&str]| keys.iter().find_map(|key| input.get(key)?.as_str()).unwrap_or_default();
    (text(&["oldString", "oldText", "old_string"]), text(&["newString", "newText", "new_string", "content"]))
}

fn of_patch(patch: &str) -> Vec<Edit> {
    let mut files: Vec<Edit> = Vec::new();
    for line in patch.lines() {
        let header = ["*** Update File: ", "*** Add File: ", "*** Delete File: "];
        if let Some(path) = header.iter().find_map(|head| line.strip_prefix(head)) {
            files.push(Edit { path: path.trim().to_owned(), added: 0, removed: 0, patch: Vec::new() });
            continue;
        }
        let Some(file) = files.last_mut() else { continue };
        match line.as_bytes().first() {
            Some(b'+') => file.added += 1,
            Some(b'-') => file.removed += 1,
            _ => continue,
        }
        file.patch.push(line.to_owned());
    }
    files
}
