//! What a job owes the agent: an end, a check, the error it is about, and no second job against it.

use std::collections::HashSet;
use std::ops::Range;

use super::find::{Out, any_phrase, shorten};
use super::orders::{CHANGE, HOUSE, Order, STOP, has, stem};
use super::read::Reading;
use super::{Fix, Kind};

pub const CHECKS: &[&str] = &[
    "test",
    "tests",
    "tested",
    "testing",
    "verify",
    "check",
    "lint",
    "typecheck",
    "type-check",
    "clippy",
    "screenshot",
    "screenshots",
    "benchmark",
    "coverage",
    "compile",
    "compiles",
    "ci",
    "reproduce",
    "repro",
];

/// Says what is true once the work is finished.
const OUTCOME: &[&str] = &[
    "so that",
    "so the",
    "so it",
    "so users",
    "should",
    "must",
    "until",
    "make sure",
    "ensure",
    "instead of",
    "done when",
    "expected",
    "expect",
    "at most",
    "at least",
    "under",
    "below",
    "above",
    "no longer",
    "without",
    "returns",
    "rather than",
    "whenever",
    "needs to",
    "need to",
    "only when",
    "acceptance",
];

/// Work without an end of its own.
const OPEN: &[&str] = &[
    "improve",
    "optimize",
    "optimise",
    "refactor",
    "clean",
    "simplify",
    "polish",
    "redesign",
    "restyle",
    "modernize",
    "modernise",
    "rework",
    "tidy",
    "speed",
    "rewrite",
    "tweak",
];

pub fn done(out: &mut Out, reading: &Reading, orders: &[Order]) -> bool {
    let told = any_phrase(&reading.words, OUTCOME).is_some()
        || reading.words.iter().any(|word| has(CHECKS, &word.low))
        || reading.words.iter().any(|word| !word.code && word.low.bytes().next().is_some_and(|b| b.is_ascii_digit()));
    let open = orders.iter().find(|order| {
        has(OPEN, &order.verb)
            || (order.verb == "make"
                && ["better", "faster", "nicer", "cleaner", "simpler", "smoother"]
                    .iter()
                    .any(|word| order.about.contains(*word)))
    });
    let Some(open) = open.filter(|_| !told) else { return false };
    let fixes = vec![
        out.append("Say when it is done", "Done when: [what you can see or run]"),
        out.append("Name a check", "Check: run [command] and fix what it reports."),
    ];
    out.add(
        Kind::Done,
        open.range.clone(),
        "This work has no end of its own. An agent stops when it thinks it is good enough.",
        fixes,
    );
    true
}

pub fn test(out: &mut Out, reading: &Reading, orders: &[Order]) {
    if reading.words.iter().any(|word| has(CHECKS, &word.low)) || any_phrase(&reading.words, &["done when"]).is_some() {
        return;
    }
    // A rename, a text or a look needs no test asked for.
    let light = [
        "typo",
        "comment",
        "readme",
        "docs",
        "documentation",
        "changelog",
        "wording",
        "copy",
        "text",
        "label",
        "color",
        "colour",
        "css",
        "padding",
        "margin",
        "icon",
        "title",
        "font",
        "spacing",
        "license",
        "gitignore",
        "heading",
    ];
    if reading
        .words
        .iter()
        .any(|word| has(&light, &word.low) || word.low.ends_with(".md") || word.low.ends_with(".css"))
    {
        return;
    }
    let real = [
        "add",
        "implement",
        "fix",
        "refactor",
        "migrate",
        "convert",
        "rewrite",
        "replace",
        "build",
        "support",
        "handle",
        "upgrade",
        "extract",
        "optimize",
        "optimise",
        "split",
        "integrate",
        "port",
        "introduce",
        "cache",
        "validate",
        "limit",
        "resolve",
        "repair",
        "debug",
    ];
    let Some(order) = orders.iter().find(|order| has(&real, &order.verb)) else { return };
    let fix = out.append("Name a check", "Check: run [command] and fix what it reports.");
    out.add(
        Kind::Test,
        order.range.clone(),
        "No test or check is named. An agent may stop before it knows that this works.",
        vec![fix],
    );
}

