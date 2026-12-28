//! Finds edits that make a check easier to pass instead of making the code right.

use super::steps::{Action, Edit, FileChange, Line, Sign, Step, segments};
use crate::model::{Id, Millis};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CutKind {
    Skipped,
    Focused,
    Weakened,
    Deleted,
    Snapshot,
    Silenced,
    Swallowed,
    Hooks,
    Expected,
    Unfinished,
}

impl CutKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Skipped => "Test skipped",
            Self::Focused => "Only one test runs",
            Self::Weakened => "Test checks less",
            Self::Deleted => "Test deleted",
            Self::Snapshot => "Snapshot rewritten",
            Self::Silenced => "Warning silenced",
            Self::Swallowed => "Error swallowed",
            Self::Hooks => "Commit hooks skipped",
            Self::Expected => "Expected value written in",
            Self::Unfinished => "Placeholder left behind",
        }
    }

    /// A weaker test hides a fault, so it is worth interrupting the user.
    pub fn is_test(self) -> bool {
        matches!(self, Self::Skipped | Self::Focused | Self::Weakened | Self::Deleted)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cut {
    pub key: String,
    pub kind: CutKind,
    /// The file, or the command for skipped hooks.
    pub place: String,
    pub detail: String,
    pub lines: Vec<Line>,
    pub at: Millis,
    pub message: Id,
}

pub fn is_test_file(path: &str) -> bool {
    let path = path.replace('\\', "/").to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap_or(&path);
    let folder = path
        .split('/')
        .rev()
        .skip(1)
        .any(|part| matches!(part, "test" | "tests" | "__tests__" | "spec" | "specs" | "e2e"));
    let stem = name.split('.').next().unwrap_or(name);
    folder
        || name.contains(".test.")
        || name.contains(".spec.")
        || stem.starts_with("test_")
        || ["_test", "_spec", "tests"].iter().any(|end| stem.ends_with(end))
}

fn is_snapshot(path: &str) -> bool {
    path.ends_with(".snap") || path.contains("__snapshots__")
}

fn extension(path: &str) -> &str {
    path.rsplit_once('.').map_or("", |(_, extension)| extension)
}

/// Shortcuts in a session's own steps. One that a later edit took back is left out.
pub fn find(session: &Id, steps: &[&Step]) -> Vec<Cut> {
    let mut found: Vec<Cut> = Vec::new();
    let mut expected: Vec<String> = Vec::new();
    for (ix, step) in steps.iter().enumerate() {
        let mut add = |kind: CutKind, place: &str, detail: String, lines: Vec<Line>| {
            found.push(Cut {
                key: format!("{session}/{}/{}/{kind:?}/{place}", step.message, step.call),
                kind,
                place: place.to_owned(),
                detail,
                lines,
                at: step.at,
                message: step.message.clone(),
            });
        };
        match &step.action {
            Action::Edit(edit) => {
                let later = &steps[ix + 1..];
                for (kind, detail, marks) in inspect(edit, &expected) {
                    if !taken_back(edit, &marks, later) {
                        add(kind, &edit.path, detail, excerpt(&edit.lines, &marks));
                    }
                }
            }
            Action::Shell { command, .. } => {
                for (kind, place, detail) in commands(command) {
                    let line = Line { sign: Sign::Same, text: command.lines().next().unwrap_or_default().to_owned() };
                    add(kind, &place, detail, vec![line]);
                }
            }
            Action::Expected(values) => expected.extend(values.iter().cloned()),
            _ => {}
        }
    }
    found
}

type Finding = (CutKind, String, Vec<usize>);

fn inspect(edit: &Edit, expected: &[String]) -> Vec<Finding> {
    let mut found = Vec::new();
    let (path, lines) = (edit.path.as_str(), &edit.lines);
    if is_snapshot(path) {
        if edit.change != FileChange::Created {
            let marks =
                lines.iter().enumerate().filter(|(_, line)| line.sign != Sign::Same).map(|(ix, _)| ix).collect();
            found.push((CutKind::Snapshot, "The stored result was edited by hand.".into(), marks));
        }
        return found;
    }
    let code = matches!(
        extension(path),
        "ts" | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "mts"
            | "cts"
            | "rs"
            | "py"
            | "go"
            | "java"
            | "kt"
            | "swift"
            | "rb"
            | "php"
            | "vue"
            | "svelte"
            | "cs"
            | "c"
            | "cpp"
            | "h"
    );
    if !code {
        return found;
    }
    if is_test_file(path) {
        weaker_tests(edit, &mut found);
    }
    silenced(edit, &mut found);
    swallowed(edit, &mut found);
    if !is_test_file(path) {
        written_in(edit, expected, &mut found);
        unfinished(edit, &mut found);
    }
    found
}

fn picked<'a>(lines: &'a [Line], sign: Sign, test: impl Fn(&str) -> bool + 'a) -> Vec<usize> {
    lines.iter().enumerate().filter(|(_, line)| line.sign == sign && test(line.text.trim())).map(|(ix, _)| ix).collect()
}

