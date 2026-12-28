//! Finds the one line that names a problem in failing output, and what makes that problem recognisable.

use serde::{Deserialize, Serialize};

/// Output longer than this says the same thing many times.
const LINES: usize = 600;
/// Below this an error says too little to compare it with another one.
const USEFUL: f32 = 0.25;
/// From here on an error means the same thing in any project.
const STRONG: f32 = 0.5;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Signature {
    /// The error as the tool printed it, on one line.
    pub line: String,
    /// The same line without the parts that differ between runs.
    pub key: String,
    /// Names, codes and modules in it.
    pub anchors: Vec<String>,
    words: Vec<String>,
    pub strength: f32,
    /// Only means something inside its own project.
    pub local: bool,
}

impl Signature {
    /// How alike two errors are, 0 to 1. Without a name in common they are not.
    pub fn likeness(&self, other: &Self) -> f32 {
        if self.key == other.key {
            return 1.0;
        }
        let shared = |a: &[String], b: &[String]| {
            let common = a.iter().filter(|item| b.contains(item)).count();
            common as f32 / a.len().min(b.len()).max(1) as f32
        };
        let names = shared(&self.anchors, &other.anchors);
        if names == 0.0 { 0.0 } else { names * 0.6 + shared(&self.words, &other.words) * 0.4 }
    }

    pub fn same(&self, other: &Self) -> bool {
        self.likeness(other) >= 0.75
    }
}

/// The strongest error in a failed call, or nothing when it only says that something failed.
pub fn read(error: &str, output: &str, command: Option<&str>) -> Option<Signature> {
    let mut best: Option<Signature> = None;
    for line in error.lines().chain(output.lines().take(LINES)) {
        let line = clean(line);
        if let Some(found) = failed_test(&line).or_else(|| describe(&line))
            && best.as_ref().is_none_or(|known| found.strength > known.strength + 0.01)
        {
            best = Some(found);
        }
    }
    best.or_else(|| {
        let name = after_exit_code(error.lines().next()?)?;
        command?.contains("test").then(|| test(name))
    })
}

/// Drops terminal colours and the wrapper that every failed command carries.
fn clean(line: &str) -> String {
    let mut out = String::with_capacity(line.len().min(400));
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next() == Some('[') {
                chars.by_ref().find(char::is_ascii_alphabetic);
            }
        } else if c == '\t' || !c.is_control() {
            out.push(c);
        }
        if out.len() > 400 {
            break;
        }
    }
    let line = out.trim();
    let line = after_exit_code(line).unwrap_or(line);
    let line = line.trim_start_matches(['✘', '✖', '×', '>', '|', '│', ' ']);
    let mut rest = line;
    while let Some((word, after)) = rest.split_once(char::is_whitespace)
        && (is_place(word) || is_stamp(word))
    {
        rest = after.trim_start_matches(['-', ' ']);
    }
    rest.to_owned()
}

fn after_exit_code(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix("Command failed with exit code ")?;
    let (code, rest) = rest.split_once(": ")?;
    code.trim().parse::<i64>().ok()?;
    Some(rest.trim()).filter(|rest| !rest.is_empty())
}

fn failed_test(line: &str) -> Option<Signature> {
    let name = ["(fail) ", "--- FAIL: ", "FAILED ", "✗ ", "✕ "]
        .iter()
        .find_map(|mark| line.strip_prefix(mark))
        .or_else(|| line.strip_prefix("test ")?.strip_suffix(" ... FAILED"))?;
    let name = name.split(" [").next().unwrap_or(name);
    let name = name.split(" (").next().unwrap_or(name).trim();
    (!name.is_empty()).then(|| test(name))
}

fn test(name: &str) -> Signature {
    let key = format!("test {}", name.to_lowercase());
    Signature {
        line: format!("Test fails: {name}"),
        anchors: vec![name.to_lowercase()],
        words: Vec::new(),
        key,
        strength: 0.3,
        local: true,
    }
}

const MARKS: [&str; 24] = [
    "error",
    "exception",
    "panicked",
    "fatal",
    "cannot ",
    "can't ",
    "could not",
    "couldn't",
    "not found",
    "failed",
    "unresolved",
    "undefined",
    "denied",
    "refused",
    "no such",
    "out of memory",
    "violates",
    " is not ",
    "unexpected",
    "missing",
    "invalid",
    "unknown",
    "already in use",
    "no module",
];

