//! Turning one draft into several tasks, one for each agent.

use std::ops::Range;

use crate::model::Project;
use crate::prompts::{joined, slug};

/// More tasks than this are not taken: nobody reads that many before starting them.
pub const MOST: usize = 50;
/// From here on, the number of agents that would start at once is worth a warning.
pub const MANY: usize = 6;

const TITLE: usize = 60;
/// Files compared for each task. A pasted listing can name thousands.
const FILES: usize = 60;

/// One task as the draft words it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    pub title: String,
    /// The task's own words, without what every task shares.
    pub own: String,
    /// The whole prompt.
    pub text: String,
    /// Its box is ticked in the draft, so it needs no agent.
    pub done: bool,
    /// Something to know before starting it, such as a value that is missing.
    pub problem: Option<String>,
}

/// Where the tasks come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    List,
    Table,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    List,
    Headings,
    Lines,
    Table,
}

/// One way to cut the draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub kind: Kind,
    /// What the tasks came from, such as "4 bullets".
    pub label: String,
    /// Goes before every task. For a table, the draft with its blanks.
    pub shared: String,
    /// Goes after every task.
    pub ending: String,
    pub items: Vec<Item>,
    /// How many tasks were left out because there are more than [`MOST`].
    pub over: usize,
}

struct Line<'a> {
    text: &'a str,
    /// Inside a fenced block, or its fence: never the start of anything.
    code: bool,
}

struct Marker<'a> {
    indent: usize,
    rest: &'a str,
    done: bool,
}

fn lines(text: &str) -> Vec<Line<'_>> {
    let mut fence: Option<&str> = None;
    text.lines()
        .map(|text| {
            let start = text.trim_start();
            let mark = ["```", "~~~"].into_iter().find(|mark| start.starts_with(mark));
            let code = fence.is_some() || mark.is_some();
            match (fence, mark) {
                (None, Some(mark)) => fence = Some(mark),
                (Some(open), Some(mark)) if open == mark => fence = None,
                _ => {}
            }
            Line { text, code }
        })
        .collect()
}

fn indent(text: &str) -> usize {
    text.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// Reads `- text`, `* text`, `• text`, `1. text`, `2) text` and any of them with a check box.
fn marker(text: &str) -> Option<Marker<'_>> {
    let body = text.trim_start();
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    let after = if (1..=3).contains(&digits) {
        body[digits..].strip_prefix(['.', ')'])?
    } else {
        body.strip_prefix(['-', '*', '+', '•', '–'])?
    };
    let rest = after.trim_start();
    if rest.len() == after.len() || rest.is_empty() || (digits == 0 && rest.chars().all(|c| "-* ".contains(c))) {
        return None;
    }
    let indent = indent(text);
    let boxed = ["[ ]", "[x]", "[X]"].into_iter().find_map(|mark| Some((mark, rest.strip_prefix(mark)?)));
    match boxed {
        Some((mark, rest)) if rest.starts_with(char::is_whitespace) && !rest.trim().is_empty() => {
            Some(Marker { indent, rest: rest.trim_start(), done: mark != "[ ]" })
        }
        _ => Some(Marker { indent, rest, done: false }),
    }
}

/// The level and words of a `## heading`.
fn heading(line: &Line) -> Option<(usize, String)> {
    let level = line.text.bytes().take_while(|&b| b == b'#').count();
    if line.code || !(1..=6).contains(&level) || !line.text[level..].starts_with([' ', '\t']) {
        return None;
    }
    let words = line.text[level..].trim().trim_end_matches('#').trim_end();
    (!words.is_empty()).then(|| (level, words.to_owned()))
}

/// Drops up to `width` columns of leading space.
fn dedent(text: &str, width: usize) -> &str {
    let mut left = width;
    let cut = text.char_indices().find(|(_, c)| {
        let columns = if *c == '\t' { 4 } else { 1 };
        let stop = left == 0 || !c.is_whitespace();
        left = left.saturating_sub(columns);
        stop
    });
    cut.map_or("", |(ix, _)| &text[ix..])
}