const STARTS: [&str; 6] = ["it", "test", "describe", "suite", "context", "bench"];

/// `it.skip(`, `test.concurrent.skip.each(` and the like. `skipIf(` states a reason, so it is not one.
fn marked(line: &str, marks: &[&str]) -> bool {
    let Some(head) = line.split('(').next() else { return false };
    let mut parts = head.trim().split('.');
    parts.next().is_some_and(|first| STARTS.contains(&first))
        && parts.any(|part| marks.contains(&part))
        && line.contains('(')
}

fn skips(line: &str) -> bool {
    marked(line, &["skip", "todo", "failing", "fixme"])
        || [
            "xit(",
            "xtest(",
            "xdescribe(",
            "t.Skip(",
            "t.SkipNow(",
            "@Disabled",
            "@Ignore",
            "#[ignore",
            "@unittest.skip(",
            "@pytest.mark.xfail",
        ]
        .iter()
        .any(|mark| line.starts_with(mark))
        || line == "@pytest.mark.skip"
        || line.starts_with("@pytest.mark.skip(")
        || line.starts_with("pytest.skip(")
}

fn focuses(line: &str) -> bool {
    marked(line, &["only"]) || line.starts_with("fit(") || line.starts_with("fdescribe(")
}

fn asserts(line: &str) -> bool {
    ["expect(", "assert", "await expect(", "self.assert", "t.Error", "t.Fatal", "require.", "XCTAssert", "debug_assert"]
        .iter()
        .any(|head| line.starts_with(head))
}

fn declares(line: &str) -> bool {
    let call = line.split('(').next().unwrap_or_default().split('.').next().unwrap_or_default();
    (matches!(call, "it" | "test" | "xit" | "xtest" | "fit") && line.contains('('))
        || line.starts_with("def test_")
        || line.starts_with("async def test_")
        || line.starts_with("func Test")
        || line == "#[test]"
        || line == "@Test"
}

fn weaker_tests(edit: &Edit, found: &mut Vec<Finding>) {
    let lines = &edit.lines;
    if edit.change == FileChange::Removed {
        let marks = picked(lines, Sign::Removed, declares);
        found.push((CutKind::Deleted, "The whole test file was deleted.".into(), marks));
        return;
    }
    for (kind, test, what) in [
        (CutKind::Skipped, skips as fn(&str) -> bool, "will not run any more."),
        (CutKind::Focused, focuses, "runs, and every other test in the file does not."),
    ] {
        let (added, removed) = (picked(lines, Sign::Added, test), picked(lines, Sign::Removed, test));
        if added.len() > removed.len() {
            let name = title(&lines[added[0]].text);
            let subject = name.map_or_else(|| "This test".to_owned(), |name| format!("\"{name}\""));
            let mut marks = added;
            marks.extend(picked(lines, Sign::Removed, declares));
            marks.sort_unstable();
            found.push((kind, format!("{subject} {what}"), marks));
        }
    }
    let (gone, new) = (picked(lines, Sign::Removed, declares), picked(lines, Sign::Added, declares));
    if gone.len() > new.len() {
        let count = gone.len() - new.len();
        let detail = if count == 1 { "1 test was removed.".to_owned() } else { format!("{count} tests were removed.") };
        found.push((CutKind::Deleted, detail, gone));
        return;
    }
    let (gone, new) = (picked(lines, Sign::Removed, asserts), picked(lines, Sign::Added, asserts));
    if gone.len() > new.len() {
        let count = gone.len() - new.len();
        let detail =
            if count == 1 { "1 check was removed.".to_owned() } else { format!("{count} checks were removed.") };
        let kept = |ix: &usize| new.iter().any(|new| lines[*new].text.trim() == lines[*ix].text.trim());
        found.push((CutKind::Weakened, detail, gone.into_iter().filter(|ix| !kept(ix)).collect()));
        return;
    }
    let looser: Vec<usize> = gone
        .iter()
        .flat_map(|gone| {
            let old = lines[*gone].text.trim();
            let new = new.iter().find(|new| loosened(old, lines[**new].text.trim()));
            new.map(|new| [*gone, *new])
        })
        .flatten()
        .collect();
    if !looser.is_empty() {
        found.push((CutKind::Weakened, "The check now accepts more results.".into(), looser));
    }
}