/// Said by every failing run, so they never tell two problems apart.
const STOCK: [&str; 24] = [
    "exit code",
    "exited with",
    "previous error",
    "no such file or directory",
    "permission denied",
    "timed out",
    "timeout",
    "aborted",
    "aborting",
    "command failed",
    "build failed",
    "tests failed",
    "test failed",
    "test run failed",
    "something went wrong",
    "unknown error",
    "internal server error",
    "a complete log of this run",
    "npm err! code",
    "elifecycle",
    "traceback (most recent",
    "run with `rust_backtrace",
    "killed",
    "interrupted",
];

const ASSERTIONS: [&str; 7] =
    ["expect(", "expected:", "received:", "assertionerror", "assertion failed", "assertion `", "assert "];

const QUIET: [&str; 20] = [
    "error", "err", "the", "an", "or", "its", "with", "for", "to", "at", "in", "on", "of", "and", "uncaught", "fatal",
    "npm", "was", "by", "from",
];

fn describe(line: &str) -> Option<Signature> {
    let low = line.to_lowercase();
    if line.len() < 8 || low.starts_with("at ") || ASSERTIONS.iter().any(|phrase| low.contains(phrase)) {
        return None;
    }
    let code_like = line.split(|c: char| !c.is_ascii_alphanumeric()).any(is_code);
    if !code_like && !MARKS.iter().any(|mark| low.contains(mark)) {
        return None;
    }
    if low.split_whitespace().next().is_some_and(|word| word.parse::<f64>().is_ok()) {
        return None;
    }
    let stock = STOCK.iter().any(|phrase| low.contains(phrase));

    let mut signature = Signature { line: line.split_whitespace().collect::<Vec<_>>().join(" "), ..Default::default() };
    let (mut codes, mut names, mut kinds) = (0, 0.0_f32, 0);
    let mut key = Vec::new();
    let subject = subject(line);
    for (piece, quoted) in pieces(line) {
        if quoted {
            let name = short_path(&piece);
            if name.chars().any(char::is_alphabetic) {
                names += if names > 0.0 { 0.15 } else { 0.35 };
                // A file or a relative import of one project says nothing about another.
                signature.local |= name.starts_with('.') && name.contains('/') || is_project_file(&name);
                key.push(name.to_lowercase());
                signature.anchors.push(name.to_lowercase());
            }
            continue;
        }
        for word in piece.split([' ', '\t', '[', ']', '(', ')', ',', ';', '"', '`']) {
            let word = word.trim_matches(|c: char| matches!(c, ':' | '.' | '\'' | '!' | '?' | '-' | '=' | '{' | '}'));
            if word.is_empty() || is_place(word) || is_noise(word) {
                continue;
            }
            let lower = word.to_lowercase();
            if is_code(word) {
                codes += 1;
                signature.anchors.push(lower.clone());
            } else if is_kind(word) {
                kinds += 1;
                signature.anchors.push(lower.clone());
            } else if is_name(word) {
                names += if names > 0.0 { 0.1 } else { 0.3 };
                signature.anchors.push(lower.clone());
            } else if subject == Some(word) {
                names += if names > 0.0 { 0.1 } else { 0.25 };
                signature.anchors.push(lower.clone());
            } else if lower.len() > 1 && !QUIET.contains(&lower.as_str()) {
                signature.words.push(lower.clone());
            }
            if !QUIET.contains(&lower.as_str()) {
                key.push(lower);
            }
        }
    }
    let words = match signature.words.len() {
        _ if stock => 0.0,
        0..=2 => 0.0,
        3 => 0.15,
        _ => 0.3,
    };
    signature.anchors.dedup();
    signature.strength = ((codes.min(2) as f32) * 0.3 + names.min(0.6) + (kinds.min(1) as f32) * 0.15 + words).min(1.0);
    signature.local |= signature.strength < STRONG;
    signature.key = key.join(" ");
    // A stock phrase needs a name in it, or it is only the news that something failed.
    let empty = stock && names == 0.0;
    (signature.strength >= USEFUL && !empty).then_some(signature)
}

