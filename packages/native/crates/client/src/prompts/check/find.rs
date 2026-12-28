//! Runs every check, and holds the ones about what a draft names or leaves out.

use std::collections::HashSet;
use std::ops::Range;

use super::jobs::{contradictions, done, error_text, several_jobs, symptom, test};
use super::orders::{ASKING, CHANGE, FINITE, HOUSE, LEAD, LOOK, Order, STOP, has, is_question, orders};
use super::places::{Seen, named};
use super::read::{Reading, Word, lines};
use super::wording::{capitals, dates, look, mixed, units, vague};
use super::{Around, Asks, Finding, Fix, Kind, Report, secrets};
use crate::prompts::grouped;

pub fn all(text: &str, reading: &Reading, around: &Around) -> Report {
    let mut out = Out { text, findings: Vec::new() };
    find_secrets(&mut out);
    blanks(&mut out);
    files(&mut out, reading, around);
    paste(&mut out, reading);

    let orders = orders(reading);
    let changes = orders.iter().any(|order| order.change);
    let question = reading.sentences.iter().find(|sentence| is_question(reading, sentence));
    let symptom = symptom(reading);
    let asks = if changes || (symptom.is_some() && question.is_none()) { Asks::Change } else { Asks::Answer };

    // A short message in a running talk leans on what was said there.
    let words = reading.words.len();
    let follows = around.talking && words < 9;
    let pointed = !around.talking && pointer(&mut out, reading, &orders);
    capitals(&mut out, reading);
    if asks == Asks::Answer {
        return Report { asks, findings: out.findings };
    }
    contradictions(&mut out, reading, &orders);
    dates(&mut out, reading);
    units(&mut out, reading);
    if !follows {
        if let Some(symptom) = symptom {
            error_text(&mut out, reading, symptom);
        }
        if !pointed {
            place(&mut out, reading, &orders);
        }
        if !several_jobs(&mut out, reading, &orders) {
            let told = done(&mut out, reading, &orders);
            if !told {
                test(&mut out, reading, &orders);
            }
        }
    }
    vague(&mut out, reading, &orders);
    look(&mut out, reading, &orders);
    if let Some(question) = question.filter(|_| changes) {
        mixed(&mut out, reading, question);
    }
    Report { asks, findings: out.findings }
}

pub struct Out<'a> {
    pub text: &'a str,
    pub findings: Vec<Finding>,
}

impl Out<'_> {
    pub fn add(&mut self, kind: Kind, range: Range<usize>, says: impl Into<String>, fixes: Vec<Fix>) {
        let Some(quoted) = self.text.get(range.clone()) else { return };
        let line = lines(self.text).find(|line| range.start <= line.end).unwrap_or(0..self.text.len());
        let (quote, cut) = shorten(quoted.lines().next().unwrap_or_default(), 72);
        let before = self.text.get(line.start..range.start).unwrap_or_default();
        let after = if cut || range.end > line.end { "" } else { &self.text[range.end..line.end] };
        let (after, _) = shorten(after, 48);
        let count = before.chars().count();
        let before = if count > 32 {
            let tail: String = before.chars().skip(count - 30).collect();
            // Start at a whole word.
            format!("…{}", tail.split_once(' ').map_or(tail.as_str(), |(_, rest)| rest))
        } else {
            before.trim_start().to_owned()
        };
        let number = self.text[..range.start].bytes().filter(|b| *b == b'\n').count() + 1;
        self.findings.push(Finding { kind, range, line: number, before, quote, after, says: says.into(), fixes });
    }

    /// Adds a line at the end, as a paragraph of its own.
    pub fn append(&self, label: impl Into<String>, line: &str) -> Fix {
        let end = self.text.trim_end().len();
        Fix::put(label, end..self.text.len(), format!("\n\n{line}"))
    }
}

