//! What an agent changed to get past an error, and how to say it in one sentence.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One file of a fix, with only the lines that differ.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileFix {
    pub file: String,
    pub removed: Vec<String>,
    pub added: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fix {
    pub files: Vec<FileFix>,
    /// Commands that ran between the last failure and the pass, when no file changed.
    pub ran: Vec<String>,
    /// The command that worked in place of the failing one.
    pub instead: Option<String>,
    /// The agent's own words about the cause.
    pub quote: Option<String>,
    /// The command that passed.
    pub passed: String,
}

impl Fix {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.ran.is_empty() && self.instead.is_none()
    }

    /// "in tsconfig.json it added paths for @/*". Reads on after "What worked: ".
    pub fn sentence(&self) -> String {
        if let Some(command) = &self.instead {
            return format!("it ran `{}` instead", clip(command, 90));
        }
        let mut parts: Vec<String> =
            self.files.iter().take(2).map(|file| format!("in {} it {}", short(&file.file), file.what())).collect();
        if self.files.len() > 2 {
            let more = self.files.len() - 2;
            parts.push(format!("it changed {more} more {}", if more == 1 { "file" } else { "files" }));
        }
        if parts.is_empty() {
            parts.extend(self.ran.iter().take(2).map(|command| format!("it ran `{}`", clip(command, 90))));
        }
        parts.join(", and ")
    }
}

/// Every file an edit tool changed, whatever shape the tool uses.
pub fn files(input: Option<&Value>, metadata: Option<&Value>) -> Vec<FileFix> {
    let text =
        |value: Option<&Value>, keys: &[&str]| keys.iter().find_map(|key| value?.get(key)?.as_str()).map(str::to_owned);
    let path = text(input, &["path", "filePath", "file_path", "file"]);
    if let (Some(path), Some(new)) = (&path, text(input, &["newString", "newText", "content"])) {
        let old = text(input, &["oldString", "oldText"]);
        // Writing a whole file says nothing about which line mattered, but its patch does.
        if old.is_some() || patches(metadata).is_empty() {
            return FileFix::between(path, old.as_deref().unwrap_or_default(), &new).into_iter().collect();
        }
    }
    let mut found: Vec<FileFix> = Vec::new();
    for (file, patch) in patches(metadata) {
        found.extend(parse_patch(file.or_else(|| path.clone()), &patch));
    }
    if found.is_empty()
        && let Some(patch) = text(input, &["patchText", "patch", "diff"])
    {
        found = parse_patch(path, &patch);
    }
    found
}

fn patches(metadata: Option<&Value>) -> Vec<(Option<String>, String)> {
    let Some(metadata) = metadata else { return Vec::new() };
    let one = |value: &Value| {
        let patch = ["diff", "patch"].iter().find_map(|key| value.get(key)?.as_str())?;
        let file = ["file", "path", "filePath", "relativePath"].iter().find_map(|key| value.get(key)?.as_str());
        Some((file.map(str::to_owned), patch.to_owned()))
    };
    if let Some(files) = metadata.get("files").and_then(Value::as_array) {
        let all: Vec<_> = files.iter().filter_map(one).collect();
        if !all.is_empty() {
            return all;
        }
    }
    one(metadata).or_else(|| one(metadata.get("filediff")?)).into_iter().collect()
}

/// Unified diffs, and the `*** Update File:` form some models write.
fn parse_patch(file: Option<String>, patch: &str) -> Vec<FileFix> {
    let mut out: Vec<FileFix> = Vec::new();
    let mut current = FileFix { file: file.unwrap_or_default(), ..Default::default() };
    let mut flush = |fix: &mut FileFix| {
        let done = std::mem::take(fix);
        out.extend(FileFix::new(done.file, done.removed, done.added));
    };
    for line in patch.lines() {
        if let Some(name) = line
            .strip_prefix("+++ ")
            .or_else(|| line.strip_prefix("*** Update File: "))
            .or_else(|| line.strip_prefix("*** Add File: "))
        {
            let name = name.split('\t').next().unwrap_or(name);
            let name = name.strip_prefix("b/").unwrap_or(name).to_owned();
            if !current.added.is_empty() || !current.removed.is_empty() {
                flush(&mut current);
            }
            if name != "/dev/null" {
                current.file = name;
            }
        } else if let Some(text) = line.strip_prefix('+') {
            current.added.push(text.to_owned());
        } else if let Some(text) = line.strip_prefix('-').filter(|_| !line.starts_with("--- ")) {
            current.removed.push(text.to_owned());
        }
    }
    flush(&mut current);
    out
}