/// Where something is said to be broken.
pub fn symptom(reading: &Reading) -> Option<(Range<usize>, bool)> {
    let broken = [
        "doesn't work",
        "does not work",
        "not working",
        "isn't working",
        "stopped working",
        "is broken",
        "are broken",
        "is not working",
        "don't work",
        "won't work",
        "no longer works",
        "broke",
    ];
    let failing = [
        "an error",
        "the error",
        "errors out",
        "throws",
        "crashes",
        "crashing",
        "crashed",
        "crash",
        "exception",
        "panics",
        "a panic",
        "errors",
        "error",
    ];
    // "Error handling" and "an error message" are things to build, not things that went wrong.
    let built = [
        "handling",
        "handler",
        "message",
        "messages",
        "state",
        "states",
        "page",
        "boundary",
        "boundaries",
        "if",
        "when",
        "type",
        "types",
        "code",
        "codes",
        "toast",
        "banner",
        "class",
        "enum",
        "log",
        "logs",
        "logging",
        "reporting",
        "tracking",
        "to",
        "for",
        "text",
        "screen",
        "report",
        "reports",
    ];
    for sentence in &reading.sentences {
        let words = reading.of_sentence(sentence);
        for (ix, word) in words.iter().enumerate() {
            let here = |list: &[&str]| {
                list.iter().find_map(|wanted| {
                    let parts = wanted.split(' ').count();
                    let run = words.get(ix..ix + parts)?;
                    let same = run.iter().zip(wanted.split(' ')).all(|(word, wanted)| !word.code && word.low == wanted);
                    same.then(|| (word.range.start..run[parts - 1].range.end, ix + parts))
                })
            };
            if let Some((range, _)) = here(&broken) {
                return Some((range, false));
            }
            let Some((range, next)) = here(&failing) else { continue };
            let made = words.get(next).is_some_and(|word| has(&built, &word.low));
            let before: Vec<&str> = words[..ix].iter().rev().take(4).map(|word| word.low.as_str()).collect();
            // "Show an error", "return the error": the draft asks for it.
            let wished = before.iter().any(|word| {
                has(
                    &[
                        "show", "return", "throw", "log", "with", "on", "display", "add", "raise", "handle", "no",
                        "any", "all", "improve", "better", "custom", "input",
                    ],
                    word,
                )
            });
            if !made && !wished {
                return Some((range, true));
            }
        }
    }
    None
}

pub fn error_text(out: &mut Out, reading: &Reading, (range, error): (Range<usize>, bool)) {
    let long_quote = reading.words.iter().any(|word| {
        word.code && (word.low.contains("error") || word.low.contains("exception") || word.low.contains("panic"))
    });
    let quoted = out.text.matches(['"', '`', '“']).count() >= 2
        && out.text.split(['"', '`', '“', '”']).skip(1).step_by(2).any(|part| part.split_whitespace().count() >= 3);
    let status = reading.words.iter().any(|word| {
        word.low.len() == 3 && word.low.starts_with(['4', '5']) && word.low.bytes().all(|b| b.is_ascii_digit())
    });
    // "The error: cannot read property of undefined" has it in the open.
    let told = reading.sentences.iter().any(|sentence| {
        let rest = out.text.get(range.end..sentence.range.end).filter(|_| sentence.range.contains(&range.start));
        rest.and_then(|rest| rest.split_once(": ")).is_some_and(|(_, text)| text.split_whitespace().count() > 2)
    });
    if long_quote || quoted || status || told || !reading.pasted.is_empty() {
        return;
    }
    if error {
        let fix = out.append("Add its text", "The error says:\n```\n[paste it here]\n```");
        let says = "The error's own text is missing. An agent would have to make it happen again first.";
        return out.add(Kind::ErrorText, range, says, vec![fix]);
    }
    let described = ["instead", "but", "because", "when", "after", "shows", "returns", "says", "gives"];
    if reading.words.iter().filter(|word| has(&described, &word.low)).count() >= 2 {
        return;
    }
    let fix = out.append("Say what happens", "What happens: [what happens]. It should: [what should happen].");
    let says = "What goes wrong is not said. An agent would have to guess what you saw and what you expected.";
    out.add(Kind::ErrorText, range, says, vec![fix]);
}