fn together(lines: &[Line]) -> String {
    lines.iter().map(|line| line.text).collect::<Vec<_>>().join("\n").trim_matches('\n').trim_end().to_owned()
}

/// A short name made from the first line that says something.
pub fn title(text: &str) -> String {
    let first = text.lines().map(str::trim).find(|line| line.chars().any(char::is_alphanumeric)).unwrap_or_default();
    let first = first.trim_start_matches('#').trim().replace("**", "").replace('`', "");
    let named = first.split_once(": ").map(|(name, _)| name).filter(|name| (4..=TITLE).contains(&name.chars().count()));
    clip(named.unwrap_or(&first).trim_end_matches(['.', ':', ',', ';']), TITLE)
}

/// Cuts at a word where there is one.
pub fn clip(text: &str, most: usize) -> String {
    let Some((end, _)) = text.char_indices().nth(most) else { return text.to_owned() };
    let cut = &text[..end];
    let cut = cut.rsplit_once(' ').map(|(cut, _)| cut).filter(|cut| cut.chars().count() * 2 > most).unwrap_or(cut);
    format!("{}...", cut.trim_end_matches([' ', ',', '.', ';', ':']))
}

/// Every way this draft can be cut into two tasks or more, in the order of the draft.
pub fn plans(draft: &str) -> Vec<Plan> {
    let lines = lines(draft);
    let mut plans = lists(&lines);
    plans.extend(headings(&lines));
    if plans.is_empty() {
        plans.extend(rows_of_text(&lines));
    }
    plans
}

/// Which of [`plans`] is most likely meant.
pub fn guess(draft: &str, plans: &[Plan]) -> usize {
    let lists = plans.iter().filter(|plan| plan.kind == Kind::List).count();
    // Lists under several headings are details of them; one list under one heading is the list of tasks.
    let headed = plans.iter().position(|plan| plan.kind == Kind::Headings);
    if let Some(ix) = headed
        && lists != 1
    {
        return ix;
    }
    if lists < 2 {
        return 0;
    }
    // "Rules:" and "Notes:" come with a list too, so a list that a word for work announces goes first.
    let announced = plans.iter().position(|plan| {
        let last = plan.shared.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or_default().to_lowercase();
        plan.kind == Kind::List
            && ["task", "to do", "todo", "steps", "do these", "do this", "fix"].iter().any(|word| last.contains(word))
    });
    let boxed = lines(draft).iter().any(|line| !line.code && line.text.contains("[ ] "));
    announced
        .or_else(|| boxed.then(|| plans.iter().position(|plan| plan.label.contains("check box"))).flatten())
        .unwrap_or(0)
}

fn plan(kind: Kind, label: String, shared: String, ending: String, own: Vec<(String, String, bool)>) -> Option<Plan> {
    if own.len() < 2 {
        return None;
    }
    let over = own.len().saturating_sub(MOST);
    let items = own
        .into_iter()
        .take(MOST)
        .map(|(title, own, done)| {
            let text = joined(&joined(&shared, &own), &ending);
            Item { title, own, text, done, problem: None }
        })
        .collect();
    Some(Plan { kind, label, shared, ending, items, over })
}

fn lists(lines: &[Line]) -> Vec<Plan> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let Some(first) = (!lines[at].code).then(|| marker(lines[at].text)).flatten() else {
            at += 1;
            continue;
        };
        let (range, starts) = list_from(lines, at, first.indent);
        at = range.end;
        let mut boxes = 0;
        let own: Vec<_> = starts
            .iter()
            .enumerate()
            .filter_map(|(ix, &start)| {
                let end = starts.get(ix + 1).copied().unwrap_or(range.end);
                let item = marker(lines[start].text)?;
                boxes += usize::from(["[ ] ", "[x] ", "[X] "].iter().any(|mark| lines[start].text.contains(mark)));
                let mut own = item.rest.trim_end().to_owned();
                let nested = &lines[start + 1..end];
                let indents = nested.iter().filter(|line| !line.text.trim().is_empty()).map(|line| indent(line.text));
                // The nested lines move back together, so that they keep their shape.
                let back = indents.filter(|&indent| indent > item.indent).min().unwrap_or(0);
                for line in nested {
                    own.push('\n');
                    own.push_str(dedent(line.text, back));
                }
                let own = own.trim_end().to_owned();
                Some((title(&own), own, item.done))
            })
            .collect();
        let numbered = lines[range.start].text.trim_start().starts_with(|c: char| c.is_ascii_digit());
        let noun = match (boxes == own.len(), numbered) {
            (true, _) => "check boxes",
            (_, true) => "numbered items",
            _ => "bullets",
        };
        let label = format!("{} {noun}", own.len());
        found.extend(plan(Kind::List, label, together(&lines[..range.start]), together(&lines[range.end..]), own));
    }
    found
}