impl FileFix {
    fn between(file: &str, old: &str, new: &str) -> Option<Self> {
        let lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
        Self::new(file.to_owned(), lines(old), lines(new))
    }

    /// Keeps the lines that differ. A line that only gained a comma did not change.
    fn new(file: String, mut removed: Vec<String>, mut added: Vec<String>) -> Option<Self> {
        let plain = |line: &str| line.trim().trim_end_matches([',', ';']).to_owned();
        removed.retain(|old| match added.iter().position(|new| plain(new) == plain(old)) {
            Some(ix) => {
                added.remove(ix);
                false
            }
            None => true,
        });
        removed.retain(|line| !line.trim().is_empty());
        added.retain(|line| !line.trim().is_empty());
        (!removed.is_empty() || !added.is_empty()).then_some(Self { file, removed, added })
    }

    /// "added paths for @/*", "changed `a` to `b`", "added `columns`".
    fn what(&self) -> String {
        let first = |lines: &[String]| lines.first().map(|line| line.trim().to_owned()).unwrap_or_default();
        let (old, new) = (first(&self.removed), first(&self.added));
        if self.added.is_empty() {
            return match self.removed.len() {
                1 if old.len() <= 70 => format!("removed `{old}`"),
                count => format!("removed {count} lines"),
            };
        }
        if let Some((name, inner)) = setting(&self.file, &new) {
            let known = self.removed.iter().any(|line| setting(&self.file, line).is_some_and(|(key, _)| key == name));
            let verb = if known { "changed" } else { "added" };
            return match inner {
                Some(inner) => format!("{verb} {name} for {inner}"),
                None if new.len() <= 60 => format!("{verb} `{}`", new.trim_end_matches(',')),
                None => format!("{verb} {name}"),
            };
        }
        if self.removed.len() == 1 && self.added.len() == 1 && old.len() <= 70 && new.len() <= 90 {
            return format!("changed `{old}` to `{new}`");
        }
        let before: Vec<&str> = self.removed.iter().filter_map(|line| defined(line)).collect();
        if let Some(name) = self.added.iter().filter_map(|line| defined(line)).find(|name| !before.contains(name)) {
            return format!("added `{name}`");
        }
        if self.removed.is_empty() && self.added.len() == 1 && new.len() <= 90 {
            return format!("added `{new}`");
        }
        let count = self.added.len().max(self.removed.len());
        let verb = if self.removed.is_empty() { "added" } else { "changed" };
        format!("{verb} {count} {}", if count == 1 { "line" } else { "lines" })
    }
}

/// The key a settings file sets on this line, and the first key inside it.
fn setting(file: &str, line: &str) -> Option<(String, Option<String>)> {
    let line = line.trim();
    if file.ends_with(".json") || file.ends_with(".jsonc") {
        let mut keys = line.split('"').skip(1).step_by(2).zip(line.split('"').skip(2).step_by(2));
        let (key, after) = keys.next()?;
        let after = after.trim_start().strip_prefix(':')?;
        let inner = after.trim_start().starts_with('{').then(|| keys.next()).flatten();
        let inner = inner.filter(|(_, after)| after.trim_start().starts_with(':')).map(|(key, _)| key.to_owned());
        return Some((key.to_owned(), inner));
    }
    let (key, separator) = if file.ends_with(".toml") || file.ends_with(".ini") || file.contains(".env") {
        (line.split_once('=')?.0, '=')
    } else if file.ends_with(".yml") || file.ends_with(".yaml") {
        (line.split_once(':')?.0, ':')
    } else {
        return None;
    };
    let key = key.trim().trim_start_matches("- ");
    (!key.is_empty() && !key.contains([' ', separator, '#'])).then(|| (key.to_owned(), None))
}

