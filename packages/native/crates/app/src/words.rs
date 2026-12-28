//! Tool calls and times in plain words.

use banyan_client::{ToolKind, ToolPart};

/// "Edited login.tsx", or "Editing login.tsx" while it runs.
pub fn action(part: &ToolPart) -> String {
    let kind = ToolKind::of(&part.name);
    let live = part.state.is_live();
    let say = |now: &str, done: &str| if live { now.to_owned() } else { done.to_owned() };
    let target = |keys: &[&str]| {
        let input = part.state.input()?;
        let found = keys.iter().find_map(|key| input.get(key).and_then(|value| value.as_str()))?;
        Some(found.trim().lines().next().unwrap_or_default().to_owned()).filter(|text| !text.is_empty())
    };
    let (verb, object) = match kind {
        ToolKind::Read => (say("Reading", "Read"), target(&["path", "filePath", "file_path"]).map(|p| file_name(&p))),
        ToolKind::Search => (say("Searching for", "Searched for"), target(&["pattern", "query", "name", "symbol"])),
        ToolKind::Edit => {
            (say("Editing", "Edited"), target(&["path", "filePath", "file_path", "file"]).map(|p| file_name(&p)))
        }
        ToolKind::Shell => (say("Running", "Ran"), target(&["description", "command"])),
        ToolKind::Verify => {
            (say("Checking", "Checked"), target(&["kind", "check", "path"]).or(Some("the code".into())))
        }
        ToolKind::Web => (say("Looking up", "Looked up"), target(&["query", "url"])),
        ToolKind::Agent => (say("Working with", "Got an answer from"), target(&["description", "agent"])),
        ToolKind::Other => (say("Using", "Used"), Some(part.name.replace('_', " "))),
    };
    // While the model still writes the call, its target is not known yet.
    let unknown = match kind {
        ToolKind::Read | ToolKind::Edit => "a file",
        ToolKind::Search => "code",
        ToolKind::Shell => "a command",
        ToolKind::Web => "a page",
        ToolKind::Agent => "a subagent",
        ToolKind::Verify | ToolKind::Other => "a tool",
    };
    format!("{verb} {}", object.unwrap_or_else(|| unknown.into()))
}

pub fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()
}

/// "12s", "3m 05s", "1h 20m".
pub fn duration(ms: f64) -> String {
    let seconds = (ms / 1000.0).max(0.0) as u64;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}