/// The list that starts at `start`: all of its lines, and where each of its own items starts.
fn list_from(lines: &[Line], start: usize, outer: usize) -> (Range<usize>, Vec<usize>) {
    let mut starts = vec![start];
    let mut end = start + 1;
    let mut gap = false;
    for (ix, line) in lines.iter().enumerate().skip(start + 1) {
        if line.text.trim().is_empty() && !line.code {
            gap = true;
            continue;
        }
        let item = (!line.code).then(|| marker(line.text)).flatten();
        let belongs = match &item {
            Some(item) if item.indent <= outer => {
                starts.push(ix);
                true
            }
            Some(_) => true,
            None => heading(line).is_none() && (indent(line.text) > outer || !gap),
        };
        // The lines of a fenced block keep the indent of its code, which says nothing.
        if !belongs && !(line.code && !gap) {
            break;
        }
        gap = false;
        end = ix + 1;
    }
    (start..end, starts)
}

/// One plan for each level that has a row of headings, the biggest headings first.
fn headings(lines: &[Line]) -> Vec<Plan> {
    let all: Vec<_> = lines.iter().enumerate().filter_map(|(ix, line)| Some((ix, heading(line)?))).collect();
    (1..=6).filter_map(|level| headings_at(lines, &all, level)).collect()
}

fn headings_at(lines: &[Line], all: &[(usize, (usize, String))], level: usize) -> Option<Plan> {
    let first = all.iter().position(|(_, (found, _))| *found == level)?;
    // A bigger heading closes the row of tasks.
    let end = all[first..].iter().find(|(_, (found, _))| *found < level).map_or(lines.len(), |(ix, _)| *ix);
    let tasks: Vec<_> = all[first..].iter().filter(|(ix, (found, _))| *found == level && *ix < end).collect();
    let own: Vec<_> = tasks
        .iter()
        .enumerate()
        .map(|(at, (ix, (_, words)))| {
            let stop = tasks.get(at + 1).map_or(end, |(next, _)| *next);
            (title(words), joined(words, &together(&lines[ix + 1..stop])), false)
        })
        .collect();
    let label = format!("{} headings", own.len());
    plan(Kind::Headings, label, together(&lines[..tasks.first()?.0]), together(&lines[end..]), own)
}

/// One task per line, for drafts with no list in them.
fn rows_of_text(lines: &[Line]) -> Option<Plan> {
    let mut blocks: Vec<Range<usize>> = Vec::new();
    let mut open = false;
    for (ix, line) in lines.iter().enumerate() {
        if line.text.trim().is_empty() && !line.code {
            open = false;
            continue;
        }
        // "Do these:" is what the lines after it share.
        let introduces = !line.code && line.text.trim_end().ends_with(':');
        match blocks.last_mut() {
            Some(block) if open => block.end = ix + 1,
            _ => blocks.push(ix..ix + 1),
        }
        open = !introduces;
    }
    let starts = |block: &Range<usize>| {
        let mut starts: Vec<usize> = Vec::new();
        for ix in block.clone() {
            if starts.is_empty() || !lines[ix].code {
                starts.push(ix);
            }
        }
        starts
    };
    let longest = blocks.iter().map(|block| starts(block).len()).max()?;
    let (range, starts) = if longest > 1 {
        let block = blocks.into_iter().find(|block| starts(block).len() == longest)?;
        (block.clone(), starts(&block))
    } else {
        let shared = blocks.iter().take_while(|block| lines[block.start].text.trim_end().ends_with(':')).count();
        let rest = &blocks[shared..];
        (rest.first()?.start..rest.last()?.end, rest.iter().map(|block| block.start).collect())
    };
    let own: Vec<_> = starts
        .iter()
        .enumerate()
        .map(|(at, &ix)| {
            let own = together(&lines[ix..starts.get(at + 1).copied().unwrap_or(range.end)]);
            (title(&own), own.trim_start().to_owned(), false)
        })
        .collect();
    let label = format!("{} lines", own.len());
    plan(Kind::Lines, label, together(&lines[..range.start]), together(&lines[range.end..]), own)
}

