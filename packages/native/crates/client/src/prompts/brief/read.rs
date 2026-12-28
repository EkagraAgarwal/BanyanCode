//! Reads a prompt that was written by hand back into the parts of a brief.
//!
//! Nothing is thrown away: what fits no part stays in the goal.

use super::{Brief, Check, Section, is_path, line, push_line, text};

/// What the lines under a heading or an opening line belong to.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// Text without a heading: each paragraph is looked at by itself.
    Free,
    /// A heading said so, until the next heading.
    Titled(Section),
    /// A line such as "Test these:" said so, until its list ends.
    Listed(Section),
    /// The list under a bare "Do not:".
    Never,
}

/// Parts by their headings where there are any, otherwise by how the sentences start.
pub fn read(draft: &str) -> Brief {
    let mut brief = Brief::default();
    let mut place = Place::Free;
    // The line that opened a list, put back when no list follows.
    let mut opened = false;
    let mut fenced = false;
    let mut blank = true;
    let lines: Vec<&str> = draft.lines().map(str::trim_end).collect();
    for (ix, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            fenced = !fenced;
            if place != Place::Titled(Section::Checks) {
                push_line(story(&mut brief, place), raw);
            }
            continue;
        }
        if fenced {
            if place == Place::Titled(Section::Checks) {
                if !trimmed.is_empty() && !trimmed.starts_with('#') {
                    brief.checks.push(Check::run(trimmed));
                }
            } else {
                push_line(story(&mut brief, place), raw);
            }
            continue;
        }
        if trimmed.is_empty() {
            push_line(story(&mut brief, place), "");
            blank = true;
            continue;
        }
        let starts = std::mem::replace(&mut blank, false);
        if let Some(title) = heading(trimmed) {
            opened = false;
            match titled(title) {
                Some(section) => place = Place::Titled(section),
                None if trimmed.starts_with('#') => {
                    place = Place::Free;
                    push_line(&mut brief.goal, raw);
                    continue;
                }
                None => {}
            }
            if titled(title).is_some() {
                continue;
            }
        }
        if Section::ALL.into_iter().any(|section| section.lead() == Some(trimmed)) {
            continue;
        }
        if let Some(item) = bullet(trimmed) {
            opened = true;
            match place {
                Place::Titled(section) | Place::Listed(section) => put(&mut brief, section, item, raw),
                Place::Never => {
                    let (section, item) = never(item);
                    put(&mut brief, section, &item, raw);
                }
                Place::Free => match sorted(item) {
                    Some((section, item)) => put(&mut brief, section, &item, raw),
                    None => push_line(&mut brief.goal, raw),
                },
            }
            continue;
        }
        if let Place::Titled(section) = place {
            put(&mut brief, section, trimmed, raw);
            continue;
        }
        if matches!(place, Place::Listed(_) | Place::Never) && opened {
            place = Place::Free;
        }
        let listed = lines[ix + 1..]
            .iter()
            .find(|line| !line.trim().is_empty())
            .is_some_and(|line| bullet(line.trim()).is_some());
        // The first sentence says what to do, even when it has a list below it.
        let may_open = !brief.goal.trim().is_empty() || trimmed.split_whitespace().count() <= 4;
        if listed
            && may_open
            && let Some(next) = opening(trimmed)
        {
            place = next;
            opened = false;
            continue;
        }
        let ends = lines.get(ix + 1).is_none_or(|line| line.trim().is_empty() || bullet(line.trim()).is_some());
        if starts
            && ends
            && !brief.goal.trim().is_empty()
            && let Some((section, item)) = sorted(trimmed)
        {
            put(&mut brief, section, &item, raw);
            continue;
        }
        push_line(&mut brief.goal, raw);
    }
    brief.goal = squeezed(&brief.goal);
    brief.why = squeezed(&brief.why);
    brief
}

/// Where running text goes: only two parts hold more than a list.
fn story(brief: &mut Brief, place: Place) -> &mut String {
    if place == Place::Titled(Section::Why) { &mut brief.why } else { &mut brief.goal }
}

fn put(brief: &mut Brief, section: Section, item: &str, raw: &str) {
    match section {
        Section::Goal => push_line(&mut brief.goal, raw),
        Section::Why => push_line(&mut brief.why, raw),
        Section::Checks => {
            let check = check(item);
            if !check.text.is_empty() {
                brief.checks.push(check);
            }
        }
        list => {
            let item = line(unmarked(item));
            if let Some(list) = brief.list_mut(list)
                && !item.is_empty()
            {
                list.push(item);
            }
        }
    }
}