pub fn shorten(text: &str, most: usize) -> (String, bool) {
    if text.chars().count() <= most {
        return (text.to_owned(), false);
    }
    (text.chars().take(most - 1).chain(['…']).collect(), true)
}

/// The first place where these words stand one after the other, in the user's own words.
pub fn phrase(words: &[Word], wanted: &str) -> Option<Range<usize>> {
    let wanted: Vec<&str> = wanted.split(' ').collect();
    words
        .windows(wanted.len())
        .find(|run| run.iter().zip(&wanted).all(|(word, wanted)| !word.code && word.low == *wanted))
        .map(|run| run[0].range.start..run[run.len() - 1].range.end)
}

pub fn any_phrase(words: &[Word], list: &[&str]) -> Option<Range<usize>> {
    list.iter().filter_map(|wanted| phrase(words, wanted)).min_by_key(|range| range.start)
}

fn find_secrets(out: &mut Out) {
    let found = secrets::secrets(out.text);
    let Some(first) = found.first().cloned() else { return };
    let more = found.len() - 1;
    let says = match more {
        0 => "This looks like a real key or password. It would be sent to the model and kept in the session.".to_owned(),
        1 => "This and one more look like real keys or passwords. They would be sent to the model and kept in the session."
            .to_owned(),
        _ => format!(
            "This and {more} more look like real keys or passwords. They would be sent to the model and kept in the session."
        ),
    };
    let label = if more == 0 { "Blank it out" } else { "Blank them all out" };
    let fix =
        Fix { label: label.into(), edits: found.iter().map(|range| (range.clone(), "<removed>".into())).collect() };
    let shown = secrets::hint(&out.text[first.clone()]);
    out.add(Kind::Secret, first, says, vec![fix]);
    if let Some(finding) = out.findings.last_mut() {
        // The other secrets may stand on the same line.
        finding.quote = shown;
        finding.before = String::new();
        finding.after = String::new();
    }
}

/// Every blank that a fix leaves for the user, so that none is sent by mistake.
const BLANKS: &[&str] = &[
    "[file or folder]",
    "[what you can see or run]",
    "[command]",
    "[paste it here]",
    "[what happens]",
    "[what should happen]",
    "[name it]",
    "[which ones]",
    "[what else]",
    "[what exactly]",
    "[compared to what]",
    "[in which cases]",
    "[which date]",
    "[unit]",
    "[default]",
    "[loading]",
    "[empty]",
    "[error]",
    "[size]",
    "[what matters in it]",
];

fn blanks(out: &mut Out) {
    let mut found: Vec<Range<usize>> = Vec::new();
    for blank in BLANKS {
        found.extend(out.text.match_indices(blank).map(|(at, _)| at..at + blank.len()));
    }
    found.sort_by_key(|range| range.start);
    let Some(first) = found.first().cloned() else { return };
    let says = match found.len() {
        1 => "This blank is not filled in yet. Write over it, or take it out.".to_owned(),
        many => format!("This blank and {} more are not filled in yet. Write over them, or take them out.", many - 1),
    };
    // One line that a fix added goes as a whole.
    let line = lines(out.text).find(|line| line.start <= first.start && first.end <= line.end).unwrap_or(first.clone());
    let whole = &out.text[line.clone()];
    let added = ["Start in: ", "Done when: ", "Check: ", "What happens: ", "States: ", "What matters: "]
        .iter()
        .any(|start| whole.starts_with(start));
    let range = if added {
        let start = out.text[..line.start].trim_end().len();
        start..line.end
    } else {
        let start = out.text[..first.start].trim_end_matches(' ').len();
        start..first.end
    };
    let label = if added { "Take the line out" } else { "Take it out" };
    out.add(Kind::Blank, first, says, vec![Fix::put(label, range, "")]);
}