/// The names in `{{name}}`, each once, in order.
pub fn blanks(draft: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    walk(
        draft,
        |_| {},
        |name| {
            if !found.iter().any(|known| known == name) {
                found.push(name.to_owned());
            }
        },
    );
    found
}

fn walk<'a>(draft: &'a str, mut text: impl FnMut(&'a str), mut blank: impl FnMut(&'a str)) {
    let mut rest = draft;
    while let Some(start) = rest.find("{{") {
        let inside = &rest[start + 2..];
        let name = inside
            .find("}}")
            .map(|end| &inside[..end])
            .filter(|name| !name.trim().is_empty() && name.chars().count() <= 60 && !name.contains(['{', '}', '\n']));
        let Some(name) = name else {
            text(&rest[..start + 1]);
            rest = &rest[start + 1..];
            continue;
        };
        text(&rest[..start]);
        blank(name.trim());
        rest = &inside[name.len() + 2..];
    }
    text(rest);
}

/// Splits pasted rows into cells: tabs from a spreadsheet, or commas with quotes around cells that need them.
fn cells(values: &str, separator: char) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell) = (Vec::new(), Vec::new(), String::new());
    let mut quoted = false;
    let mut chars = values.chars().filter(|c| *c != '\r').peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' if quoted => quoted = false,
            '"' if cell.trim().is_empty() => {
                cell.clear();
                quoted = true;
            }
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            c if c == separator && !quoted => row.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    row.push(cell);
    rows.push(row);
    for row in &mut rows {
        for cell in row {
            *cell = cell.trim().to_owned();
        }
    }
    rows.retain(|row| row.iter().any(|cell| !cell.is_empty()));
    rows
}

/// One task for each row of values. A first row that names the blanks says which column is which.
pub fn table(draft: &str, values: &str) -> Plan {
    let blanks = blanks(draft);
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    let tabbed = values.contains('\t');
    let mut rows = if tabbed || blanks.len() > 1 {
        cells(values, if tabbed { '\t' } else { ',' })
    } else {
        values.lines().map(str::trim).filter(|line| !line.is_empty()).map(|line| vec![line.to_owned()]).collect()
    };
    let columns: Vec<Option<usize>> = match rows.first() {
        Some(first) if first.iter().any(|cell| blanks.iter().any(|blank| same(cell, blank))) => {
            let columns = blanks.iter().map(|blank| first.iter().position(|cell| same(cell, blank))).collect();
            rows.remove(0);
            columns
        }
        _ => (0..blanks.len()).map(Some).collect(),
    };
    let over = rows.len().saturating_sub(MOST);
    let items: Vec<_> = rows
        .into_iter()
        .take(MOST)
        .map(|row| {
            let value = |name: &str| {
                let column = columns[blanks.iter().position(|blank| blank == name)?]?;
                row.get(column).map(String::as_str).filter(|cell| !cell.is_empty())
            };
            let text = std::cell::RefCell::new(String::new());
            walk(
                draft.trim(),
                |plain| text.borrow_mut().push_str(plain),
                |name| match value(name) {
                    Some(value) => text.borrow_mut().push_str(value),
                    None => text.borrow_mut().push_str(&format!("{{{{{name}}}}}")),
                },
            );
            let missing: Vec<_> =
                blanks.iter().filter(|name| value(name).is_none()).map(|name| format!("\"{name}\"")).collect();
            let given: Vec<_> = blanks.iter().filter_map(|name| value(name)).collect();
            Item {
                title: title(&given.join(", ")),
                own: given.join("\n"),
                text: text.into_inner(),
                done: false,
                problem: (!missing.is_empty()).then(|| format!("No value for {}", missing.join(" and "))),
            }
        })
        .collect();
    let label = if items.len() == 1 { "1 row".to_owned() } else { format!("{} rows", items.len()) };
    Plan { kind: Kind::Table, label, shared: draft.trim().to_owned(), ending: String::new(), items, over }
}