/// Text without runs of blank lines, which lists taken out of it leave behind.
fn squeezed(written: &str) -> String {
    let mut out = String::new();
    let mut blank = false;
    for row in text(written).lines() {
        if row.is_empty() && blank {
            continue;
        }
        blank = row.is_empty();
        push_line(&mut out, row);
    }
    out.trim_end().to_owned()
}

/// "- x", "* x", "1. x" and "- [ ] x" without their mark.
fn bullet(line: &str) -> Option<&str> {
    let item = ["- ", "* ", "+ ", "• "].into_iter().find_map(|mark| line.strip_prefix(mark)).or_else(|| {
        let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
        let numbered = rest.len() < line.len() && line.len() - rest.len() <= 3;
        numbered.then(|| rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))).flatten()
    })?;
    let item = item.trim_start();
    Some(["[ ] ", "[x] ", "[X] "].into_iter().find_map(|mark| item.strip_prefix(mark)).unwrap_or(item).trim())
}

/// The words of a heading: "## Goal", "**Goal**", "Goal:".
fn heading(line: &str) -> Option<&str> {
    let words = line.trim_start_matches('#');
    if words.len() < line.len() && line.len() - words.len() <= 6 && words.starts_with(' ') {
        return Some(words.trim());
    }
    let bold = line.strip_prefix("**").and_then(|line| line.trim_end_matches(':').strip_suffix("**"));
    bold.or_else(|| line.strip_suffix(':')).map(str::trim)
}

fn titled(title: &str) -> Option<Section> {
    let title: String = title
        .chars()
        .filter(|c| !matches!(c, '*' | '_' | ':' | '`'))
        .map(|c| if c == '’' { '\'' } else { c })
        .collect::<String>()
        .to_lowercase();
    match line(&title).as_str() {
        "goal" | "task" | "the task" | "brief" | "objective" | "what i want" | "what to do" | "prompt" => {
            Some(Section::Goal)
        }
        "why it matters" | "why" | "background" | "reason" | "context" | "motivation" => Some(Section::Why),
        "where to work" | "where" | "files" | "folders" | "files and folders" | "relevant files" | "places"
        | "where to look" | "start here" => Some(Section::Where),
        "what must not change"
        | "must not change"
        | "do not change"
        | "don't change"
        | "do not touch"
        | "don't touch"
        | "leave alone"
        | "keep"
        | "out of scope" => Some(Section::Keep),
        "limits" | "constraints" | "rules" | "requirements" => Some(Section::Limits),
        "when to stop and ask"
        | "stop and ask"
        | "stop and ask me"
        | "ask me"
        | "ask first"
        | "when to ask"
        | "ask me first"
        | "ask before" => Some(Section::Ask),
        "how to check it is done"
        | "how to check"
        | "checks"
        | "check"
        | "tests"
        | "test"
        | "testing"
        | "done when"
        | "definition of done"
        | "acceptance criteria"
        | "acceptance"
        | "verification"
        | "verify" => Some(Section::Checks),
        _ => None,
    }
}

/// What the list below this line is about.
fn opening(written: &str) -> Option<Place> {
    let lower = written.to_lowercase().replace('’', "'");
    let words: Vec<&str> = lower.split(|c: char| !(c.is_alphanumeric() || c == '\'')).collect();
    let has = |wanted: &[&str]| words.iter().any(|word| wanted.contains(word));
    if has(&["don't", "dont", "never", "avoid"]) || lower.contains("do not") || lower.contains("must not") {
        let still = has(&["touch", "change", "modify", "edit", "alter"]);
        return Some(if still { Place::Listed(Section::Keep) } else { Place::Never });
    }
    let section = if has(&["leave", "unchanged"]) {
        Section::Keep
    } else if has(&["ask"]) || lower.starts_with("stop") {
        Section::Ask
    } else if has(&["test", "tests", "check", "checks", "verify", "done", "finished", "acceptance", "works"]) {
        Section::Checks
    } else if has(&["limit", "limits", "constraints", "constraint", "rules", "only"]) {
        Section::Limits
    } else if has(&["files", "file", "folder", "folders", "where"]) || lower.starts_with("look ") {
        Section::Where
    } else {
        return None;
    };
    Some(Place::Listed(section))
}

