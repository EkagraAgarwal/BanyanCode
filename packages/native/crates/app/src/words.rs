//! Tool calls and times in plain words.

use banyan_client::{ToolKind, ToolPart};
use serde_json::Value;

/// "Edited login.tsx", or "Editing login.tsx" while it runs.
pub fn action(part: &ToolPart) -> String {
    let (verb, mut target) = describe(&part.name, part.state.input(), part.state.is_live());
    let kind = ToolKind::of(&part.name);
    if target.is_empty() && kind == ToolKind::Edit {
        target = changed(part.state.metadata());
    }
    if target.is_empty() {
        // While the model still writes the call, its target is not known yet.
        let unknown = match kind {
            ToolKind::Read | ToolKind::Edit => "a file",
            ToolKind::Search => "code",
            ToolKind::Shell => "a command",
            ToolKind::Web => "a page",
            ToolKind::Agent => "a task",
            ToolKind::Verify | ToolKind::Other => "a tool",
        };
        return format!("{verb} {unknown}");
    }
    let file = matches!(kind, ToolKind::Read | ToolKind::Edit);
    format!("{verb} {}", if file { file_name(&target) } else { target })
}

/// Verb and target of a tool call, in the past tense once it has finished.
pub fn describe(name: &str, input: Option<&Value>, live: bool) -> (String, String) {
    let pick = |done: &str, running: &str| if live { running } else { done }.to_owned();
    let field = |keys: &[&str]| {
        let text = keys.iter().find_map(|key| input?.get(key)?.as_str()).unwrap_or_default();
        text.trim().lines().next().unwrap_or_default().to_owned()
    };
    let path = || field(&["path", "filePath", "file_path", "file"]);
    match ToolKind::of(name) {
        ToolKind::Read => (pick("Read", "Reading"), path()),
        ToolKind::Search => (pick("Searched for", "Searching for"), field(&["pattern", "query", "symbol", "name"])),
        ToolKind::Edit if name == "write" => (pick("Wrote", "Writing"), path()),
        ToolKind::Edit => (pick("Edited", "Editing"), path()),
        ToolKind::Shell => (pick("Ran", "Running"), field(&["command", "code"])),
        ToolKind::Verify => {
            let what = field(&["command", "kind", "check", "path"]);
            (pick("Checked", "Checking"), if what.is_empty() { "the code".into() } else { what })
        }
        ToolKind::Web => (pick("Looked up", "Looking up"), field(&["url", "query"])),
        ToolKind::Agent => (pick("Delegated", "Delegating"), field(&["title", "description"])),
        ToolKind::Other => {
            let detail = field(&["path", "title", "description", "name", "query"]);
            (pick("Used", "Using"), format!("{} {detail}", name.replace('_', " ")).trim_end().to_owned())
        }
    }
}

pub fn changed(metadata: Option<&Value>) -> String {
    let files = metadata.and_then(|metadata| metadata.get("files")?.as_array()).map(Vec::as_slice).unwrap_or_default();
    match files {
        [] => String::new(),
        [one] => one.get("file").and_then(Value::as_str).unwrap_or_default().to_owned(),
        many => format!("{} files", many.len()),
    }
}

pub fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path).to_owned()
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

#[cfg(test)]
mod tests {
    use banyan_client::{PartTime, ToolState};
    use serde_json::json;

    use super::*;

    fn part(name: &str, input: Value, metadata: Value) -> ToolPart {
        ToolPart {
            id: "1".into(),
            name: name.into(),
            state: ToolState::Completed { input, content: Vec::new(), metadata },
            time: PartTime::default(),
        }
    }

    #[test]
    fn a_folder_keeps_its_name() {
        assert_eq!(action(&part("read", json!({ "path": "src/auth/" }), Value::Null)), "Read auth");
        assert_eq!(action(&part("read", json!({ "path": "src\\auth\\" }), Value::Null)), "Read auth");
        assert_eq!(action(&part("read", json!({ "path": "/" }), Value::Null)), "Read /");
        assert_eq!(action(&part("read", json!({ "path": "src/a.rs" }), Value::Null)), "Read a.rs");
    }

    #[test]
    fn a_patch_names_the_files_it_changed() {
        let input = json!({ "patchText": "*** Begin Patch" });
        let one = json!({ "files": [{ "file": "src/a.rs" }] });
        assert_eq!(action(&part("patch", input.clone(), one)), "Edited a.rs");
        let two = json!({ "files": [{ "file": "src/a.rs" }, { "file": "src/b.rs" }] });
        assert_eq!(action(&part("patch", input, two)), "Edited 2 files");
    }
}