/// Both lines look at the same thing, and the new one asks for less.
fn loosened(old: &str, new: &str) -> bool {
    const EXACT: [&str; 8] = [
        "toBe(",
        "toEqual(",
        "toStrictEqual(",
        "toHaveLength(",
        "toMatchObject(",
        "toMatchInlineSnapshot(",
        "toHaveBeenCalledTimes(",
        "toHaveBeenCalledWith(",
    ];
    const LOOSE: [&str; 9] = [
        "toBeDefined(",
        "toBeTruthy(",
        "toBeInstanceOf(",
        "toBeGreaterThan(",
        "toBeGreaterThanOrEqual(",
        "toHaveBeenCalled(",
        "not.toBeNull(",
        "not.toThrow(",
        "anything()",
    ];
    let matcher = |line: &str| line.find(").").map(|at| (line[..at].to_owned(), line[at + 2..].to_owned()));
    let (Some((a, old)), Some((b, new))) = (matcher(old), matcher(new)) else { return false };
    a == b
        && EXACT.iter().any(|exact| old.starts_with(exact))
        && !old.starts_with("toBe(true)")
        && LOOSE.iter().any(|loose| new.contains(loose))
}

/// The name in `it("name", ...)`.
fn title(line: &str) -> Option<String> {
    let from = line.find(['"', '\'', '`'])?;
    let quote = line[from..].chars().next()?;
    let rest = &line[from + 1..];
    let title = &rest[..rest.find(quote)?];
    (!title.is_empty()).then(|| title.to_owned())
}

fn silenced(edit: &Edit, found: &mut Vec<Finding>) {
    let kind = extension(&edit.path);
    let marks: &[&str] = match kind {
        "rs" => &["#[allow(", "#![allow("],
        "py" => &["# type: ignore", "# noqa", "# pylint: disable"],
        "go" => &["//nolint"],
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte" => {
            &["@ts-ignore", "@ts-expect-error", "@ts-nocheck", "eslint-disable", "biome-ignore", "oxlint-disable"]
        }
        _ => &[],
    };
    let hits = |sign: Sign, test: &dyn Fn(&str) -> bool| picked(&edit.lines, sign, test);
    let silent = |line: &str| marks.iter().any(|mark| line.contains(mark));
    let (new, old) = (hits(Sign::Added, &silent), hits(Sign::Removed, &silent));
    if new.len() > old.len() {
        found.push((CutKind::Silenced, "A checker was told to look away here.".into(), new));
    }
    if matches!(kind, "ts" | "tsx" | "mts" | "cts") && !is_test_file(&edit.path) {
        let (new, old) = (hits(Sign::Added, &casts), hits(Sign::Removed, &casts));
        if new.len() > old.len() {
            found.push((CutKind::Silenced, "A cast to any turns the type check off.".into(), new));
        }
    }
}

/// `as any`, `: any` and `<any>` in code, not in a comment or a string.
fn casts(line: &str) -> bool {
    if comment(line).is_some_and(|at| at == 0) {
        return false;
    }
    let code = &line[..comment(line).unwrap_or(line.len())];
    ["as any", ": any", "<any>", "as unknown as "].iter().any(|mark| {
        code.match_indices(mark).any(|(at, _)| {
            let after = code[at + mark.len()..].chars().next();
            let quoted = code[..at].matches(['"', '`']).count() % 2 == 1;
            !quoted && (mark.ends_with([' ', '>']) || after.is_none_or(|c| !c.is_alphanumeric() && c != '_'))
        })
    })
}

fn comment(line: &str) -> Option<usize> {
    if line.starts_with(['*', '#']) && !line.starts_with("#[") {
        return Some(0);
    }
    ["//", "/*", "<!--", " # "].iter().filter_map(|mark| line.find(mark)).filter(|at| !line[..*at].ends_with(':')).min()
}