pub fn several_jobs(out: &mut Out, reading: &Reading, orders: &[Order]) -> bool {
    let jobs: Vec<&Order> = orders
        .iter()
        .filter(|order| {
            order.change
                && !has(&["test", "make", "use", "set", "put", "stop"], &order.verb)
                && !has(HOUSE, &order.verb)
        })
        .filter(|order| !order.about.is_empty() && !order.about.iter().any(|word| has(CHECKS, word)))
        .collect();
    let mut groups: Vec<(HashSet<String>, Range<usize>)> = Vec::new();
    for job in jobs {
        let words = &reading.words[job.words.clone()];
        // "Then remove the old one" belongs to what came before.
        let leans = words.iter().any(|word| {
            has(&["it", "its", "them", "that", "this", "there", "they", "those", "these", "same", "old"], &word.low)
        });
        let known = groups.iter().position(|(about, _)| !about.is_disjoint(&job.about));
        match known.or_else(|| groups.len().checked_sub(1).filter(|_| leans)) {
            Some(ix) => groups[ix].0.extend(job.about.iter().cloned()),
            None => groups.push((job.about.clone(), job.range.clone())),
        }
    }
    let apart = [
        "unrelated",
        "separately",
        "by the way",
        "btw",
        "another thing",
        "while you're at it",
        "while you are at it",
        "one more thing",
    ];
    let split = any_phrase(&reading.words, &apart).is_some();
    if groups.len() < 3 && !(groups.len() == 2 && split) {
        return false;
    }
    // Under one heading or goal, a list of steps is one job.
    let steps = reading.sentences.iter().any(|sentence| sentence.opens);
    if steps && !split {
        return false;
    }
    let last = groups[groups.len() - 1].1.clone();
    let says = format!(
        "{} jobs that share nothing. An agent may mix them, or stop after the first. One prompt each works better.",
        count(groups.len())
    );
    let edits = groups
        .iter()
        .enumerate()
        .map(|(ix, (_, range))| {
            let start = clause_start(out.text, range.start);
            let gap = if ix == 0 && out.text[..start].trim().is_empty() { "" } else { "\n\n" };
            (start..range.start, format!("{gap}Job {}: ", ix + 1))
        })
        .collect();
    out.add(Kind::ManyJobs, last, says, vec![Fix { label: "Number the jobs".into(), edits }]);
    true
}

/// Steps back over "and then also" to the end of what comes before.
fn clause_start(text: &str, at: usize) -> usize {
    let mut start = at;
    loop {
        let before = text[..start].trim_end_matches([' ', ',', '\n']);
        let word = before.rsplit([' ', '\n', '.', ',']).next().unwrap_or_default();
        let low = word.to_lowercase();
        if word.is_empty() || !has(&["and", "then", "also", "please", "-", "*"], &low) {
            return before.len();
        }
        start = before.len() - word.len();
    }
}

fn count(number: usize) -> String {
    match number {
        2 => "Two".into(),
        3 => "Three".into(),
        4 => "Four".into(),
        5 => "Five".into(),
        _ => number.to_string(),
    }
}