/// The name a line of code introduces.
fn defined(line: &str) -> Option<&str> {
    const LEADS: [&str; 17] = [
        "function ",
        "const ",
        "let ",
        "var ",
        "class ",
        "type ",
        "interface ",
        "fn ",
        "struct ",
        "enum ",
        "trait ",
        "mod ",
        "def ",
        "func ",
        "table ",
        "index ",
        "package ",
    ];
    let mut rest = line.trim();
    while let Some(after) =
        ["export ", "default ", "async ", "pub ", "pub(crate) ", "static ", "create ", "CREATE ", "unsafe "]
            .iter()
            .find_map(|lead| rest.strip_prefix(lead))
    {
        rest = after;
    }
    let after = LEADS.iter().find_map(|lead| rest.strip_prefix(lead))?;
    let end = after.find(|c: char| !c.is_alphanumeric() && c != '_' && c != '$').unwrap_or(after.len());
    (end > 0).then(|| &after[..end])
}

/// The last two parts of a path, or all of a short one.
pub fn short(path: &str) -> &str {
    let count = path.split(['/', '\\']).count();
    if path.len() <= 40 && !path.starts_with('/') && !path.contains(':') || count < 3 {
        return path;
    }
    path.rmatch_indices(['/', '\\']).nth(1).map_or(path, |(ix, _)| &path[ix + 1..])
}

pub fn name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

pub fn clip(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        return line;
    }
    line.chars().take(most).collect::<String>().trim_end().to_owned() + "..."
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn said(input: Value, metadata: Value) -> String {
        Fix { files: files(Some(&input), Some(&metadata)), ..Default::default() }.sentence()
    }

    #[test]
    fn says_what_an_edit_did_in_every_shape() {
        let json_edit = json!({"path": "tsconfig.json", "oldString": "\"baseUrl\": \".\"", "newString": "\"baseUrl\": \".\",\n\"paths\": { \"@/*\": [\"./src/*\"] }"});
        assert_eq!(said(json_edit, Value::Null), "in tsconfig.json it added paths for @/*");
        let text = json!({"filePath": "src/a.ts", "oldText": "const a = 1;", "newText": "const a = 2;"});
        assert_eq!(said(text, Value::Null), "in src/a.ts it changed `const a = 1;` to `const a = 2;`");
        let code = json!({"path": "src/a.ts", "oldString": "type S = string;", "newString": "const columns = {\n  a: 1,\n};\ntype S = keyof typeof columns;"});
        assert_eq!(said(code, Value::Null), "in src/a.ts it added `columns`");
        let write = json!({"path": ".env", "content": "TOKEN=1"});
        assert_eq!(said(write, json!({})), "in .env it added `TOKEN=1`");
        let patch = json!({"files": [{"file": "Cargo.toml", "patch": "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1 +1,2 @@\n [features]\n+driver = [\"kit/driver\"]"}]});
        assert_eq!(said(json!({}), patch), "in Cargo.toml it added `driver = [\"kit/driver\"]`");
        let apply = json!({"patchText": "*** Begin Patch\n*** Update File: a.py\n-x = 1\n*** Update File: b.py\n+def run():\n*** End Patch"});
        assert_eq!(said(apply, Value::Null), "in a.py it removed `x = 1`, and in b.py it added `run`");
    }

    #[test]
    fn an_edit_that_changes_only_a_comma_is_no_fix() {
        assert!(
            files(Some(&json!({"path": "a.json", "oldString": "\"a\": 1", "newString": "\"a\": 1,"})), None).is_empty()
        );
    }

    #[test]
    fn long_paths_keep_their_end() {
        assert_eq!(short("C:\\work\\harbor\\src\\auth\\session.ts"), "auth\\session.ts");
        assert_eq!(short("src/auth/session.ts"), "src/auth/session.ts");
    }
}