/// The part a sentence belongs to by itself, and what it says there.
fn sorted(item: &str) -> Option<(Section, String)> {
    let plain = item.replace('’', "'");
    let lower = plain.to_lowercase();
    let starts = |heads: &[&str]| heads.iter().any(|head| lower.starts_with(head));
    if let Some(rest) = after(&plain, &["don't ", "do not ", "dont ", "never "]) {
        let (section, rest) = never(rest);
        let item = if section == Section::Keep { rest } else { item.to_owned() };
        return Some((section, item));
    }
    if starts(&["ask me", "ask before", "ask first", "stop and ask", "stop if", "check with me"]) {
        return Some((Section::Ask, item.to_owned()));
    }
    if starts(&["leave "]) {
        return Some((Section::Keep, item.to_owned()));
    }
    if check(item).run
        || starts(&[
            "make sure",
            "check that",
            "verify ",
            "confirm ",
            "all tests",
            "the tests ",
            "tests pass",
            "run the",
        ])
    {
        return Some((Section::Checks, item.to_owned()));
    }
    if starts(&["only ", "no new ", "no more than", "at most ", "use only", "keep it under", "stay within"]) {
        return Some((Section::Limits, item.to_owned()));
    }
    if starts(&["because ", "this matters"]) {
        return Some((Section::Why, item.to_owned()));
    }
    is_path(unmarked(item)).then(|| (Section::Where, unmarked(item).to_owned()))
}

/// "touch the parser" is about a thing to leave alone, anything else is a limit.
fn never(rest: &str) -> (Section, String) {
    if let Some(thing) = after(rest, &["touch ", "change ", "modify ", "edit ", "alter "]) {
        return (Section::Keep, thing.trim_end_matches('.').to_owned());
    }
    let mut letters = rest.chars();
    let rest = letters.next().map(|first| format!("{}{}", first.to_lowercase(), letters.as_str())).unwrap_or_default();
    (Section::Limits, format!("Do not {rest}"))
}

fn after<'a>(text: &'a str, heads: &[&str]) -> Option<&'a str> {
    heads.iter().find_map(|head| {
        let start = text.get(..head.len())?;
        start.eq_ignore_ascii_case(head).then(|| text[head.len()..].trim())
    })
}

/// The text of a code span when the whole text is one.
fn unmarked(item: &str) -> &str {
    let item = item.trim();
    let inner = |mark: &str| item.strip_prefix(mark)?.strip_suffix(mark).map(str::trim);
    inner("``")
        .or_else(|| inner("`").filter(|inner| !inner.contains('`')))
        .filter(|inner| !inner.is_empty())
        .unwrap_or(item)
}

/// A check, and whether it is a command.
fn check(item: &str) -> Check {
    let item = item.trim();
    let item = item.strip_suffix("It has to pass.").map_or(item, str::trim);
    let bare = item.trim_end_matches('.');
    let rest = after(bare, &["run "]).unwrap_or(bare);
    let command = unmarked(rest);
    if command.len() < rest.len() || is_command(rest) {
        return Check::run(line(command));
    }
    Check::look(line(item))
}

/// Starts with a tool people run checks with. Words that are also plain English need a second word that settles it.
pub fn is_command(text: &str) -> bool {
    let mut words = text.split_whitespace();
    let (Some(tool), next) = (words.next(), words.next()) else { return false };
    if tool.starts_with("./") {
        return true;
    }
    let Some(next) = next else {
        return matches!(tool, "pytest" | "ctest" | "tox" | "eslint" | "tsc" | "ruff" | "mypy");
    };
    match tool {
        "cargo" | "npm" | "npx" | "bun" | "bunx" | "pnpm" | "yarn" | "deno" | "pytest" | "python" | "python3"
        | "uv" | "dotnet" | "gradle" | "mvn" | "ctest" | "cmake" | "docker" | "git" | "tsc" | "eslint" | "ruff" => true,
        "go" | "make" | "just" | "node" => {
            matches!(next, "test" | "tests" | "build" | "vet" | "run" | "lint" | "check" | "fmt")
                || next.starts_with('-')
        }
        _ => false,
    }
}