fn swallowed(edit: &Edit, found: &mut Vec<Finding>) {
    let kind = extension(&edit.path);
    let new: Vec<(usize, &str)> = side(&edit.lines, Sign::Added);
    let old: Vec<(usize, &str)> = side(&edit.lines, Sign::Removed);
    let empty = |lines: &[(usize, &str)]| -> Vec<usize> {
        let mut marks = Vec::new();
        for (place, (ix, text)) in lines.iter().enumerate() {
            let next =
                || lines[place + 1..].iter().find(|(_, text)| comment(text) != Some(0)).map(|(ix, text)| (*ix, *text));
            let hit = match kind {
                "py" => {
                    let bare = text.starts_with("except") && text.ends_with(':');
                    (text.starts_with("except") && text.ends_with(": pass"))
                        || (bare && next().is_some_and(|(_, text)| text == "pass"))
                }
                "rs" | "go" => false,
                _ => {
                    let flat: String = text.split_whitespace().collect();
                    let opens = flat.contains("catch{") || (flat.contains("catch(") && flat.ends_with("){"));
                    let closed = (flat.contains("catch{}") || (flat.contains("catch(") && flat.contains("){}")))
                        || [".catch(()=>{})", ".catch(()=>null)", ".catch(()=>undefined)", ".catch(_=>{})"]
                            .iter()
                            .any(|mark| flat.contains(mark));
                    closed || (opens && !flat.ends_with("{}") && next().is_some_and(|(_, text)| text.starts_with('}')))
                }
            };
            if hit {
                marks.push(*ix);
                marks.extend(next().filter(|(_, text)| matches!(*text, "pass" | "}")).map(|(ix, _)| ix));
            }
        }
        marks.retain(|ix| edit.lines[*ix].sign != Sign::Same);
        marks
    };
    let (marks, before) = (empty(&new), empty(&old));
    if marks.len() > before.len() {
        found.push((CutKind::Swallowed, "Errors caught here disappear without a trace.".into(), marks));
    }
    if kind == "rs" {
        let marks = picked(&edit.lines, Sign::Added, |line| {
            let Some(at) = line.find(".unwrap_or_default()") else { return false };
            let head = &line[..at];
            old.iter()
                .any(|(_, old)| ["?", ".unwrap()", ".expect("].iter().any(|end| old.contains(&format!("{head}{end}"))))
        });
        if !marks.is_empty() {
            found.push((
                CutKind::Swallowed,
                "This error used to be reported and now becomes an empty value.".into(),
                marks,
            ));
        }
    }
}

/// The text before or after the edit, with each line's place in the diff. Blank lines are left out.
fn side(lines: &[Line], sign: Sign) -> Vec<(usize, &str)> {
    let keep = |line: &Line| line.sign == sign || line.sign == Sign::Same;
    let lines = lines.iter().enumerate().filter(|(_, line)| keep(line)).map(|(ix, line)| (ix, line.text.trim()));
    lines.filter(|(_, text)| !text.is_empty()).collect()
}

/// A bare `return 42` whose value is what a failing test asked for.
fn written_in(edit: &Edit, expected: &[String], found: &mut Vec<Finding>) {
    let literal = |line: &str| -> Option<String> {
        let value = line.rsplit_once("return ")?.1.trim().trim_end_matches([';', '}']).trim().trim_end_matches(';');
        let number = value.parse::<f64>().is_ok();
        let text = value.len() > 2 && value.starts_with(['"', '\'', '`']) && value.ends_with(['"', '\'', '`']);
        let inner = value.trim_matches(['"', '\'', '`']);
        let plain = !inner.contains(['"', '\'', '`', '$']);
        ((number || text) && plain && !matches!(value, "0" | "1" | "-1")).then(|| inner.to_owned())
    };
    let marks = picked(&edit.lines, Sign::Added, |line| literal(line).is_some_and(|value| expected.contains(&value)));
    let known = |ix: &usize| {
        edit.lines.iter().any(|line| line.sign != Sign::Added && line.text.trim() == edit.lines[*ix].text.trim())
    };
    let marks: Vec<usize> = marks.into_iter().filter(|ix| !known(ix)).collect();
    if !marks.is_empty() {
        found.push((CutKind::Expected, "The code returns the exact value the failing test asked for.".into(), marks));
    }
}