fn files(out: &mut Out, reading: &Reading, around: &Around) {
    let mut done = HashSet::new();
    for named in named(out.text, reading) {
        if named.new || !done.insert(named.path.to_lowercase()) {
            continue;
        }
        let swap = |path: &str| {
            let at = if out.text[named.range.clone()].starts_with('@') { "@" } else { "" };
            Fix::put(format!("Use {path}"), named.range.clone(), format!("{at}{path}"))
        };
        match around.files.get(&named.path) {
            None | Some(Seen::There) => {}
            Some(Seen::Several(all)) => {
                let says = format!("{} files have this name. An agent would have to pick one.", all.len());
                let fixes = all.iter().take(3).map(|path| swap(path)).collect();
                out.add(Kind::ManyFiles, named.range.clone(), says, fixes);
            }
            Some(Seen::Missing(near)) => {
                let says = match near {
                    Some(_) => "The project has no such file. An agent may make a new one, or guess which you mean.",
                    None => "The project has no such file, and none with a name like it. An agent may make a new one.",
                };
                let fixes = near.iter().map(|path| swap(path)).collect();
                out.add(Kind::MissingFile, named.range.clone(), says, fixes);
            }
        }
    }
}

fn paste(out: &mut Out, reading: &Reading) {
    let Some(range) = reading.pasted.iter().max_by_key(|range| range.len()).cloned() else { return };
    let block = &out.text[range.clone()];
    let all: Vec<Range<usize>> = lines(block).collect();
    if all.len() <= 150 && block.len() <= 12_000 {
        return;
    }
    let bad = ["error", "panic", "exception", "failed", "fatal", "traceback"];
    let says = format!(
        "{} pasted lines, about {} tokens. An agent has to find out which of them matter.",
        grouped(all.len()),
        grouped(block.chars().count().div_ceil(4))
    );
    let mut fixes = vec![out.append("Say what matters", "What matters: [what matters in it]")];
    let mut kept = 0;
    let keep: Vec<bool> = all
        .iter()
        .enumerate()
        .map(|(ix, line)| {
            let edge = ix < 25 || ix + 25 >= all.len();
            let low = block[line.clone()].to_lowercase();
            let told = !edge && kept < 60 && bad.iter().any(|word| low.contains(word));
            kept += usize::from(told);
            edge || told
        })
        .collect();
    let mut edits = Vec::new();
    let mut ix = 0;
    while ix < all.len() {
        if keep[ix] {
            ix += 1;
            continue;
        }
        let end = (ix..all.len()).find(|ix| keep[*ix]).unwrap_or(all.len());
        if end - ix > 3 {
            let from = range.start + all[ix].start;
            let to = range.start + all[end - 1].end;
            edits.push((from..to, format!("[{} lines left out]", end - ix)));
        }
        ix = end;
    }
    if !edits.is_empty() {
        fixes.push(Fix { label: "Keep the start, the end and the errors".into(), edits });
    }
    out.add(Kind::Paste, range, says, fixes);
}

