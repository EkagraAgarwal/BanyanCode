//! Finds what a draft asks for: the clauses that begin with an order.

use std::collections::HashSet;
use std::ops::Range;

use super::read::{Reading, Sentence};

/// Verbs that change the project.
pub const CHANGE: &[&str] = &[
    "add",
    "fix",
    "make",
    "change",
    "update",
    "refactor",
    "remove",
    "delete",
    "implement",
    "create",
    "write",
    "build",
    "rename",
    "move",
    "replace",
    "convert",
    "migrate",
    "upgrade",
    "downgrade",
    "clean",
    "improve",
    "optimize",
    "optimise",
    "speed",
    "support",
    "handle",
    "simplify",
    "polish",
    "redesign",
    "restyle",
    "rewrite",
    "rework",
    "extract",
    "split",
    "merge",
    "port",
    "introduce",
    "enable",
    "disable",
    "drop",
    "set",
    "increase",
    "decrease",
    "reduce",
    "raise",
    "lower",
    "limit",
    "cache",
    "wire",
    "hook",
    "integrate",
    "install",
    "bump",
    "expose",
    "allow",
    "prevent",
    "stop",
    "show",
    "hide",
    "sort",
    "validate",
    "document",
    "tidy",
    "modernize",
    "modernise",
    "style",
    "adjust",
    "tweak",
    "align",
    "center",
    "deduplicate",
    "inline",
    "revert",
    "restore",
    "use",
    "switch",
    "put",
    "turn",
    "configure",
    "test",
    "log",
    "translate",
    "finish",
    "complete",
    "resolve",
    "repair",
    "patch",
    "solve",
    "debug",
];

/// Work on the repository itself: no place in the code to name, and it is done when it is done.
pub const HOUSE: &[&str] = &["run", "commit", "push", "deploy", "release", "publish", "rebase", "tag", "start", "open"];

/// Verbs that want an answer.
pub const LOOK: &[&str] = &[
    "explain",
    "find",
    "look",
    "check",
    "review",
    "investigate",
    "list",
    "describe",
    "compare",
    "tell",
    "summarize",
    "summarise",
    "read",
    "search",
    "analyze",
    "analyse",
    "study",
    "figure",
    "trace",
    "walk",
    "count",
    "research",
    "suggest",
    "propose",
    "plan",
    "think",
    "verify",
    "confirm",
    "ask",
    "outline",
    "audit",
];

pub const ASKING: &[&str] = &[
    "why", "how", "what", "where", "when", "which", "who", "is", "are", "does", "do", "did", "should", "shall", "has",
    "have", "was", "were", "whose", "am",
];

/// Said before the verb without changing the order.
pub const LEAD: &[&str] = &[
    "please",
    "can",
    "could",
    "would",
    "will",
    "you",
    "i",
    "we",
    "want",
    "need",
    "to",
    "like",
    "i'd",
    "i'll",
    "we'll",
    "let's",
    "lets",
    "just",
    "now",
    "then",
    "also",
    "and",
    "next",
    "finally",
    "first",
    "second",
    "third",
    "lastly",
    "so",
    "ok",
    "okay",
    "hey",
    "hi",
    "hello",
    "kindly",
    "should",
    "must",
    "help",
    "me",
    "us",
    "go",
    "ahead",
    "try",
    "but",
    "additionally",
    "afterwards",
    "after",
    "that",
    "quickly",
    "maybe",
    "claude",
    "agent",
    "yes",
    "there",
];

pub const STOP: &[&str] = &[
    "a", "an", "the", "this", "that", "these", "those", "it", "its", "it's", "to", "of", "in", "on", "at", "for",
    "from", "with", "by", "as", "and", "or", "but", "so", "if", "then", "than", "when", "while", "into", "onto", "is",
    "are", "was", "be", "been", "do", "does", "not", "no", "any", "all", "some", "my", "our", "your", "their", "new",
    "there", "here", "also", "only", "just", "we", "i", "you", "they", "them", "he", "she", "me", "us", "can", "will",
    "should", "would", "could", "must", "have", "has", "had", "up", "out", "each", "every", "same", "other", "more",
    "less", "very", "too", "about", "over", "please", "way", "code", "file", "files", "thing", "things", "one", "two",
    "using", "use", "still", "now", "within", "without", "don't", "doesn't", "how", "what", "where", "which", "who",
];