const ENDINGS: &[&str] = &[
    "c", "cc", "cfg", "conf", "cpp", "cs", "css", "csv", "dart", "ex", "go", "gradle", "graphql", "h", "hpp", "html",
    "ini", "java", "js", "json", "jsx", "kt", "less", "lock", "lua", "md", "mdx", "mjs", "php", "prisma", "proto",
    "ps1", "py", "r", "rb", "rs", "scala", "scss", "sh", "sql", "svelte", "svg", "swift", "tf", "toml", "ts", "tsx",
    "txt", "vue", "xml", "yaml", "yml", "zig",
];

/// The files and folders a text names, with `/` between folders. Folders end in `/`.
pub fn files(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let breaks = |c: char| c.is_whitespace() || "\"'`()<>[],;|*".contains(c);
    for word in text.split(breaks) {
        if word.contains("://") || word.contains(['{', '}', '=']) {
            continue;
        }
        let word = word.trim_start_matches('@').trim_end_matches(['.', ':', '!', '?']).replace('\\', "/");
        let word = word.strip_prefix("./").unwrap_or(&word);
        // `src/main.rs:12:4` and `src/main.rs#L12` point into a file.
        let word = word.split('#').next().unwrap_or_default();
        let mut word = word;
        while let Some((path, line)) = word.rsplit_once(':')
            && !line.is_empty()
            && line.chars().all(|c| c.is_ascii_digit() || c == '-')
        {
            word = path;
        }
        let folder = word.ends_with('/') && word.chars().any(char::is_alphanumeric);
        let name = word.rsplit('/').next().unwrap_or_default();
        let file = name.rsplit_once('.').is_some_and(|(stem, ending)| {
            let known = ENDINGS.contains(&ending.to_lowercase().as_str());
            let likely = word.contains('/')
                && (1..=8).contains(&ending.chars().count())
                && ending.chars().all(char::is_alphanumeric)
                && ending.chars().any(char::is_alphabetic);
            (known || likely) && (stem.chars().any(char::is_alphanumeric) || stem.is_empty() && word.contains('/'))
        });
        if (file || folder) && !found.iter().any(|known| known == word) {
            found.push(word.to_owned());
        }
    }
    found
}

/// Whether two names can mean the same file, or a file and a folder it is in.
fn meets(a: &str, b: &str) -> bool {
    let inside = |file: &str, folder: &str| folder.ends_with('/') && file.starts_with(folder);
    let ends = |long: &str, short: &str| long.strip_suffix(short).is_some_and(|rest| rest.ends_with('/'));
    a == b || inside(a, b) || inside(b, a) || ends(a, b) || ends(b, a)
}

/// A file that several tasks name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overlap {
    pub file: String,
    /// Positions in what was asked about, in order.
    pub tasks: Vec<usize>,
}