/// Splits a line into plain stretches and quoted ones. An apostrophe inside a word is not a quote.
fn pieces(line: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let chars: Vec<char> = line.chars().collect();
    let mut ix = 0;
    while ix < chars.len() {
        let c = chars[ix];
        let opens = matches!(c, '"' | '`') || c == '\'' && (ix == 0 || !chars[ix - 1].is_alphanumeric());
        let close = opens.then(|| chars[ix + 1..].iter().position(|&next| next == c)).flatten();
        match close {
            Some(length) if (1..120).contains(&length) => {
                out.push((std::mem::take(&mut plain), false));
                out.push((chars[ix + 1..ix + 1 + length].iter().collect(), true));
                ix += length + 2;
            }
            _ => {
                plain.push(c);
                ix += 1;
            }
        }
    }
    out.push((plain, false));
    out
}

/// What the sentence is about, when the error names it without quotes: "columns is not defined".
fn subject(line: &str) -> Option<&str> {
    if let Some((before, _)) = [" is not defined", " is not a function", " is not iterable", ": command not found"]
        .iter()
        .find_map(|tail| line.split_once(tail))
    {
        return before.split([' ', ':']).rfind(|word| !word.is_empty());
    }
    ["No module named ", "command not found: ", "Cannot find name ", "undefined reference to ", "undefined: "]
        .iter()
        .find_map(|lead| line.split_once(lead))
        .and_then(|(_, after)| after.split_whitespace().next())
        .map(|word| word.trim_matches(['\'', '"', '`', '.', ',']))
}

fn is_absolute(text: &str) -> bool {
    let bytes = text.as_bytes();
    text.starts_with('/') && text[1..].contains('/')
        || text.starts_with("file://")
        || bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/')
}

/// Copies of a project live in different folders, so only the end of a full path counts.
fn short_path(text: &str) -> String {
    let text = text.trim();
    if let Some((_, module)) = text.rsplit_once("node_modules/") {
        return module.to_owned();
    }
    let text = strip_position(text);
    if is_absolute(text) { text.rsplit(['/', '\\']).next().unwrap_or(text).to_owned() } else { text.to_owned() }
}

/// `src/a.ts:3:14` and `src/a.ts(3,14)` without the position.
fn strip_position(text: &str) -> &str {
    let text = text.split_once('(').map_or(text, |(path, _)| path);
    text.trim_end_matches(|c: char| c == ':' || c.is_ascii_digit() && text.contains(':'))
}

