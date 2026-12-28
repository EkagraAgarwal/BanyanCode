//! Words, numbers and dates that can mean more than one thing.

use std::ops::Range;

use super::find::{Out, any_phrase, phrase};
use super::orders::{CHANGE, Order, has};
use super::read::{Reading, Sentence, chunks};
use super::{Fix, Kind};

pub fn units(out: &mut Out, reading: &Reading) {
    let time = [
        "timeout", "delay", "wait", "interval", "ttl", "expire", "expires", "expiry", "debounce", "throttle", "sleep",
        "poll",
    ];
    let length = ["width", "height", "padding", "margin", "gap", "radius", "font-size"];
    let bytes = ["upload", "filesize", "payload"];
    let link = [
        "to", "of", "is", "for", "at", "by", "a", "the", "after", "every", "limit", "size", "value", "from", "with",
        "max", "set", "in",
    ];
    let after = [
        "and",
        "or",
        "to",
        "for",
        "in",
        "on",
        "so",
        "but",
        "when",
        "then",
        "instead",
        "by",
        "from",
        "at",
        "if",
        "with",
        "because",
        "is",
        "as",
        "not",
        "please",
        "everywhere",
        "max",
        "maximum",
        "default",
        "while",
        "until",
        "between",
    ];
    let words = &reading.words;
    let mut found = 0;
    for (ix, word) in words.iter().enumerate() {
        if word.code || word.low == "0" || !word.low.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let bare = words.get(ix + 1).is_none_or(|next| next.after_break || has(&after, &next.low))
            || reading.sentences.iter().any(|sentence| sentence.words.end == ix + 1);
        if !bare {
            continue;
        }
        // The word the number belongs to, over words such as "to" and "of".
        let owner =
            words[..ix].iter().rev().take(4).find(|word| !has(&link, &word.low) && word.low.parse::<f64>().is_err());
        let Some(owner) = owner.filter(|owner| !owner.code) else { continue };
        let end = word.range.end;
        let add = |label: &str, unit: &str| Fix::put(label, end..end, unit);
        let (says, fixes) = if has(&time, &owner.low) {
            (
                "Seconds or milliseconds is not said, and one is a thousand times the other.",
                vec![add("Seconds", " seconds"), add("Milliseconds", " ms")],
            )
        } else if has(&length, &owner.low) {
            ("The unit is not said. An agent would have to pick one.", vec![add("Pixels", "px"), add("rem", "rem")])
        } else if has(&bytes, &owner.low) {
            ("The unit is not said. An agent would have to pick one.", vec![add("MB", " MB"), add("KB", " KB")])
        } else {
            continue;
        };
        out.add(Kind::Unit, owner.range.start..end, says, fixes);
        found += 1;
        if found == 3 {
            return;
        }
    }
}

struct Loose {
    words: &'static str,
    says: &'static str,
    /// What the fix writes after the words.
    blank: &'static str,
    /// Counts only inside an order.
    ordered: bool,
}