/// Files named by more than one of these texts. `common` is what all of them share: its files are not a sign.
pub fn overlaps(texts: &[&str], common: &str) -> Vec<Overlap> {
    let common = files(common);
    let named: Vec<Vec<String>> = texts
        .iter()
        .map(|text| files(text).into_iter().filter(|file| !common.contains(file)).take(FILES).collect())
        .collect();
    let mut found: Vec<Overlap> = Vec::new();
    for file in named.iter().flatten() {
        let tasks: Vec<_> = (0..named.len()).filter(|&ix| named[ix].iter().any(|other| meets(file, other))).collect();
        // "src/a.ts" and "a.ts" are one file, which should be listed once, by its longer name.
        let known = found.iter_mut().find(|known| meets(&known.file, file) && known.tasks == tasks);
        match known {
            Some(known) if known.file.len() < file.len() => known.file.clone_from(file),
            Some(_) => {}
            None if tasks.len() > 1 => found.push(Overlap { file: file.clone(), tasks }),
            None => {}
        }
    }
    found
}

/// The words that make a task sound as if another one must be finished first.
pub fn waits(own: &str, ix: usize) -> Option<String> {
    let first = own.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let quote = |from: &str| clip(from.trim_end_matches(['.', ',', ':']), 40);
    let lower = first.to_lowercase();
    let word = lower.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
    // The first task has none before it, so only words that name something to wait for count there.
    let after: &[&str] = if ix == 0 {
        &["after", "once"]
    } else {
        &["after", "afterwards", "finally", "lastly", "next", "once", "then"]
    };
    if after.contains(&word) {
        let start = first.split([',', '.', ':']).next().unwrap_or(first);
        return Some(quote(start));
    }
    let text = own.to_lowercase();
    let phrases = [
        "after that",
        "after the other",
        "after the previous",
        "depends on the",
        "once that is",
        "once the other",
        "once the previous",
        "the previous step",
        "the previous task",
        "the step above",
        "the task above",
        "when that is done",
        "when the others",
    ];
    if let Some(phrase) = phrases.into_iter().find(|phrase| text.contains(phrase)) {
        return Some(phrase.to_owned());
    }
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    words
        .windows(3)
        .find(|words| {
            matches!(words[0], "after" | "from" | "on" | "once" | "with")
                && matches!(words[1], "step" | "task")
                && words[2].parse::<usize>().is_ok_and(|number| number != ix + 1)
        })
        .map(|words| words.join(" "))
}

/// The git project that worktrees can be made in, or why there is none.
pub fn project<'a>(projects: &'a [Project], open: Option<&str>, directory: &str) -> Result<&'a Project, &'static str> {
    let plain = |path: &str| path.replace('\\', "/").trim_end_matches('/').to_owned();
    let folder = plain(directory);
    let known = open.and_then(|id| projects.iter().find(|project| project.id == id)).or_else(|| {
        projects
            .iter()
            .filter(|project| {
                let root = plain(&project.canonical);
                !root.is_empty() && (folder == root || folder.starts_with(&format!("{root}/")))
            })
            .max_by_key(|project| project.canonical.len())
    });
    match known {
        Some(project) if project.vcs.as_deref() == Some("git") => Ok(project),
        Some(_) => Err("A worktree needs a git project, and this folder is not one."),
        None => Err("A worktree needs a git project, and this folder is not a known project."),
    }
}

/// A folder name for a task's worktree. The server adds a number when it is taken.
pub fn folder_name(title: &str) -> String {
    let name: String = slug(title).chars().filter(|c| c.is_ascii()).take(40).collect();
    let name = name.trim_matches('-');
    if name.is_empty() { "task".to_owned() } else { name.to_owned() }
}

/// What to do about texts that were changed by hand when the draft gives new tasks.
/// For each new item: the old one it stands for, if any.
pub fn carried(old: &[Item], new: &[Item]) -> Vec<Option<usize>> {
    let mut left: Vec<Option<usize>> = (0..old.len()).map(Some).collect();
    let mut found: Vec<Option<usize>> = new
        .iter()
        .map(|item| {
            let ix = left.iter().position(|ix| ix.is_some_and(|ix| old[ix].own == item.own))?;
            left[ix].take()
        })
        .collect();
    if old.len() == new.len() {
        for (ix, slot) in found.iter_mut().enumerate() {
            if slot.is_none() {
                *slot = left[ix].take();
            }
        }
    }
    found
}
