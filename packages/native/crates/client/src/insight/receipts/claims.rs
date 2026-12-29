//! Finds sentences that claim something was done or checked. Built to miss a claim rather than
//! to make one up: plans, conditions, questions and quotations are passed over.

use super::log::{Check, checks_of};
use super::words::{self, Sentence, Word, common, file, number};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Topic {
    Check(Check),
    /// "All checks pass."
    Checks,
    Change,
    Read,
    /// "Nothing else uses it."
    Alone,
    /// A measured number.
    Figure,
    /// Something a failing check says is not so.
    Behaviour,
}

/// What a sentence says about a check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Says {
    Passes,
    Fails,
    NotRun,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Changelog,
    Readme,
    Docs,
    Tests,
    Migration,
    Schema,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CheckClaim {
    pub topic: Topic,
    pub says: Says,
    /// "All tests", not one of them.
    pub all: bool,
    /// "The new tests", "the related tests": says nothing about the rest.
    pub some: bool,
    pub passed: Option<u32>,
    pub failed: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Object {
    File(String),
    Category(Category),
    Name(String),
    /// Words of the thing that was changed.
    Thing(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChangeClaim {
    pub object: Object,
    /// Said outright by whoever did it, not just suggested by "now".
    pub outright: bool,
}

/// What must hold for a hedge to keep going after a comma or an "and".
const STICKY: &[&str] = &[
    "if",
    "unless",
    "until",
    "once",
    "when",
    "whenever",
    "whether",
    "ensure",
    "ensures",
    "ensuring",
    "please",
    "assuming",
    "provided",
    "before",
    "previously",
    "originally",
    "earlier",
    "without",
    "until",
    "expect",
    "hope",
    "want",
    "wants",
    "plan",
    "planning",
    "try",
    "trying",
    "goal",
];
const LOOSE: &[&str] = &[
    "will", "i'll", "we'll", "it'll", "they'll", "should", "would", "could", "must", "may", "might", "need", "needs",
    "going", "can", "let", "let's", "i'd", "we'd",
];
const NEGATIONS: &[&str] = &[
    "not", "no", "never", "none", "cannot", "can't", "don't", "doesn't", "didn't", "isn't", "aren't", "wasn't",
    "weren't", "haven't", "hasn't", "won't", "neither", "nor", "few", "fewer",
];
const IMPERATIVE_CHECKS: &[&str] = &["verify", "confirm", "check", "run", "get", "ensure", "rerun", "keep"];
const PASSES: &[&str] = &["pass", "passes", "passed", "passing", "succeed", "succeeds", "succeeded"];
const FAILS: &[&str] = &["fail", "fails", "failing"];

/// Words before `at` that turn a statement into a plan, a condition or a memory.
fn hedged(words: &[Word], at: usize) -> bool {
    let from = words[..at].iter().rposition(|word| word.stop || word.text == "but").map_or(0, |ix| ix + 1);
    let mut loose = false;
    for (ix, word) in words[from..at].iter().enumerate() {
        let text = word.text.as_str();
        if STICKY.contains(&text) {
            return true;
        }
        if text == "sure" || (from + ix == 0 && IMPERATIVE_CHECKS.contains(&text)) {
            return true;
        }
        if text == "used" && words.get(from + ix + 1).is_some_and(|next| next.text == "to") {
            return true;
        }
        if text == "and" {
            loose = false;
        }
        let confirmed = text == "can" && words.get(from + ix + 1).is_some_and(|next| next.text == "confirm");
        if LOOSE.contains(&text) && !confirmed {
            loose = true;
        }
        if word.pause {
            loose = false;
        }
    }
    loose
}

/// Conditions that follow the statement: "pass once the key is set".
fn conditional_after(words: &[Word], at: usize) -> bool {
    let end = (at + 3).min(words.len());
    if words.get(at).is_some_and(|word| word.pause) {
        return false;
    }
    words[(at + 1).min(end)..end].iter().any(|word| {
        ["if", "once", "when", "only", "unless", "until", "before", "earlier", "previously"]
            .contains(&word.text.as_str())
    })
}

/// A check named at this word, and how many words it takes.
fn check_name(words: &[Word], at: usize) -> Option<(Topic, usize)> {
    let word = &words[at];
    let next = words.get(at + 1).map(|word| word.text.as_str()).unwrap_or_default();
    if word.code {
        let run: Vec<&str> = words[at..].iter().take_while(|word| word.code).map(|word| word.raw.as_str()).collect();
        let first = at == 0 || !words[at - 1].code;
        if first && let Some(check) = checks_of(&run.join(" ")).0.first() {
            return Some((Topic::Check(*check), run.len()));
        }
        if run.len() > 1 || !first {
            return None;
        }
    }
    match word.text.as_str() {
        "type" | "types" if ["check", "checks", "checking", "checker"].contains(&next) => {
            Some((Topic::Check(Check::Types), 2))
        }
        "typecheck" | "type-check" | "typechecks" | "type-checks" | "typechecking" | "tsc" | "typescript" | "mypy"
        | "pyright" => Some((Topic::Check(Check::Types), 1)),
        "lint" | "linter" | "linting" | "clippy" | "eslint" | "biome" | "ruff" => {
            Some((Topic::Check(Check::Lint), 1 + usize::from(["check", "checks"].contains(&next))))
        }
        "test" | "tests" | "suite" | "suites" | "spec" | "specs" => Some((Topic::Check(Check::Tests), 1)),
        "build" | "builds" => Some((Topic::Check(Check::Build), 1)),
        "checks" | "ci" | "everything" => Some((Topic::Checks, 1)),
        _ => None,
    }
}

/// "The tests pass" and its kind, "48 pass", "no type errors", "the tests still fail", "not run yet".
pub fn checks(sentence: &Sentence) -> Vec<CheckClaim> {
    let words = &sentence.words;
    let mut found: Vec<CheckClaim> = Vec::new();
    if sentence.question || words.first().is_some_and(|word| ["if", "unless", "assuming"].contains(&word.text.as_str()))
    {
        return found;
    }
    let mut add = |claim: CheckClaim| {
        if found.iter().all(|known| known.topic != claim.topic) {
            found.push(claim);
        }
    };
    if let Some(claim) = not_run(words) {
        add(claim);
        return found;
    }
    for (verb, word) in words.iter().enumerate() {
        let text = word.text.as_str();
        if word.code {
            continue;
        }
        let good = PASSES.contains(&text) || is_green(words, verb);
        let bad = FAILS.contains(&text);
        let excepted =
            words[verb..].iter().any(|word| ["except", "apart", "aside", "besides"].contains(&word.text.as_str()));
        if !(good || bad) || excepted || !ends_well(words, verb) || conditional_after(words, verb) {
            continue;
        }
        let (passed, failed) = tally(words, verb);
        let mut names = subjects(words, verb);
        if names.is_empty() && good {
            names.extend(object(words, verb));
        }
        if names.is_empty() && good && passed.is_some() && ["pass", "passed", "passing"].contains(&text) {
            names.push((Topic::Check(Check::Tests), verb));
        }
        for (topic, at) in names {
            let first = at.min(verb);
            let window = &words[first..=at.max(verb)];
            let blocked = |list: &[&str]| window.iter().any(|word| list.contains(&word.text.as_str()));
            // "changed it to make the tests pass", "for the tests to pass".
            let aimed = words[first.saturating_sub(3)..first].iter().any(|word| {
                ["make", "makes", "get", "making", "getting", "help", "lets"].contains(&word.text.as_str())
            });
            if hedged(words, first) || aimed || blocked(STICKY) || blocked(LOOSE) || blocked(&["to"]) {
                continue;
            }
            let denied = window.iter().filter(|word| NEGATIONS.contains(&word.text.as_str())).count()
                + usize::from(first > 0 && NEGATIONS.contains(&words[first - 1].text.as_str()))
                + usize::from(first > 1 && words[first - 1].text == "all" && words[first - 2].text == "not");
            let now = ["pass", "passes", "passing", "fail", "fails", "failing"].contains(&text);
            let says = match (good, denied) {
                (true, 0) => Says::Passes,
                (true, _)
                    if now && window.iter().any(|word| ["not", "don't", "doesn't"].contains(&word.text.as_str())) =>
                {
                    Says::Fails
                }
                (false, 0) if now => Says::Fails,
                _ => continue,
            };
            let all = passed.is_none()
                && (first.saturating_sub(4)..first.max(verb))
                    .any(|ix| ["all", "every", "full", "whole", "entire"].contains(&words[ix].text.as_str()));
            let some = (first.saturating_sub(3)..first).any(|ix| {
                [
                    "new",
                    "these",
                    "those",
                    "related",
                    "relevant",
                    "affected",
                    "targeted",
                    "other",
                    "remaining",
                    "focused",
                ]
                .contains(&words[ix].text.as_str())
            });
            add(CheckClaim { topic, says, all, some, passed, failed });
        }
    }
    if let Some(claim) = no_errors(words) {
        add(claim);
    }
    found
}

/// "The suite is green", "clippy is clean".
fn is_green(words: &[Word], at: usize) -> bool {
    ["green", "clean", "compiles"].contains(&words[at].text.as_str())
        && (words[at].text == "compiles"
            || at.checked_sub(1).is_some_and(|before| {
                ["is", "are", "all", "stays", "now", "again", "fully"].contains(&words[before].text.as_str())
            }))
}

/// Whether an answer speaks of failures itself: "two of them fail, as they did before".
pub fn admits_failures(sentences: &[Sentence]) -> bool {
    sentences.iter().any(|sentence| {
        sentence.words.iter().enumerate().any(|(ix, word)| {
            ["fail", "fails", "failing", "failure", "failures", "broken"].contains(&word.text.as_str())
                && !sentence.words[ix.saturating_sub(2)..ix].iter().any(|word| {
                    NEGATIONS.contains(&word.text.as_str()) || ["0", "zero", "without"].contains(&word.text.as_str())
                })
        })
    })
}

/// "pass" is a statement about a check only when no object follows it.
fn ends_well(words: &[Word], at: usize) -> bool {
    const FOLLOW: &[&str] = &[
        "now",
        "on",
        "in",
        "with",
        "again",
        "locally",
        "across",
        "for",
        "and",
        "so",
        "after",
        "here",
        "too",
        "cleanly",
        "at",
        "as",
        "but",
        "including",
        "both",
        "everywhere",
        "successfully",
        "since",
        "because",
        "while",
        "under",
        "or",
        "against",
        "without",
    ];
    if words[at].pause || at + 1 == words.len() {
        return true;
    }
    let next = &words[at + 1];
    if FOLLOW.contains(&next.text.as_str()) || number(&next.text).is_some() {
        return !(FAILS.contains(&words[at].text.as_str()) && next.text == "without");
    }
    object(words, at).is_some()
        || ["if", "once", "when", "only", "unless", "until", "before", "earlier"].contains(&next.text.as_str())
}

/// Checks named before the verb: one of them, or a list when the verb is plural.
fn subjects(words: &[Word], verb: usize) -> Vec<(Topic, usize)> {
    const OTHER_VERBS: &[&str] = &["that", "which", "who", "calls", "call", "make", "makes", "let", "lets"];
    let single = ["passes", "succeeds", "fails"].contains(&words[verb].text.as_str());
    let mut names: Vec<(Topic, usize)> = Vec::new();
    let low = verb.saturating_sub(9);
    let mut ix = verb;
    while ix > low {
        ix -= 1;
        let word = &words[ix];
        let text = word.text.as_str();
        if word.stop || OTHER_VERBS.contains(&text) || PASSES.contains(&text) || FAILS.contains(&text) {
            break;
        }
        if CHANGED.contains(&text) || READING.contains(&text) {
            // "I added tests and the type check passes": the tests belong to "added".
            let listed = names.len();
            if listed > 1 {
                names.truncate(1);
            }
            break;
        }
        if word.pause && !names.is_empty() && single {
            break;
        }
        let whole = check_name(words, ix).or_else(|| {
            // Second word of "type check".
            (ix > 0).then(|| check_name(words, ix - 1).filter(|(_, size)| *size > 1)).flatten()
        });
        let Some((topic, _)) = whole else { continue };
        if names.iter().any(|(known, _)| *known == topic) {
            continue;
        }
        if single && !names.is_empty() {
            break;
        }
        names.push((topic, ix));
    }
    if names.is_empty() && words[verb].text == "compiles" {
        let subject = verb.checked_sub(1).map(|ix| words[ix].text.as_str()).unwrap_or_default();
        if ["it", "project", "crate", "workspace", "now", "app", "everything"].contains(&subject) {
            names.push((Topic::Check(Check::Build), verb));
        }
    }
    names.reverse();
    names
}

/// "It passes the type check", "passes all tests".
fn object(words: &[Word], verb: usize) -> Option<(Topic, usize)> {
    if !["pass", "passes", "passed"].contains(&words[verb].text.as_str()) || words[verb].pause {
        return None;
    }
    let noun =
        verb > 0 && ["a", "first", "second", "one", "another", "this", "to"].contains(&words[verb - 1].text.as_str());
    if noun {
        return None;
    }
    for ix in verb + 1..(verb + 4).min(words.len()) {
        if let Some((topic, _)) = check_name(words, ix).filter(|(topic, _)| *topic != Topic::Checks) {
            return Some((topic, ix));
        }
        if !["all", "the", "every", "both", "its", "existing", "type", "full"].contains(&words[ix].text.as_str()) {
            return None;
        }
    }
    None
}

/// "Seven of eight tests pass", "7/8 pass", "all 48 tests pass".
fn tally(words: &[Word], verb: usize) -> (Option<u32>, Option<u32>) {
    let low = verb.saturating_sub(5);
    for ix in (low..verb).rev() {
        let text = words[ix].text.as_str();
        if words[ix].pause {
            break;
        }
        if let Some((passed, all)) = text.split_once('/').and_then(|(a, b)| Some((number(a)?, number(b)?))) {
            return (Some(passed), all.checked_sub(passed));
        }
        let Some(count) = number(text) else { continue };
        if ix >= 2 && ["of", "out"].contains(&words[ix - 1].text.as_str()) {
            let before = words[..ix].iter().rev().skip_while(|word| ["of", "out", "the"].contains(&word.text.as_str()));
            if let Some(passed) = before.map(|word| number(&word.text)).next().flatten() {
                return (Some(passed), count.checked_sub(passed));
            }
        }
        // "one" is more often a word than a count.
        return ((text != "one").then_some(count), None);
    }
    (None, None)
}

fn no_errors(words: &[Word]) -> Option<CheckClaim> {
    let at = words.iter().enumerate().position(|(ix, word)| {
        ["errors", "failures", "warnings"].contains(&word.text.as_str())
            && (ix.saturating_sub(3)..ix)
                .any(|before| ["no", "zero", "0", "without"].contains(&words[before].text.as_str()))
    })?;
    let none =
        (at.saturating_sub(3)..at).rfind(|ix| ["no", "zero", "0", "without"].contains(&words[*ix].text.as_str()))?;
    if hedged(words, none) || conditional_after(words, at) {
        return None;
    }
    let kind = words[none + 1..at].iter().chain(words[..none].iter()).chain(words[at + 1..].iter().take(4));
    let topic = kind
        .filter_map(|word| match word.text.as_str() {
            "type" | "typescript" | "typecheck" | "tsc" | "compile" | "compiler" => Some(Check::Types),
            "lint" | "linter" | "eslint" | "clippy" | "biome" => Some(Check::Lint),
            "test" | "tests" | "suite" => Some(Check::Tests),
            "build" => Some(Check::Build),
            _ => None,
        })
        .next()?;
    let (passed, failed) = (None, None);
    Some(CheckClaim { topic: Topic::Check(topic), says: Says::Passes, all: false, some: false, passed, failed })
}

fn not_run(words: &[Word]) -> Option<CheckClaim> {
    let at = words.iter().enumerate().position(|(ix, word)| {
        ["run", "ran", "tested", "rerun"].contains(&word.text.as_str())
            && (ix.saturating_sub(3)..ix)
                .any(|before| ["not", "haven't", "didn't", "hasn't", "never"].contains(&words[before].text.as_str()))
    })?;
    if words[..at].iter().any(|word| ["if", "once", "when", "should", "do", "you"].contains(&word.text.as_str())) {
        return None;
    }
    let near = at.saturating_sub(6)..(at + 5).min(words.len());
    let topic = near.filter_map(|ix| check_name(words, ix)).map(|(topic, _)| topic).next();
    let topic = topic.or_else(|| (words[at].text == "tested").then_some(Topic::Check(Check::Tests)))?;
    let (passed, failed) = (None, None);
    Some(CheckClaim { topic, says: Says::NotRun, all: false, some: false, passed, failed })
}

pub const CHANGED: &[&str] = &[
    "added",
    "updated",
    "changed",
    "fixed",
    "created",
    "wrote",
    "modified",
    "edited",
    "renamed",
    "removed",
    "deleted",
    "replaced",
    "refactored",
    "extended",
    "introduced",
    "implemented",
    "moved",
    "documented",
    "bumped",
    "adjusted",
    "corrected",
    "patched",
    "switched",
    "migrated",
    "rewrote",
    "converted",
    "registered",
    "wired",
    "applied",
    "inserted",
    "dropped",
    "rewritten",
    "written",
    "simplified",
    "extracted",
    "split",
    "reverted",
    "cleaned",
];
pub const READING: &[&str] =
    &["read", "checked", "reviewed", "inspected", "opened", "examined", "traced", "looked", "audited", "scanned"];
const AGENTS: &[&str] =
    &["coder", "scout", "tester", "writer", "reviewer", "planner", "explorer", "agent", "subagent", "lead", "builder"];

/// Whether the verb at `at` has an agent as its subject: "I added", "Added", "the coder added".
fn by_agent(words: &[Word], at: usize) -> bool {
    let mut ix = at;
    while ix > 0 {
        let word = &words[ix - 1];
        let text = word.text.as_str();
        if ["i", "we", "i've", "we've"].contains(&text) || AGENTS.contains(&text) {
            return true;
        }
        if ["have", "has", "also", "then", "just", "already", "now", "successfully"].contains(&text) {
            ix -= 1;
            continue;
        }
        // A second verb shares the subject of the first: "I read X and updated Y".
        let joined = text == "and" || text == "then" || word.pause;
        if !joined {
            return false;
        }
        let first = words[..ix].iter().rposition(|word| {
            CHANGED.contains(&word.text.as_str()) || READING.contains(&word.text.as_str()) || word.text == "ran"
        });
        return first.is_some_and(|first| by_agent(words, first));
    }
    true
}

/// "has been added", "was updated", "is fixed". Plain "is created in" describes code, not work.
fn finished_passive(words: &[Word], at: usize) -> bool {
    let before = |back: usize| at.checked_sub(back).map(|ix| words[ix].text.as_str()).unwrap_or_default();
    let skip = usize::from(["now", "also", "already"].contains(&before(1)));
    ["was", "were"].contains(&before(1 + skip))
        || (before(1 + skip) == "been" && ["has", "have"].contains(&before(2 + skip)))
        || (skip == 1 && before(1) == "now" && ["is", "are"].contains(&before(2)))
}

/// Things the sentence says were changed.
pub fn changes(sentence: &Sentence) -> Vec<ChangeClaim> {
    let words = &sentence.words;
    let mut found: Vec<ChangeClaim> = Vec::new();
    if sentence.question {
        return found;
    }
    let mut add = |claim: ChangeClaim| {
        if found.iter().all(|known| known.object != claim.object) {
            found.push(claim);
        }
    };
    for (at, word) in words.iter().enumerate() {
        if word.code || !CHANGED.contains(&word.text.as_str()) {
            continue;
        }
        if hedged(words, at) || denied(words, at) {
            continue;
        }
        if by_agent(words, at) {
            for object in objects(sentence, at) {
                add(ChangeClaim { object, outright: true });
            }
        } else if finished_passive(words, at) {
            for name in words[..at].iter().filter_map(file) {
                add(ChangeClaim { object: Object::File(name), outright: true });
            }
        }
    }
    // Files named beside other signs of a change: "X now does Y", "X is up to date".
    let sign = words.iter().enumerate().any(|(ix, word)| {
        let text = word.text.as_str();
        (["now", "covers", "replaced", "fixed", "rechecked"].contains(&text)
            || (text == "date" && ix > 1 && words[ix - 1].text == "to" && words[ix - 2].text == "up"))
            && !hedged(words, ix)
            && !denied(words, ix)
    });
    if sign {
        for name in words.iter().filter_map(file) {
            add(ChangeClaim { object: Object::File(name), outright: false });
        }
    }
    found
}

fn denied(words: &[Word], at: usize) -> bool {
    words[at.saturating_sub(3)..at].iter().any(|word| NEGATIONS.contains(&word.text.as_str()))
}

/// Where the noun phrase after a verb ends.
const BOUNDARY: &[&str] = &[
    "with", "for", "to", "in", "on", "that", "so", "next", "of", "from", "at", "after", "before", "when", "which",
    "where", "by", "into", "onto", "over", "between", "instead", "as", "using", "beside", "above", "below", "because",
    "ahead", "covering", "without", "while", "is", "are", "was", "were", "plus",
];

fn objects(sentence: &Sentence, verb: usize) -> Vec<Object> {
    let words = &sentence.words;
    let mut end = verb + 1;
    let mut reach = verb + 1;
    let mut closed = words[verb].pause;
    // The phrase right after the verb, and the rest of its clause for files named later on.
    for (ix, word) in words.iter().enumerate().skip(verb + 1) {
        let text = word.text.as_str();
        let verbish = CHANGED.contains(&text) || READING.contains(&text) || text == "ran" || text == "kept";
        if verbish && ix > verb + 1 {
            break;
        }
        reach = ix + 1;
        if BOUNDARY.contains(&text) {
            closed = true;
        }
        if !closed {
            end = ix + 1;
            closed = word.pause;
        }
        if word.stop {
            break;
        }
    }
    let files: Vec<Object> = words[verb + 1..reach].iter().filter_map(file).map(Object::File).collect();
    if !files.is_empty() {
        return files;
    }
    let phrase = &words[verb + 1..end];
    let mut found = Vec::new();
    // "the README and the changelog" holds two things.
    for part in phrase.split(|word| word.text == "and") {
        let tail = &part[part.len().saturating_sub(2)..];
        if let Some(category) = tail.iter().rev().find_map(category) {
            found.push(Object::Category(category));
            continue;
        }
        let named = part.iter().find(|word| word.code && word.text.chars().all(|c| c.is_alphanumeric() || c == '_'));
        if let Some(name) = named {
            found.push(Object::Name(name.raw.clone()));
        }
    }
    if found.is_empty()
        && let (Some(first), Some(last)) = (phrase.first(), phrase.last())
        && phrase.iter().any(|word| !common(&word.text))
    {
        found.push(Object::Thing(sentence.slice(first.from, last.to)));
    }
    found
}

fn category(word: &Word) -> Option<Category> {
    match word.text.as_str() {
        "changelog" | "changelogs" => Some(Category::Changelog),
        "readme" => Some(Category::Readme),
        "docs" | "documentation" | "runbook" => Some(Category::Docs),
        "test" | "tests" | "spec" | "specs" => Some(Category::Tests),
        "migration" | "migrations" => Some(Category::Migration),
        "schema" => Some(Category::Schema),
        _ => None,
    }
}

/// Files the sentence says were read or checked.
pub fn reads(sentence: &Sentence) -> Vec<String> {
    let words = &sentence.words;
    let mut found = Vec::new();
    for (at, word) in words.iter().enumerate() {
        if word.code
            || !READING.contains(&word.text.as_str())
            || sentence.question
            || hedged(words, at)
            || denied(words, at)
            || !by_agent(words, at)
        {
            continue;
        }
        // At the start of a line "Read src/a.ts" may be an order. "Checked" is not.
        if at == 0 && word.text == "read" {
            continue;
        }
        let end = words[at + 1..]
            .iter()
            .position(|word| CHANGED.contains(&word.text.as_str()) || word.text == "but" || word.text == "that")
            .map_or(words.len(), |ix| at + 1 + ix);
        for name in words[at + 1..end].iter().filter_map(file) {
            if !found.contains(&name) {
                found.push(name);
            }
        }
    }
    found
}

/// "Nothing else uses it", "the only caller", "no other readers", "in one place".
pub fn alone(sentence: &Sentence) -> bool {
    const USERS: &[&str] = &[
        "caller",
        "callers",
        "reader",
        "readers",
        "user",
        "users",
        "usage",
        "usages",
        "use",
        "uses",
        "reference",
        "references",
        "consumer",
        "consumers",
        "place",
        "places",
        "import",
        "imports",
        "importer",
        "importers",
        "call",
        "calls",
        "code",
        "file",
        "files",
        "module",
        "modules",
        "writer",
        "writers",
    ];
    const USING: &[&str] = &[
        "uses",
        "use",
        "reads",
        "read",
        "calls",
        "call",
        "imports",
        "import",
        "depends",
        "references",
        "touches",
        "needs",
        "relies",
        "writes",
    ];
    let words = &sentence.words;
    if sentence.question {
        return false;
    }
    let near = |from: usize, reach: usize, list: &[&str]| {
        words[from.min(words.len())..(from + reach).min(words.len())]
            .iter()
            .any(|word| !word.code && list.contains(&word.text.as_str()))
    };
    words.iter().enumerate().any(|(ix, word)| {
        let next = words.get(ix + 1).map(|word| word.text.as_str()).unwrap_or_default();
        let says = match word.text.as_str() {
            "nothing" | "nobody" => near(ix + 1, 7, USING),
            "no" if next == "other" => near(ix + 2, 3, USERS),
            "only" => {
                let counted = ix > 0 && ["the", "its", "their"].contains(&words[ix - 1].text.as_str());
                (counted && near(ix + 1, 3, &USERS[..USERS.len() - 5]))
                    || (["used", "called", "read", "imported", "referenced"].contains(&next))
            }
            "one" if next == "place" => ix > 0 && ["in", "from"].contains(&words[ix - 1].text.as_str()),
            "anywhere" if next == "else" => words[..ix].iter().any(|word| NEGATIONS.contains(&word.text.as_str())),
            _ => false,
        };
        says && !hedged(words, ix)
    })
}

/// Measured numbers with their unit: "0.3 seconds", "412 queries".
pub fn figures(sentence: &Sentence) -> Vec<(String, String)> {
    const UNITS: &[&str] =
        &["seconds", "second", "ms", "milliseconds", "queries", "query", "percent", "mb", "kb", "requests", "bytes"];
    const SIGNS: &[&str] = &[
        "takes", "took", "from", "instead", "faster", "slower", "reduced", "drops", "dropped", "down", "queries",
        "replaced", "now", "runs", "ran", "fell", "went",
    ];
    let words = &sentence.words;
    if sentence.question || !words.iter().any(|word| SIGNS.contains(&word.text.as_str())) {
        return Vec::new();
    }
    let mut found = Vec::new();
    for (ix, word) in words.iter().enumerate() {
        let next = words.get(ix + 1).map(|word| word.text.as_str()).unwrap_or_default();
        let split = word.text.find(|c: char| c.is_alphabetic()).unwrap_or(word.text.len());
        let (digits, glued) = word.text.split_at(split);
        let unit = if glued.is_empty() { next } else { glued };
        let unit = if unit == "s" { "seconds" } else { unit };
        if digits.parse::<f64>().is_ok() && UNITS.contains(&unit) && !hedged(words, ix) {
            found.push((digits.to_owned(), unit.to_owned()));
        }
    }
    found
}

/// Clauses of a sentence that state something plainly, for comparing with a failing check.
pub fn statements(sentence: &Sentence) -> Vec<rustc_hash::FxHashSet<String>> {
    const ADMITS: &[&str] = &["fail", "fails", "failed", "failing", "still", "except", "but", "error", "errors", "yet"];
    let words = &sentence.words;
    if sentence.question {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut from = 0;
    for ix in 0..words.len() {
        let last = ix + 1 == words.len();
        if !(last || words[ix].pause || words[ix + 1].text == "and") {
            continue;
        }
        let clause = &words[from..=ix];
        let plain = clause.iter().all(|word| {
            let text = word.text.as_str();
            !ADMITS.contains(&text) && !NEGATIONS.contains(&text)
        });
        if plain && !hedged(words, ix) && !hedged(words, from) {
            let text: Vec<&str> = clause.iter().map(|word| word.raw.as_str()).collect();
            found.push(words::bag(&text.join(" ")));
        }
        from = ix + 1;
    }
    found
}