fn has_extension(text: &str) -> bool {
    let name = text.rsplit(['/', '\\']).next().unwrap_or(text);
    name.rsplit_once('.').is_some_and(|(stem, end)| {
        !stem.is_empty() && (1..=5).contains(&end.len()) && end.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

fn is_project_file(name: &str) -> bool {
    !name.starts_with('@') && name.contains(['/', '\\']) && has_extension(name)
}

/// Where the error happened, which another project does not share.
fn is_place(word: &str) -> bool {
    let word = word.trim_matches(|c: char| matches!(c, ':' | ',' | '\'' | '"' | '(' | ')' | '-'));
    let path = strip_position(word);
    is_absolute(word) || (path.len() < word.len() || path.contains(['/', '\\'])) && has_extension(path)
}

fn is_stamp(word: &str) -> bool {
    let word = word.trim_matches(['[', ']']);
    word.len() > 4
        && word.starts_with(|c: char| c.is_ascii_digit())
        && word.contains([':', '-'])
        && word.chars().all(|c| c.is_ascii_digit() || matches!(c, ':' | '-' | '.' | 'T' | 'Z' | '+'))
}

/// Numbers, durations, addresses, hashes and ids: different on every run.
fn is_noise(word: &str) -> bool {
    let digits = word.chars().filter(char::is_ascii_digit).count();
    let hex = word.chars().all(|c| c.is_ascii_hexdigit() || c == '-' || c == 'x');
    word.starts_with(|c: char| c.is_ascii_digit()) && !is_code(word) || word.len() >= 7 && digits > 1 && hex
}

/// `TS2307`, `E0432`, `ENOTEMPTY`, `ERR_MODULE_NOT_FOUND`.
fn is_code(word: &str) -> bool {
    let letters = word.chars().take_while(char::is_ascii_uppercase).count();
    let rest = &word[letters.min(word.len())..];
    let numbered =
        (1..=6).contains(&letters) && (3..=5).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_digit());
    let errno = rest.is_empty()
        && letters >= 5
        && word.starts_with('E')
        && !["ERROR", "ERRORS", "EXPECTED", "EXCEPTION", "EMPTY", "ELIFECYCLE", "EVENT", "EITHER", "EVERY"]
            .contains(&word);
    numbered || errno || word.starts_with("ERR_")
}

fn is_kind(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_uppercase())
        && ["Error", "Exception"].iter().any(|end| word.len() > end.len() && word.ends_with(end))
}

/// A word nobody writes in prose: snake_case, camelCase, a path or a scoped name.
fn is_name(word: &str) -> bool {
    let word = word.trim_end_matches("()");
    let camel = word.chars().zip(word.chars().skip(1)).any(|(a, b)| a.is_lowercase() && b.is_uppercase());
    let joined = word.trim_matches('_').contains('_') || word.contains("::") || word.starts_with('@') && word.len() > 2;
    (camel || joined || word.contains('/') && !word.starts_with("http"))
        && word.len() > 3
        && word != "JavaScript"
        && word != "TypeScript"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Signature {
        read(text, "", None).unwrap_or_else(|| panic!("no signature in {text}"))
    }

    #[test]
    fn the_same_error_reads_the_same_in_two_folders_and_at_two_times() {
        let a =
            of("\u{1b}[31mError\u{1b}[0m: ENOENT: open '/home/ada/one/config/keys.json' after 610ms (id 9f8e7d6c5b4a)");
        let b = of("Error: ENOENT: open 'C:\\work\\two\\config\\keys.json' after 12ms (id 00aa11bb22cc)");
        assert_eq!(a.key, b.key);
        assert!(a.same(&b) && a.anchors.contains(&"enoent".to_owned()) && a.anchors.contains(&"keys.json".to_owned()));
        assert!(!a.line.contains('\u{1b}'));
        let c = of(
            "src/import/csv-reader.ts(2,21): error TS2307: Cannot find module '@/lib/env' or its corresponding type declarations.",
        );
        assert!(c.line.starts_with("error TS2307"), "{}", c.line);
        assert!(c.same(&of("Error: Cannot find module '@/lib/env'")));
    }

    #[test]
    fn different_problems_stay_apart() {
        let module = of("Error: Cannot find module '@/lib/env'");
        assert!(!module.local);
        assert!(!module.same(&of("Error: Cannot find module 'react'")));
        assert!(!of("ReferenceError: columns is not defined").same(&of("TypeError: columns is not iterable")));
        assert!(!of("ReferenceError: columns is not defined").same(&of("ReferenceError: rows is not defined")));
        assert!(
            !of("error[E0432]: unresolved import `crate::lab`")
                .same(&of("error[E0433]: failed to resolve `crate::store`"))
        );
    }

    #[test]
    fn news_that_something_failed_is_not_an_error_to_compare() {
        for text in [
            "Command failed with exit code 1",
            "error: script \"build\" exited with code 1",
            "Error: Permission denied",
            "error: aborting due to 3 previous errors",
            "npm ERR! code ELIFECYCLE",
            "cat: no such file or directory",
            "The operation timed out.",
            "Build failed",
            "1 fail",
            "error: expect(received).toBe(expected)",
            "Error",
            "",
        ] {
            assert_eq!(read(text, "3 pass\n1 fail\n1 error", None), None, "{text}");
        }
    }

    #[test]
    fn picks_the_line_that_names_the_problem() {
        let output = "$ vite build\n1 error\nerror during build: ENOTEMPTY: directory not empty, rmdir 'dist/assets'\nExit code 1";
        let found = read("Command failed with exit code 1", output, Some("bun run build")).unwrap();
        assert!(found.line.starts_with("error during build: ENOTEMPTY"), "{}", found.line);
        assert!(!found.local);
    }

    #[test]
    fn a_failing_test_counts_only_in_its_own_project() {
        let output = "error: expect(received).toBe(expected)\n(fail) queue > retries a failed chunk [2.31ms]\n7 pass";
        let found = read("Command failed with exit code 1", output, Some("bun test")).unwrap();
        assert_eq!((found.line.as_str(), found.local), ("Test fails: queue > retries a failed chunk", true));
        assert!(!found.same(&test("queue > keeps the order")));
    }
}