const LOOSE: &[Loose] = &[
    Loose {
        words: "etc",
        says: "The list goes on, but not here. An agent would make up the rest.",
        blank: "[what else]",
        ordered: false,
    },
    Loose {
        words: "and so on",
        says: "The list goes on, but not here. An agent would make up the rest.",
        blank: "[what else]",
        ordered: false,
    },
    Loose {
        words: "clean up",
        says: "What counts as clean is not said, so the change can grow in any direction.",
        blank: "[what exactly]",
        ordered: true,
    },
    Loose {
        words: "cleanup",
        says: "What counts as clean is not said, so the change can grow in any direction.",
        blank: "[what exactly]",
        ordered: true,
    },
    Loose {
        words: "better",
        says: "Better in what way is not said. Faster, clearer and prettier are different jobs.",
        blank: "[compared to what]",
        ordered: true,
    },
    Loose { words: "nicer", says: "What would make it nicer is not said.", blank: "[what exactly]", ordered: true },
    Loose { words: "some", says: "How many, and which, is left to the agent.", blank: "[which ones]", ordered: true },
    Loose { words: "a few", says: "How many, and which, is left to the agent.", blank: "[which ones]", ordered: true },
    Loose { words: "various", says: "Which ones is left to the agent.", blank: "[which ones]", ordered: true },
    Loose { words: "stuff", says: "What this covers is left to the agent.", blank: "[what exactly]", ordered: false },
    Loose { words: "things", says: "What this covers is left to the agent.", blank: "[what exactly]", ordered: true },
    Loose {
        words: "edge cases",
        says: "An agent would make up its own list of cases.",
        blank: "[in which cases]",
        ordered: true,
    },
    Loose { words: "properly", says: "What proper means here is not said.", blank: "[what exactly]", ordered: true },
    Loose { words: "correctly", says: "What correct means here is not said.", blank: "[what exactly]", ordered: true },
    Loose {
        words: "as needed",
        says: "When it is needed is left to the agent.",
        blank: "[in which cases]",
        ordered: false,
    },
    Loose {
        words: "if needed",
        says: "When it is needed is left to the agent.",
        blank: "[in which cases]",
        ordered: false,
    },
    Loose {
        words: "if necessary",
        says: "When it is needed is left to the agent.",
        blank: "[in which cases]",
        ordered: false,
    },
    Loose {
        words: "as appropriate",
        says: "What is appropriate is left to the agent.",
        blank: "[in which cases]",
        ordered: false,
    },
    Loose {
        words: "where appropriate",
        says: "What is appropriate is left to the agent.",
        blank: "[in which cases]",
        ordered: false,
    },
    Loose { words: "somehow", says: "The way to do it is left open.", blank: "[what exactly]", ordered: false },
    Loose {
        words: "user friendly",
        says: "What makes it easy to use is not said.",
        blank: "[what exactly]",
        ordered: false,
    },
    Loose {
        words: "user-friendly",
        says: "What makes it easy to use is not said.",
        blank: "[what exactly]",
        ordered: false,
    },
    Loose { words: "robust", says: "What it has to withstand is not said.", blank: "[in which cases]", ordered: false },
    Loose { words: "modern", says: "What modern means here is not said.", blank: "[what exactly]", ordered: true },
    Loose {
        words: "the bugs",
        says: "Which bugs is not said. An agent would go looking for some.",
        blank: "[which ones]",
        ordered: true,
    },
    Loose {
        words: "the issues",
        says: "Which issues is not said. An agent would go looking for some.",
        blank: "[which ones]",
        ordered: true,
    },
    Loose {
        words: "all bugs",
        says: "Which bugs is not said. An agent would go looking for some.",
        blank: "[which ones]",
        ordered: true,
    },
    Loose { words: "faster", says: "How fast is fast enough is not said.", blank: "[compared to what]", ordered: true },
];

pub fn vague(out: &mut Out, reading: &Reading, orders: &[Order]) {
    let mut found = 0;
    for loose in LOOSE {
        for sentence in &reading.sentences {
            let words = reading.of_sentence(sentence);
            let Some(range) = phrase(words, loose.words) else { continue };
            let next = words.iter().find(|word| word.range.start >= range.end);
            let follows = |list: &[&str]| next.is_some_and(|next| has(list, &next.low));
            let inside = orders
                .iter()
                .any(|order| order.change && order.range.start <= range.start && range.start < order.range.end);
            let clear = match loose.words {
                "better" | "faster" | "nicer" => follows(&["than", "by"]),
                // "Some of", "some users see": about what is, not what to make.
                "some" => {
                    let before = words.iter().rev().find(|word| word.range.end <= range.start);
                    follows(&["of"]) || !before.is_some_and(|word| has(CHANGE, &word.low))
                }
                "edge cases" | "things" | "clean up" => {
                    sentence.opens || follows(&["like", "such", "where", "when", "after"])
                }
                "modern" => !orders.iter().any(|order| has(&["make", "redesign", "restyle"], &order.verb)),
                _ => false,
            };
            let negated = words
                .iter()
                .rev()
                .filter(|word| word.range.end <= range.start)
                .take(3)
                .any(|word| has(&["don't", "not", "no", "doesn't", "isn't", "without", "never"], &word.low));
            // A number, a name or an example in the same sentence says it.
            let told = has(&["better", "faster", "clean up", "edge cases"], loose.words)
                && words.iter().any(|word| word.low.bytes().next().is_some_and(|b| b.is_ascii_digit()));
            if clear || negated || told || (loose.ordered && !inside) {
                continue;
            }
            // Already said once by an earlier fix.
            if out.text[range.end..].trim_start_matches(['.', ' ']).starts_with('[') {
                continue;
            }
            let fix = if loose.blank == "[what else]" {
                let end = range.end + usize::from(out.text[range.end..].starts_with('.'));
                Fix::put("Write out the rest", range.clone().start..end, loose.blank)
            } else {
                Fix::put("Say it here", range.end..range.end, format!(" {}", loose.blank))
            };
            out.add(Kind::Vague, range, loose.says, vec![fix]);
            found += 1;
            if found == 4 {
                return;
            }
            break;
        }
    }
}