/// Comes after a noun, never after an order: "the test fails", "Build is slow".
pub const FINITE: &[&str] = &[
    "is", "are", "was", "were", "fails", "failed", "doesn't", "does", "isn't", "has", "had", "keeps", "breaks",
    "broke", "crashes", "takes", "returns", "shows", "throws", "runs", "looks", "seems", "works", "gets", "should",
    "needs", "can't", "won't", "stopped", "times",
];

/// A clause that asks for something.
pub struct Order {
    pub change: bool,
    pub verb: String,
    /// Words of the reading.
    pub words: Range<usize>,
    /// The text of the clause.
    pub range: Range<usize>,
    pub about: HashSet<String>,
}

pub fn has(list: &[&str], word: &str) -> bool {
    list.contains(&word)
}

/// A word without its ending, so that "tests" and "test's" are one.
pub fn stem(word: &str) -> String {
    let word = word.strip_suffix("'s").unwrap_or(word);
    match word.strip_suffix('s') {
        Some(short) if short.len() > 2 && !short.ends_with(['s', 'u', 'i']) => short.to_owned(),
        _ => word.to_owned(),
    }
}

pub fn is_question(reading: &Reading, sentence: &Sentence) -> bool {
    let words = reading.of_sentence(sentence);
    let Some(first) = words.iter().find(|word| !has(&["and", "so", "but", "also", "hey", "hi", "ok"], &word.low))
    else {
        return false;
    };
    let polite = has(&["can", "could", "would", "will"], &first.low)
        && words.iter().take(4).any(|word| has(&["you", "we", "i"], &word.low));
    if sentence.question {
        return !polite;
    }
    // Many leave the question mark out.
    has(&["why", "how", "what", "where", "which", "who"], &first.low)
        && words.get(1).is_some_and(|next| {
            has(&["is", "are", "does", "do", "did", "can", "should", "would", "was", "to", "come", "many"], &next.low)
        })
}

pub fn orders(reading: &Reading) -> Vec<Order> {
    let mut orders: Vec<Order> = Vec::new();
    for sentence in &reading.sentences {
        if is_question(reading, sentence) {
            continue;
        }
        let words = reading.of_sentence(sentence);
        let mut starts = Vec::new();
        for ix in 0..words.len() {
            let word = &words[ix];
            let begins = ix == 0
                || word.after_break
                || words[..ix].iter().all(|word| has(LEAD, &word.low))
                || has(&["and", "then", "also", "but", "or"], &words[ix - 1].low);
            if !begins || word.code {
                continue;
            }
            let at = (ix..words.len()).find(|at| !has(LEAD, &words[*at].low));
            let Some(at) = at else { break };
            // Lead words are only skipped at the start of a clause.
            if at != ix && ix != 0 && !word.after_break && !has(&["and", "then", "also", "but"], &words[ix - 1].low) {
                continue;
            }
            let verb = &words[at];
            let noun = words.get(at + 1).is_some_and(|next| !next.after_break && has(FINITE, &next.low));
            let kind = if has(CHANGE, &verb.low) || has(HOUSE, &verb.low) {
                true
            } else if has(LOOK, &verb.low) {
                false
            } else {
                continue;
            };
            if !verb.code && !noun && !starts.iter().any(|(start, _)| *start == at) {
                starts.push((at, kind));
            }
        }
        for (n, (at, change)) in starts.iter().enumerate() {
            let end = starts.get(n + 1).map_or(words.len(), |(next, _)| *next);
            let clause = &words[*at..end];
            let about = clause[1..].iter().filter(|word| !has(STOP, &word.low)).map(|word| stem(&word.low)).collect();
            orders.push(Order {
                change: *change,
                verb: clause[0].low.clone(),
                words: sentence.words.start + at..sentence.words.start + end,
                range: clause[0].range.start..clause[clause.len() - 1].range.end,
                about,
            });
            if orders.len() >= 40 {
                return orders;
            }
        }
    }
    orders
}