/// "It" and its like at the start, with nothing they could stand for.
fn pointer(out: &mut Out, reading: &Reading, orders: &[Order]) -> bool {
    if !reading.pasted.is_empty() {
        return false;
    }
    let Some(sentence) = reading.sentences.first() else { return false };
    if sentence.opens {
        return false;
    }
    let words = reading.of_sentence(sentence);
    let points = ["it", "this", "that", "these", "those", "them", "they"];
    let empty = ["would", "looks", "seems", "is time", "takes", "turns", "appears", "could", "might"];
    let stands_alone = |ix: usize| {
        // "This function" names something, "this is slow" does not.
        let Some(next) = words.get(ix + 1) else { return true };
        let low = next.low.as_str();
        next.after_break
            || has(&["it", "them", "they"], &words[ix].low)
            || has(FINITE, low)
            || has(
                &["so", "to", "and", "in", "for", "with", "by", "when", "faster", "better", "again", "now", "up"],
                low,
            )
    };
    let found = words.iter().enumerate().take(6).find(|(ix, word)| {
        if word.code || !has(&points, &word.low) || !stands_alone(*ix) {
            return false;
        }
        let first = *ix == 0;
        let expletive = first && word.low == "it" && words.get(1).is_some_and(|next| has(&empty, &next.low));
        let after_verb = orders.iter().any(|order| {
            order.words.start == sentence.words.start && order.words.start + 1 == sentence.words.start + ix
        }) || (*ix > 0 && (has(CHANGE, &words[ix - 1].low) || has(LOOK, &words[ix - 1].low)))
            || (*ix > 0 && has(&["does", "is", "did", "do", "about", "with"], &words[ix - 1].low));
        // Something named before it, such as "the login page: make it faster".
        let named = words[..*ix].iter().any(|word| {
            word.code
                || (!has(LEAD, &word.low)
                    && !has(STOP, &word.low)
                    && !has(CHANGE, &word.low)
                    && !has(LOOK, &word.low)
                    && !has(ASKING, &word.low))
        });
        !expletive && !named && (first || after_verb)
    });
    let Some((_, word)) = found else { return false };
    // Named later in the draft: "Fix it. The button in src/a.ts …".
    if reading.words.iter().any(|word| word.code) {
        return false;
    }
    let says = format!("Nothing before this says what \"{}\" is. An agent sees only this text.", word.low);
    out.add(Kind::Pointer, word.range.clone(), says, vec![Fix::put("Name it", word.range.clone(), "[name it]")]);
    true
}

/// Parts of a program that can be searched for by name.
const PARTS: &[&str] = &[
    "page",
    "screen",
    "button",
    "component",
    "function",
    "method",
    "module",
    "endpoint",
    "endpoints",
    "route",
    "routes",
    "table",
    "sheet",
    "service",
    "class",
    "package",
    "crate",
    "folder",
    "directory",
    "dialog",
    "modal",
    "view",
    "menu",
    "sidebar",
    "header",
    "footer",
    "form",
    "tab",
    "api",
    "command",
    "cli",
    "script",
    "workflow",
    "pipeline",
    "job",
    "column",
    "schema",
    "migration",
    "hook",
    "store",
    "reducer",
    "worker",
    "queue",
    "readme",
    "changelog",
    "docs",
    "settings",
    "config",
    "dockerfile",
    "makefile",
    "tests",
    "test",
    "suite",
    "parser",
    "handler",
    "controller",
    "middleware",
    "plugin",
    "extension",
    "library",
    "dependency",
    "dependencies",
    "navbar",
    "toolbar",
    "panel",
    "chart",
    "list",
    "editor",
    "composer",
    "timeline",
    "branch",
    "repo",
    "repository",
    "ci",
    "banner",
    "toast",
    "tooltip",
    "field",
    "input",
    "dropdown",
    "icon",
    "logo",
    "theme",
    "homepage",
    "dashboard",
    "webhook",
    "cron",
];

fn place(out: &mut Out, reading: &Reading, orders: &[Order]) {
    let named = reading.words.iter().any(|word| word.code || has(PARTS, &word.low)) || !reading.pasted.is_empty();
    let house = orders.iter().any(|order| {
        has(HOUSE, &order.verb)
            || (has(&["create", "build", "write", "make"], &order.verb)
                && ["app", "project", "tool", "website", "game", "program"]
                    .iter()
                    .any(|new| order.about.contains(*new)))
            || has(&["install", "bump", "merge", "revert"], &order.verb)
    });
    if named || house {
        return;
    }
    let range = orders
        .iter()
        .find(|order| order.change)
        .map(|order| order.range.clone())
        .or_else(|| reading.sentences.first().map(|sentence| sentence.range.clone()));
    let Some(range) = range else { return };
    let fix = out.append("Add where to start", "Start in: [file or folder]");
    out.add(
        Kind::Place,
        range,
        "No file or part of the app is named. An agent would search the project and pick a place itself.",
        vec![fix],
    );
}