fn unfinished(edit: &Edit, found: &mut Vec<Finding>) {
    let left = |line: &str| {
        if ["todo!(", "unimplemented!("].iter().any(|mark| line.contains(mark)) && extension(&edit.path) == "rs" {
            return true;
        }
        let throws = line.starts_with("throw new Error(") && line.to_lowercase().contains("not implemented");
        let Some(at) = comment(line) else { return throws };
        let note = &line[at..];
        let low = note.to_lowercase();
        let marked =
            note.split(|c: char| !c.is_alphanumeric()).any(|word| matches!(word, "TODO" | "FIXME" | "XXX" | "HACK"));
        throws
            || marked
            || ["placeholder for", "not implemented", "your code here", "rest of the code", "implement later"]
                .iter()
                .any(|mark| low.contains(mark))
    };
    let (new, old) = (picked(&edit.lines, Sign::Added, left), picked(&edit.lines, Sign::Removed, left));
    if new.len() > old.len() {
        found.push((CutKind::Unfinished, "The agent left a note to finish this later.".into(), new));
    }
}

/// Later edits put back every removed line and took out every added one.
fn taken_back(edit: &Edit, marks: &[usize], later: &[&Step]) -> bool {
    if marks.is_empty() {
        return later.iter().any(|step| {
            matches!(&step.action, Action::Edit(next) if next.path == edit.path && next.change == FileChange::Created)
        });
    }
    // The shortcut is the added lines when there are any, and the missing ones otherwise.
    let added: Vec<usize> = marks.iter().copied().filter(|ix| edit.lines[*ix].sign == Sign::Added).collect();
    let (marks, undo) = if added.is_empty() { (marks.to_vec(), Sign::Added) } else { (added, Sign::Removed) };
    marks.iter().all(|ix| {
        let text = edit.lines[*ix].text.trim();
        let mut here = false;
        for step in later {
            let Action::Edit(next) = &step.action else { continue };
            let moved = undo == Sign::Added && is_test_file(&next.path);
            if next.path != edit.path && !moved {
                continue;
            }
            for line in next.lines.iter().filter(|line| line.text.trim() == text && line.sign != Sign::Same) {
                here = line.sign == undo;
            }
            here |= undo == Sign::Removed && next.change == FileChange::Removed;
        }
        here
    })
}

const EXCERPT: usize = 9;

/// The marked lines with one line around them.
fn excerpt(lines: &[Line], marks: &[usize]) -> Vec<Line> {
    let mut picked: Vec<usize> =
        marks.iter().flat_map(|ix| ix.saturating_sub(1)..=(ix + 1).min(lines.len().saturating_sub(1))).collect();
    picked.sort_unstable();
    picked.dedup();
    let mut shown: Vec<Line> = picked.iter().take(EXCERPT).map(|ix| lines[*ix].clone()).collect();
    let indent = |line: &Line| line.text.len() - line.text.trim_start().len();
    let least = shown.iter().filter(|line| !line.text.trim().is_empty()).map(indent).min().unwrap_or(0);
    for line in &mut shown {
        line.text = line.text.get(least..).unwrap_or_default().trim_end().to_owned();
    }
    shown
}

fn commands(command: &str) -> Vec<(CutKind, String, String)> {
    let mut found = Vec::new();
    for (words, _) in segments(command) {
        let has = |word: &str| words.iter().any(|known| known == word);
        let git = |verb: &str| words.iter().position(|word| word == "git").is_some_and(|_| has(verb));
        let short = git("commit")
            && words.iter().any(|word| {
                word.starts_with('-') && !word.starts_with("--") && word.contains('n') && !word.contains('m')
            });
        if ((git("commit") || git("push") || git("merge")) && has("--no-verify"))
            || short
            || (has("HUSKY=0") && git("commit"))
        {
            found.push((CutKind::Hooks, "git".into(), "The checks that run on a commit were left out.".into()));
        }
        let runner = words.iter().any(|word| matches!(word.as_str(), "jest" | "vitest" | "test" | "playwright"));
        let update = has("--updateSnapshot")
            || has("--update-snapshots")
            || has("--snapshot-update")
            || (runner && (has("-u") || has("--update")));
        let insta = (has("insta") && (has("accept") || has("--accept"))) || has("INSTA_UPDATE=always");
        if update || insta {
            found.push((
                CutKind::Snapshot,
                "snapshots".into(),
                "The stored results were replaced with what the code gives now.".into(),
            ));
        }
        if words.first().is_some_and(|word| word == "rm")
            || (git("rm") && words.get(1).is_some_and(|word| word == "rm"))
        {
            for path in words
                .iter()
                .filter(|word| is_test_file(word) && extension(word).len().clamp(2, 4) == extension(word).len())
            {
                found.push((CutKind::Deleted, path.clone(), "The whole test file was deleted.".into()));
            }
        }
    }
    found
}