/// "Don't touch the parser" next to "refactor the parser", and wishes such as quick and thorough.
pub fn contradictions(out: &mut Out, reading: &Reading, orders: &[Order]) {
    for sentence in &reading.sentences {
        let words = reading.of_sentence(sentence);
        for ix in 0..words.len() {
            let verb = match words[ix].low.as_str() {
                "don't" | "dont" | "never" => ix + 1,
                "not" if ix > 0 && has(&["do", "should", "must"], &words[ix - 1].low) => ix + 1,
                "without" => ix + 1,
                _ => continue,
            };
            let Some(first) = words.get(verb) else { continue };
            let low = match first.low.as_str() {
                "changing" | "touching" | "modifying" | "editing" => "change",
                "change" | "touch" | "modify" | "edit" | "alter" => "change",
                "adding" => "add",
                "removing" | "deleting" | "delete" => "remove",
                other if has(CHANGE, other) || has(HOUSE, other) => other,
                _ => continue,
            };
            let end = (verb + 1..words.len())
                .find(|at| {
                    words[*at].after_break
                        || has(
                            &[
                                "in", "of", "and", "but", "or", "when", "if", "while", "unless", "for", "yet",
                                "except", "until", "from", "on", "to", "so",
                            ],
                            &words[*at].low,
                        )
                })
                .unwrap_or(words.len());
            let limited = words.get(end).is_some_and(|word| {
                has(&["unless", "yet", "except", "until", "if", "when", "in", "for", "on", "from", "of"], &word.low)
            });
            let Some(kept) = words[verb + 1..end].iter().rev().find(|word| !has(STOP, &word.low)) else {
                continue;
            };
            let head = stem(&kept.low);
            let clash = orders.iter().find(|order| {
                if !order.change || order.words.start == sentence.words.start + verb {
                    return false;
                }
                let any = has(&["change"], low);
                let same = order.verb == low || (low == "remove" && order.verb == "delete");
                let object = reading.words[order.words.clone()][1..]
                    .iter()
                    .take_while(|word| {
                        word.range.start < words[ix].range.start || order.range.start > words[ix].range.start
                    })
                    .take_while(|word| {
                        !has(
                            &[
                                "in", "of", "for", "from", "so", "to", "with", "but", "on", "by", "using", "without",
                                "that",
                            ],
                            &word.low,
                        )
                    })
                    .filter(|word| !has(STOP, &word.low))
                    .last()
                    .map(|word| stem(&word.low));
                (any || same)
                    && !limited
                    && object.is_some_and(|object| {
                        object == head || object.ends_with(&format!("/{head}")) || head.ends_with(&format!("/{object}"))
                    })
            });
            let Some(order) = clash else { continue };
            let kept = out.text[words[ix].range.start..words[end - 1].range.end].to_owned();
            let wish_end =
                if order.range.contains(&words[ix].range.start) { words[ix].range.start } else { order.range.end };
            let wish = out.text[order.range.start..wish_end].trim_end_matches([' ', ',']).to_owned();
            let says =
                format!("The draft also says \"{}\". An agent can only follow one of the two.", shorten(&wish, 60).0);
            let mut fixes = Vec::new();
            let other = reading.sentences.iter().find(|sentence| sentence.words.contains(&order.words.start));
            if let Some(other) = other.filter(|other| other.range != sentence.range) {
                fixes.push(drop(out.text, format!("Drop \"{}\"", shorten(&kept, 28).0), sentence.range.clone()));
                fixes.push(drop(out.text, format!("Drop \"{}\"", shorten(&wish, 28).0), other.range.clone()));
            }

            return out.add(Kind::Contradiction, words[ix].range.start..words[end - 1].range.end, says, fixes);
        }
    }
    let quick = ["quick fix", "quickly", "keep it short", "minimal", "smallest", "quick"];
    let deep =
        ["thorough", "thoroughly", "comprehensive", "exhaustive", "in depth", "in-depth", "in detail", "from scratch"];
    let (Some(quick), Some(deep)) = (any_phrase(&reading.words, &quick), any_phrase(&reading.words, &deep)) else {
        return;
    };
    let (first, second) = if quick.start < deep.start { (quick, deep) } else { (deep, quick) };
    let says =
        format!("The draft also says \"{}\". An agent has to choose how much work this is worth.", &out.text[second]);
    let small = out.append("Keep it small", "Keep the change as small as it can be. Leave the rest for later.");
    let full = out.append("Be thorough", "Take the time this needs. Being complete matters more than being quick.");
    out.add(Kind::Contradiction, first, says, vec![small, full]);
}

/// Cuts a sentence out, with the space before it.
fn drop(text: &str, label: String, range: Range<usize>) -> Fix {
    let start = text[..range.start].trim_end_matches(' ').len();
    let end = if start == 0 || text[..start].ends_with('\n') {
        range.end + (text[range.end..].len() - text[range.end..].trim_start_matches(' ').len())
    } else {
        range.end
    };
    Fix::put(label, start..end, "")
}
