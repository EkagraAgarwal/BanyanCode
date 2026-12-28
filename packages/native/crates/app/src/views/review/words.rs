//! Text the desk writes or reads without a model: the commit line and check failures.

use std::path::Path;

use super::patch::Status;

/// A conventional commit line guessed from the chosen files: (path, status, added, removed).
pub fn commit_line(files: &[(&str, Status, u32, u32)]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let all = |test: fn(&str) -> bool| files.iter().all(|file| test(file.0));
    let kind = if all(|path| path.contains(".test.") || path.contains("/test/") || path.starts_with("test/")) {
        "test"
    } else if all(|path| path.ends_with(".md") || path.starts_with("docs/")) {
        "docs"
    } else if all(|path| [".json", ".toml", ".yml", ".yaml", ".lock"].iter().any(|end| path.ends_with(end))) {
        "chore"
    } else if files.iter().any(|file| file.1 == Status::Added) {
        "feat"
    } else if files.iter().map(|file| file.3).sum::<u32>() > 2 * files.iter().map(|file| file.2).sum::<u32>() {
        "refactor"
    } else {
        "fix"
    };
    let scope = scope(files[0].0).filter(|first| files.iter().all(|file| scope(file.0).as_ref() == Some(first)));
    let verb = if files.iter().all(|file| file.1 == Status::Added) {
        "add"
    } else if files.iter().all(|file| file.1 == Status::Deleted) {
        "remove"
    } else {
        "update"
    };
    // The file with the most change names the commit.
    let main = files.iter().max_by_key(|file| file.2 + file.3).map_or("", |file| file.0);
    let name = main.rsplit('/').next().unwrap_or(main);
    let name = name.split_once('.').map_or(name, |(stem, _)| if stem.is_empty() { name } else { stem });
    let rest = match files.len() - 1 {
        0 => String::new(),
        1 => " and 1 other file".to_owned(),
        n => format!(" and {n} other files"),
    };
    match scope {
        Some(scope) => format!("{kind}({scope}): {verb} {name}{rest}"),
        None => format!("{kind}: {verb} {name}{rest}"),
    }
}

/// The package or top source folder a file belongs to.
fn scope(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        ["packages" | "crates" | "apps" | "src", name, _, ..] => Some((*name).to_owned()),
        ["src" | "test" | "docs", ..] | [_] => None,
        [first, ..] => Some((*first).to_owned()),
        [] => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub text: String,
    /// File and line, when the message names one.
    pub at: Option<(String, u32)>,
}

/// The lines of a check's output that say what broke.
pub fn failures(output: &str) -> Vec<Failure> {
    let found: Vec<Failure> = output
        .lines()
        .map(str::trim)
        .filter_map(|line| {
            let lower = line.to_ascii_lowercase();
            let at = location(line);
            let broke = lower.contains("error") || lower.starts_with("(fail)") || lower.contains("panicked");
            (at.is_some() || broke).then(|| Failure { text: line.to_owned(), at })
        })
        .take(50)
        .collect();
    if !found.is_empty() {
        return found;
    }
    // Nothing recognised: the end of the output usually says why.
    let lines: Vec<&str> = output.lines().filter(|line| !line.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(10)..].iter().map(|line| Failure { text: (*line).to_owned(), at: None }).collect()
}

/// Finds `path.ext:12` or `path.ext(12,3)`.
fn location(line: &str) -> Option<(String, u32)> {
    line.split_whitespace().find_map(|word| {
        let word = word.trim_start_matches(['-', '>', '(', '[', '"', '\'']);
        let split = word.char_indices().skip(2).find(|(_, c)| matches!(c, ':' | '('))?.0;
        let (path, rest) = word.split_at(split);
        let extension = path.rsplit_once('.')?.1;
        if extension.is_empty() || !extension.chars().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        let digits: String = rest[1..].chars().take_while(char::is_ascii_digit).collect();
        Some((path.replace('\\', "/"), digits.parse().ok()?))
    })
}

pub fn names(said: &str, file: &str) -> bool {
    let (said, file) = (Path::new(said.trim_start_matches("./")), Path::new(file));
    said.ends_with(file) || file.ends_with(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_a_commit_line() {
        let files = [("src/auth/session.ts", Status::Modified, 5, 2), ("src/auth/passkey.ts", Status::Added, 18, 0)];
        assert_eq!(commit_line(&files), "feat(auth): update passkey and 1 other file");
        assert_eq!(commit_line(&[("README.md", Status::Modified, 1, 1)]), "docs: update README");
        assert_eq!(commit_line(&[("packages/tui/a.test.ts", Status::Added, 1, 0)]), "test(tui): add a");
        assert_eq!(commit_line(&[]), "");
    }

    #[test]
    fn reads_failures_with_places() {
        let found =
            failures("ok\nsrc/a.ts(12,3): error TS2304: nope\n  --> crates\\x\\y.rs:7:1\n(fail) adds numbers\n");
        assert_eq!(found[0].at, Some(("src/a.ts".to_owned(), 12)));
        assert_eq!(found[1].at, Some(("crates/x/y.rs".to_owned(), 7)));
        assert_eq!(found[2].at, None);
        assert_eq!(failures("plain\ntext").len(), 2);
    }

    #[test]
    fn matches_whole_names_only() {
        assert!(names("a.ts", "src/a.ts") && names("/repo/src/a.ts", "src/a.ts") && names("./src/a.ts", "src/a.ts"));
        assert!(!names("a.ts", "src/data.ts") && !names("/repo/mysrc/a.ts", "src/a.ts"));
    }
}