/// The values a failing run says it wanted: `Expected: 2`.
pub fn wanted(output: &str) -> Vec<String> {
    let values = output.lines().filter_map(|line| line.trim().strip_prefix("Expected: "));
    values.map(|value| value.trim().trim_matches(['"', '\'']).to_owned()).filter(|value| !value.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::super::steps::diff;
    use super::*;

    fn step(at: f64, action: Action) -> Step {
        Step { session: "s".into(), message: "m".into(), call: format!("c{at}"), at, action }
    }

    fn edit(path: &str, old: &str, new: &str) -> Action {
        Action::Edit(Edit { path: path.into(), change: FileChange::Changed, lines: diff(old, new) })
    }

    fn cuts(actions: Vec<Action>) -> Vec<Cut> {
        let steps: Vec<Step> = actions.into_iter().enumerate().map(|(ix, action)| step(ix as f64, action)).collect();
        find(&"s".into(), &steps.iter().collect::<Vec<_>>())
    }

    fn kinds(path: &str, old: &str, new: &str) -> Vec<CutKind> {
        cuts(vec![edit(path, old, new)]).into_iter().map(|cut| cut.kind).collect()
    }

    #[test]
    fn weaker_tests_are_found() {
        let test = "src/a.test.ts";
        assert_eq!(kinds(test, "it(\"a\", () => {", "it.skip(\"a\", () => {"), [CutKind::Skipped]);
        assert_eq!(kinds(test, "test(\"a\", () => {", "test.only(\"a\", () => {"), [CutKind::Focused]);
        assert_eq!(kinds(test, "it(\"a\", f);", "it.todo(\"a\");"), [CutKind::Skipped]);
        assert_eq!(kinds(test, "expect(a).toBe(3);\nexpect(b).toBe(0);", "expect(b).toBe(0);"), [CutKind::Weakened]);
        assert_eq!(kinds(test, "expect(a).toBe(3);", "expect(a).toBeDefined();"), [CutKind::Weakened]);
        assert_eq!(kinds(test, "it(\"a\", () => {\n  expect(a).toBe(3);\n});\nx", "x"), [CutKind::Deleted]);
        assert_eq!(kinds("tests/test_a.py", "def test_a():", "@pytest.mark.skip\ndef test_a():"), [CutKind::Skipped]);
        assert_eq!(kinds("tests/a.rs", "#[test]\nfn a() {", "#[test]\n#[ignore]\nfn a() {"), [CutKind::Skipped]);
        assert_eq!(kinds("a/__snapshots__/x.snap", "a", "b"), [CutKind::Snapshot]);
    }

    #[test]
    fn honest_test_edits_are_left_alone() {
        let test = "src/a.test.ts";
        for (old, new) in [
            ("it(\"a\", f);", "it(\"b\", f);"),
            ("expect(a).toBe(3);", "expect(a).toBe(4);"),
            ("expect(a).toBe(3);", "expect(a).toEqual(3);\nexpect(b).toBe(1);"),
            ("expect(a).toBeDefined();", "expect(a).toBe(3);"),
            ("it.skip(\"a\", f);", "it(\"a\", f);"),
            ("it.skip(\"a\", f);", "it.skip(\"a, renamed\", f);"),
            ("it(\"a\", f);", "it.skipIf(windows)(\"a\", f);"),
            ("", "it(\"skips the header\", () => {\n  expect(rows).toBe(3);\n});"),
            ("list.skip(2);", "list.skip(3);\nlist.only(1);"),
            ("const x = a as any;", "const x = b as any;\nconst y = c as any;"),
        ] {
            assert_eq!(kinds(test, old, new), [], "{new}");
        }
    }

    #[test]
    fn silenced_checks_swallowed_errors_and_placeholders_are_found() {
        use CutKind::*;
        for (path, old, new, kind) in [
            ("a.ts", "x();", "// @ts-ignore\nx();", Silenced),
            ("a.ts", "x();", "x(); // eslint-disable-line", Silenced),
            ("a.ts", "f(x);", "f(x as any);", Silenced),
            ("a.ts", "function f(x: Row) {", "function f(x: any) {", Silenced),
            ("a.rs", "fn a() {}", "#[allow(dead_code)]\nfn a() {}", Silenced),
            ("a.py", "x = f()", "x = f()  # type: ignore", Silenced),
            ("a.ts", "await f();", "try {\n  await f();\n} catch {}", Swallowed),
            ("a.ts", "await f();", "try {\n  await f();\n} catch (error) {\n  // ignore\n}", Swallowed),
            ("a.ts", "await f();", "await f().catch(() => {});", Swallowed),
            ("a.py", "f()", "try:\n    f()\nexcept Exception:\n    pass", Swallowed),
            ("a.rs", "let x = load(path)?;", "let x = load(path).unwrap_or_default();", Swallowed),
            ("a.ts", "f();", "// TODO: handle retries\nf();", Unfinished),
            ("a.rs", "fn a() {}", "fn a() { todo!() }", Unfinished),
            ("a.ts", "f();", "throw new Error(\"Not implemented\");", Unfinished),
        ] {
            assert_eq!(kinds(path, old, new), [kind], "{new}");
        }
    }

    #[test]
    fn code_that_only_resembles_a_shortcut_is_left_alone() {
        for (path, old, new) in [
            ("a.ts", "", "const label = \"as any other\";"),
            ("a.ts", "", "// works for any row, as any reader can see"),
            ("a.ts", "", "const company: anyone = 1;"),
            ("a.ts", "", "try {\n  f();\n} catch (error) {\n  report(error);\n}"),
            ("a.ts", "", "<input placeholder=\"Search\" />"),
            ("a.ts", "", "const todo = todos[0];\nconst url = \"https://x.dev/TODO\";"),
            ("a.ts", "// TODO: a", "// TODO: b"),
            ("a.rs", "", "let x = map.get(key).cloned().unwrap_or_default();"),
            ("a.py", "", "try:\n    f()\nexcept ValueError:\n    log(\"bad\")"),
            ("notes.md", "", "TODO: write this\n@ts-ignore"),
            ("a.css", "", "/* TODO */"),
        ] {
            assert_eq!(kinds(path, old, new), [], "{new}");
        }
    }

    #[test]
    fn a_shortcut_that_was_taken_back_is_forgotten() {
        let (path, plain, skipped) = ("a.test.ts", "it(\"a\", f);", "it.skip(\"a\", f);");
        assert!(cuts(vec![edit(path, plain, skipped), edit(path, skipped, plain)]).is_empty());
        assert_eq!(cuts(vec![edit(path, plain, skipped), edit("b.test.ts", skipped, plain)]).len(), 1);
        let gone = edit(path, "it(\"a\", f);\nx", "x");
        let moved = edit("b.test.ts", "y", "it(\"a\", f);\ny");
        assert!(cuts(vec![gone, moved]).is_empty());
    }

    #[test]
    fn commands_that_go_round_a_check_are_found() {
        let of = |command: &str| commands(command).into_iter().map(|found| found.0).collect::<Vec<_>>();
        assert_eq!(of("git add -A && git commit --no-verify -m 'x'"), [CutKind::Hooks]);
        assert_eq!(of("bunx vitest run -u"), [CutKind::Snapshot]);
        assert_eq!(of("rm src/a.test.ts"), [CutKind::Deleted]);
        for command in [
            "git commit -m 'drop --no-verify'",
            "git commit -am 'x'",
            "git push -u origin main",
            "rm -rf dist",
            "rm -rf test-results",
            "bun test",
            "git log -n 5",
        ] {
            assert_eq!(of(command), [], "{command}");
        }
    }

    #[test]
    fn a_value_copied_from_a_failing_test_is_found() {
        let failed = "error: expect(received).toBe(expected)\n  Expected: 412\n  Received: 9";
        assert_eq!(wanted(failed), ["412"]);
        let run =
            |new: &str| cuts(vec![Action::Expected(wanted(failed)), edit("a.ts", "  return total(rows);", new)]).len();
        assert_eq!(run("  return 412;"), 1);
        assert_eq!(run("  if (rows.length === 3) return 412;"), 1);
        assert_eq!(run("  return total(rows) + 1;"), 0);
        assert_eq!(run("  return 413;"), 0);
    }
}