pub fn look(out: &mut Out, reading: &Reading, orders: &[Order]) {
    let parts = [
        "button",
        "page",
        "modal",
        "dialog",
        "sidebar",
        "form",
        "screen",
        "dashboard",
        "dropdown",
        "menu",
        "tooltip",
        "banner",
        "toast",
        "panel",
        "card",
        "table",
        "layout",
        "popup",
        "wizard",
        "tab",
        "toolbar",
    ];
    let said = [
        "hover",
        "disabled",
        "empty",
        "loading",
        "selected",
        "focus",
        "focused",
        "pressed",
        "state",
        "states",
        "px",
        "rem",
        "width",
        "height",
        "screenshot",
        "mockup",
        "figma",
        "sketch",
        "picture",
        "image",
        "same",
        "like",
        "matches",
        "matching",
        "spinner",
        "skeleton",
        "left",
        "right",
        "above",
        "below",
        "under",
        "beside",
        "next",
        "top",
        "bottom",
        "test",
        "tests",
    ];
    let order = orders.iter().find(|order| {
        has(&["add", "create", "build", "design", "redesign", "restyle", "make", "implement"], &order.verb)
            && order.about.iter().any(|word| has(&parts, word))
    });
    let Some(order) = order else { return };
    let told = reading
        .words
        .iter()
        .any(|word| has(&said, &word.low) || [".png", ".jpg", "figma", "px"].iter().any(|end| word.low.ends_with(end)));
    if told || reading.words.len() > 60 {
        return;
    }
    let fix =
        out.append("List the states", "States: default [default], loading [loading], empty [empty], error [error].");
    out.add(
        Kind::Look,
        order.range.clone(),
        "No size, place or state is given. An agent would decide what it shows while loading, empty or failed.",
        vec![fix],
    );
}

pub fn mixed(out: &mut Out, reading: &Reading, question: &Sentence) {
    if any_phrase(&reading.words, &["first", "answer", "only answer", "before you", "no changes"]).is_some() {
        return;
    }
    let first = out.append("Answer, then change", "Answer the question first, then make the change.");
    let only = out.append("Only answer for now", "Answer the question only. Change nothing yet.");
    out.add(
        Kind::Mixed,
        question.range.clone(),
        "A question and a job in one. An agent may do the job and never answer, or answer and stop.",
        vec![first, only],
    );
}

pub fn dates(out: &mut Out, reading: &Reading) {
    let when = [
        "yesterday",
        "last week",
        "last month",
        "the other day",
        "recently",
        "this morning",
        "last night",
        "a while ago",
        "last time",
    ];
    let past = [
        "since",
        "broke",
        "worked",
        "started",
        "stopped",
        "merged",
        "changed",
        "deployed",
        "released",
        "added",
        "was",
        "were",
        "did",
        "removed",
        "introduced",
        "made",
        "wrote",
        "failing",
        "happened",
    ];
    for sentence in &reading.sentences {
        let words = reading.of_sentence(sentence);
        let Some(range) = any_phrase(words, &when) else { continue };
        if !words.iter().any(|word| has(&past, &word.low)) {
            continue;
        }
        let fix = Fix::put("Add the date", range.end..range.end, " [which date]");
        let says =
            "An agent looks through the history by date or commit. It would have to guess which change you mean.";
        return out.add(Kind::Date, range, says, vec![fix]);
    }
}

pub fn capitals(out: &mut Out, reading: &Reading) {
    let names = [
        "API", "SQL", "URL", "JSON", "HTTP", "HTTPS", "HTML", "CSS", "UI", "UX", "CLI", "PR", "CI", "ID", "PDF", "CSV",
        "XML", "AWS", "MCP", "SDK", "README", "TODO", "FIXME", "I", "A", "OAUTH", "JWT", "REST", "GPU", "CPU",
    ];
    for sentence in &reading.sentences {
        let mut run: Vec<Range<usize>> = Vec::new();
        let words: Vec<Range<usize>> = chunks(out.text, sentence.range.clone()).collect();
        for (ix, chunk) in words.iter().enumerate() {
            let raw = &out.text[chunk.clone()];
            let loud = raw.chars().any(char::is_alphabetic)
                && !raw.chars().any(|c| c.is_lowercase() || matches!(c, '_' | '/' | '`' | '='));
            if loud {
                run.push(chunk.clone());
            }
            if loud && ix + 1 < words.len() {
                continue;
            }
            let bare =
                |range: &Range<usize>| out.text[range.clone()].trim_matches(|c: char| !c.is_alphanumeric()).to_owned();
            let real = run.iter().filter(|range| !names.contains(&bare(range).as_str())).count();
            if real < 4 {
                run.clear();
                continue;
            }
            let start = run[0].start;
            let calm = run.iter().enumerate().map(|(ix, range)| {
                let word = &out.text[range.clone()];
                if names.contains(&bare(range).as_str()) {
                    return word.to_owned();
                }
                let low = word.to_lowercase();
                if ix > 0 || start != sentence.range.start {
                    return low;
                }
                let mut chars = low.chars();
                chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
            });
            let edits = run.iter().cloned().zip(calm).collect();
            let end = run[run.len() - 1].end;
            let says = "Capitals do not make an agent more careful. Saying what must not happen, and why, does.";
            return out.add(Kind::Capitals, start..end, says, vec![Fix { label: "Use small letters".into(), edits }]);
        }
    }
}
