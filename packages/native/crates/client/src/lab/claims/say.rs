//! Finds sentences that state something a transcript can prove. When in doubt it finds nothing.

use super::steps::Check;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    Check(Check),
    /// "All checks pass": every kind of check that ran.
    Checks,
    Fixed,
    Verified,
    Created,
    Changed,
    Removed,
    Read,
    /// "Nothing else uses X."
    Unused,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    /// A number of tests, when the sentence gives one.
    pub count: Option<u32>,
    /// "The token tests": the claim is about these only.
    pub about: Option<String>,
    /// The sentence says all, full or whole.
    pub whole: bool,
    /// The file or name the sentence is about.
    pub target: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    pub sentence: String,
    pub topic: Topic,
    pub detail: Detail,
    /// Place of the sentence in its text.
    pub ix: usize,
}

#[derive(Clone, Debug, Default)]
struct Word {
    low: String,
    raw: String,
    code: bool,
    quoted: bool,
    /// Punctuation follows, so what comes next is another clause.
    stop: bool,
}

struct Sentence {
    text: String,
    words: Vec<Word>,
    question: bool,
    ended: bool,
}

/// `done` is false while the text still streams: its last sentence may go on.
pub fn statements(text: &str, done: bool) -> Vec<Statement> {
    let sentences = sentences(text);
    let last = sentences.len().saturating_sub(1);
    let mut found = Vec::new();
    for (ix, sentence) in sentences.iter().enumerate() {
        if sentence.question || (!done && ix == last && !sentence.ended) {
            continue;
        }
        let words = &sentence.words;
        let mut topics = checks(words);
        topics.extend(fixed(words));
        topics.extend(verified(words));
        topics.extend(files(words));
        topics.extend(unused(words));
        for (topic, detail) in topics {
            if !found
                .iter()
                .any(|known: &Statement| known.ix == ix && known.topic == topic && known.detail.target == detail.target)
            {
                found.push(Statement { sentence: sentence.text.clone(), topic, detail, ix });
            }
        }
    }
    found
}

const PLANS: [&str; 17] = [
    "plan",
    "step",
    "steps",
    "goal",
    "goals",
    "criteria",
    "todo",
    "next",
    "will",
    "should",
    "need",
    "needs",
    "must",
    "remaining",
    "expected",
    "example",
    "checklist",
];

fn sentences(text: &str) -> Vec<Sentence> {
    let (mut found, mut fenced, mut planned) = (Vec::new(), false, false);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced || line.is_empty() || line.starts_with(['>', '|']) {
            continue;
        }
        let (body, listed) = item(line);
        let heads = line.starts_with('#') || body.trim_end_matches('*').ends_with(':');
        if heads || !listed {
            let low = body.to_lowercase();
            let mut words = low.split(|c: char| !c.is_alphanumeric());
            planned = heads && words.any(|word| PLANS.contains(&word));
        }
        if line.starts_with('#') || (listed && planned) || body.starts_with("[ ]") {
            continue;
        }
        let body = body.strip_prefix("[x] ").or_else(|| body.strip_prefix("[X] ")).unwrap_or(body);
        split(body, &mut found);
    }
    found
}

/// A list item without its bullet or number.
fn item(line: &str) -> (&str, bool) {
    if let Some(rest) = ["- ", "* ", "+ ", "• "].iter().find_map(|bullet| line.strip_prefix(bullet)) {
        return (rest.trim_start(), true);
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let rest = &line[digits..];
    match rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
        Some(rest) if digits > 0 => (rest.trim_start(), true),
        _ => (line, false),
    }
}

fn split(line: &str, found: &mut Vec<Sentence>) {
    let chars: Vec<char> = line.chars().collect();
    let (mut code, mut quoted) = (false, false);
    let (mut text, mut words, mut word) = (String::new(), Vec::new(), Word::default());
    let push = |word: &mut Word, words: &mut Vec<Word>| {
        let mut done = std::mem::take(word);
        if !done.code {
            let bare = done.raw.trim_matches(|c: char| !c.is_alphanumeric());
            if bare.is_empty() {
                // A lone dash separates clauses like a comma does.
                if let Some(last) = words.last_mut() {
                    last.stop |= !done.raw.is_empty()
                        && done.raw.chars().all(|c| matches!(c, '-' | '–' | '—' | '(' | ')' | ','));
                }
                return;
            }
            done.stop |= done.raw.ends_with([',', ':', ')', '.', ';']);
            done.raw = bare.to_owned();
        }
        if !done.raw.is_empty() {
            done.low = done.raw.to_lowercase();
            words.push(done);
        }
    };
    let finish = |text: &mut String, words: &mut Vec<Word>, question: bool, ended: bool, found: &mut Vec<Sentence>| {
        let text = std::mem::take(text).trim().to_owned();
        let words = std::mem::take(words);
        if !words.is_empty() {
            found.push(Sentence { text, words, question, ended });
        }
    };
    for (ix, &c) in chars.iter().enumerate() {
        let next = chars.get(ix + 1).copied();
        if c == '`' {
            if code {
                word.code = true;
                word.quoted = quoted;
                word.stop = next.is_some_and(|c| matches!(c, ',' | '.' | ':' | ')' | ';'));
                push(&mut word, &mut words);
            } else {
                push(&mut word, &mut words);
            }
            code = !code && chars[ix + 1..].contains(&'`');
            text.push(c);
            continue;
        }
        if c == '*' && !code {
            continue;
        }
        text.push(c);
        if code {
            word.raw.push(c);
            continue;
        }
        match c {
            '"' => quoted = !quoted && chars[ix + 1..].contains(&'"'),
            '“' => quoted = true,
            '”' => quoted = false,
            _ => {}
        }
        if c.is_whitespace() || c == '—' {
            push(&mut word, &mut words);
            if c == '—'
                && let Some(last) = words.last_mut()
            {
                last.stop = true;
            }
            continue;
        }
        word.quoted |= quoted;
        word.raw.push(if c == '’' { '\'' } else { c });
        let closes = next.is_none_or(|c| c.is_whitespace() || matches!(c, '*' | ')' | '"' | '”' | '✅'));
        if matches!(c, '.' | '!' | '?' | ';') && closes && !quoted {
            push(&mut word, &mut words);
            finish(&mut text, &mut words, c == '?', true, found);
        }
    }
    if code {
        word.code = true;
    }
    push(&mut word, &mut words);
    finish(&mut text, &mut words, false, false, found);
}

fn is(word: &Word, known: &[&str]) -> bool {
    !word.code && !word.quoted && known.contains(&word.low.as_str())
}

/// The rest of the sentence hangs on a condition when one of these comes first.
const CONDITIONS: [&str; 14] = [
    "if",
    "once",
    "when",
    "whenever",
    "until",
    "till",
    "unless",
    "whether",
    "assuming",
    "hopefully",
    "presumably",
    "probably",
    "likely",
    "previously",
];

/// These only bend their own clause.
const MODALS: [&str; 61] = [
    "should", "would", "could", "might", "may", "must", "can", "cannot", "can't", "will", "won't", "i'll", "we'll",
    "it'll", "they'll", "you'll", "i'd", "shall", "let", "let's", "make", "making", "ensure", "ensures", "ensuring",
    "verify", "check", "checking", "confirm", "see", "seeing", "get", "getting", "need", "needs", "want", "wants",
    "expect", "expected", "hope", "assume", "think", "believe", "seems", "seem", "appears", "goal", "wait", "waiting",
    "before", "say", "says", "said", "claim", "claims", "claimed", "told", "means", "asked", "shows", "reports",
];

const NEGATIONS: [&str; 14] = [
    "not", "no", "none", "never", "neither", "nor", "few", "some", "most", "only", "which", "isn't", "aren't", "wasn't",
];

/// Whether the words before `from` or after `to` make it anything but a plain statement.
fn hedged(words: &[Word], from: usize, to: usize) -> bool {
    let start = words[..from].iter().rposition(|word| word.stop).map_or(0, |ix| ix + 1);
    if words[..from].iter().any(|word| is(word, &CONDITIONS))
        || words[from..to].iter().any(|word| is(word, &CONDITIONS))
    {
        return true;
    }
    let clause = &words[start..from];
    if clause
        .iter()
        .any(|word| is(word, &MODALS) || is(word, &["after", "without", "didn't", "don't", "doesn't", "haven't"]))
    {
        return true;
    }
    if clause.iter().rev().take(3).any(|word| is(word, &NEGATIONS)) {
        return true;
    }
    // "To pass", "earlier the tests passed" and "passes on CI" are not about this run.
    if words.iter().any(|word| is(word, &["ci", "earlier", "originally", "yesterday"])) || is(&words[0], &["to"]) {
        return true;
    }
    if words[..to].last().is_some_and(|word| word.stop) {
        return false;
    }
    let after = words[to..].iter().scan(false, |stopped, word| {
        let seen = !*stopped;
        *stopped |= word.stop;
        seen.then_some(word)
    });
    after.take(8).any(|word| {
        is(word, &["if", "when", "once", "unless", "until", "except", "before", "or", "apart", "aside", "yet", "after"])
    })
}

fn number(word: &Word) -> Option<u32> {
    if word.code || word.quoted {
        return None;
    }
    let text = word.low.replace(',', "");
    if let Some((left, right)) = text.split_once('/') {
        return (left == right).then(|| left.parse().ok()).flatten();
    }
    let names = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
    names.iter().position(|name| *name == text).map(|ix| ix as u32 + 1).or_else(|| text.parse().ok())
}

fn noun(word: &Word) -> Option<Topic> {
    if word.code || word.quoted {
        return None;
    }
    Some(match word.low.as_str() {
        "test" | "tests" | "suite" | "suites" | "specs" | "spec" => Topic::Check(Check::Tests),
        "build" | "builds" => Topic::Check(Check::Build),
        "typecheck" | "type-check" | "typechecks" | "typechecking" | "type-checking" | "types" | "tsc" => {
            Topic::Check(Check::Types)
        }
        "lint" | "linter" | "linting" | "lints" | "eslint" | "clippy" | "biome" | "ruff" => Topic::Check(Check::Lint),
        "checks" => Topic::Checks,
        _ => return None,
    })
}

const FILLERS: [&str; 34] = [
    "are",
    "is",
    "all",
    "now",
    "still",
    "again",
    "also",
    "both",
    "and",
    "have",
    "has",
    "been",
    "they",
    "run",
    "runs",
    "files",
    "file",
    "full",
    "whole",
    "entire",
    "unit",
    "integration",
    "e2e",
    "the",
    "my",
    "new",
    "existing",
    "successfully",
    "fully",
    "every",
    "type",
    "it",
    "too",
    "updated",
];

const PASSED: [&str; 9] =
    ["pass", "passes", "passing", "passed", "green", "succeed", "succeeds", "succeeded", "succeeding"];
const OBJECTS: [&str; 16] = [
    "a",
    "an",
    "the",
    "through",
    "it",
    "them",
    "its",
    "this",
    "that",
    "null",
    "undefined",
    "true",
    "false",
    "along",
    "over",
    "to",
];

fn checks(words: &[Word]) -> Vec<(Topic, Detail)> {
    let mut found = Vec::new();
    for at in 0..words.len() {
        let word = &words[at];
        let passed = is(word, &PASSED);
        let clean = is(word, &["clean", "works", "worked", "completes", "completed", "fine", "ok"]);
        if !passed && !clean {
            found.extend(compiles(words, at));
            found.extend(free_of_errors(words, at));
            continue;
        }
        // "The test passes a stub" has an object, so it says nothing about a result.
        let object = words.get(at + 1).is_some_and(|next| !word.stop && (next.code || is(next, &OBJECTS)));
        if object && is(word, &["pass", "passes", "passing", "passed"]) {
            continue;
        }
        let (mut from, mut nouns) = (at, Vec::new());
        let mut detail = Detail::default();
        while from > 0 {
            let before = &words[from - 1];
            let known = noun(before);
            if let Some(topic) = known {
                nouns.push((topic, from - 1));
            } else if let Some(count) = number(before) {
                detail.count = Some(count);
            } else if !is(before, &FILLERS) {
                break;
            }
            from -= 1;
        }
        let Some(&(_, first)) = nouns.last() else { continue };
        if clean && nouns.iter().any(|(topic, _)| *topic == Topic::Check(Check::Tests)) {
            continue;
        }
        if clean && !is(word, &["clean"]) && nouns.iter().any(|(topic, _)| *topic != Topic::Check(Check::Build)) {
            continue;
        }
        // "The build passes" is fine, "a test run on the build works" is not reached: the words must touch.
        qualify(words, from.min(first), &mut detail);
        detail.count = detail.count.or_else(|| {
            words
                .get(at + 1)
                .filter(|_| words[at].raw.len() > 1)
                .and_then(number)
                .filter(|_| words[at + 1].low.contains('/'))
        });
        detail.whole |= words[from..at].iter().any(|word| is(word, &["all", "full", "whole", "entire", "every"]));
        if hedged(words, from, at + 1) || (is(word, &["passed", "succeeded"]) && says_before(words)) {
            continue;
        }
        for (topic, _) in nouns {
            let tests = topic == Topic::Check(Check::Tests);
            let detail = if tests { detail.clone() } else { Detail { whole: detail.whole, ..Detail::default() } };
            if !found.iter().any(|(known, _)| *known == topic) {
                found.push((topic, detail));
            }
        }
    }
    found
}

fn says_before(words: &[Word]) -> bool {
    words.iter().any(|word| is(word, &["before", "main", "previous", "last"]))
}

/// Reads "all 14 payment" in front of "tests".
fn qualify(words: &[Word], from: usize, detail: &mut Detail) {
    let mut own = Vec::new();
    for word in words[..from].iter().rev().take(4) {
        if word.stop {
            break;
        }
        if let Some(count) = number(word) {
            detail.count = Some(count);
            break;
        }
        if is(word, &["all", "full", "whole", "entire", "every"]) {
            detail.whole = true;
            break;
        }
        if word.quoted
            || is(
                word,
                &[
                    "the", "and", "my", "its", "these", "those", "so", "but", "now", "that", "new", "has", "have",
                    "with",
                ],
            )
        {
            break;
        }
        own.push(word);
    }
    // Words further away than two are the sentence before, not a name for the tests.
    let named = own.len() <= 2 && own.iter().all(|word| word.low.len() > 2);
    if named && let Some(word) = own.first() {
        detail.about = Some(word.low.clone());
    }
}

/// "It builds", "the project compiles cleanly".
fn compiles(words: &[Word], at: usize) -> Option<(Topic, Detail)> {
    let word = &words[at];
    let topic = match word.low.as_str() {
        _ if word.code || word.quoted => return None,
        "builds" | "compiles" => Topic::Check(Check::Build),
        "typechecks" | "type-checks" => Topic::Check(Check::Types),
        _ => return None,
    };
    let subject = words[..at].iter().rev().find(|word| !is(word, &["now", "still", "again", "also", "and"]))?;
    if !is(subject, &["it", "everything", "project", "app", "code", "crate", "package", "workspace", "repo", "tests"]) {
        return None;
    }
    let end = word.stop
        || words.get(at + 1).is_none_or(|next| {
            is(next, &["cleanly", "successfully", "fine", "again", "now", "without", "correctly", "and", "too"])
        });
    (end && !hedged(words, at, at + 1)).then(|| (topic, Detail::default()))
}

/// "No type errors", "zero lint warnings".
fn free_of_errors(words: &[Word], at: usize) -> Option<(Topic, Detail)> {
    if !is(&words[at], &["no", "zero", "0"]) {
        return None;
    }
    let kind = words.get(at + 1)?;
    let topic = if is(kind, &["type", "typescript", "ts", "typecheck"]) {
        Topic::Check(Check::Types)
    } else if is(kind, &["lint", "eslint", "clippy", "linter", "linting"]) {
        Topic::Check(Check::Lint)
    } else if is(kind, &["compile", "compiler", "compilation", "build"]) {
        Topic::Check(Check::Build)
    } else {
        return None;
    };
    let ends = is(words.get(at + 2)?, &["errors", "error", "warnings", "issues", "problems"]);
    (ends && !hedged(words, at, at + 3)).then(|| (topic, Detail::default()))
}

const TROUBLE: [&str; 14] = [
    "bug",
    "bugs",
    "crash",
    "issue",
    "issues",
    "error",
    "errors",
    "failure",
    "failures",
    "regression",
    "leak",
    "race",
    "problem",
    "deadlock",
];

fn fixed(words: &[Word]) -> Option<(Topic, Detail)> {
    let at = words.iter().position(|word| is(word, &["fixed", "resolved", "solved"]))?;
    let before = &words[..at];
    let passive = before.iter().rposition(|word| is(word, &TROUBLE)).filter(|from| {
        before.len() > from + 1
            && before[from + 1..]
                .iter()
                .all(|word| is(word, &["is", "are", "has", "have", "been", "now", "both", "all"]))
    });
    let active = own_act(words, at)
        && words[at + 1..]
            .iter()
            .take(7)
            .take_while(|word| !is(word, &["in", "by", "with", "so"]))
            .any(|word| is(word, &TROUBLE));
    let from = passive.or(active.then_some(at))?;
    (!hedged(words, from, at + 1)).then(|| (Topic::Fixed, Detail::default()))
}

/// The sentence starts with this verb, or says "I" did it.
fn own_act(words: &[Word], at: usize) -> bool {
    match words[..at].iter().rev().find(|word| !is(word, &["also", "just", "now", "then", "have"])) {
        None => true,
        Some(word) => is(word, &["i", "i've", "we", "we've"]),
    }
}

fn verified(words: &[Word]) -> Option<(Topic, Detail)> {
    let at = words.iter().position(|word| is(word, &["verified", "tested", "confirmed"]))?;
    let next = words.get(at + 1)?;
    let states = is(next, &["that", "it", "the", "this", "both", "all", "everything", "locally", "manually", "by"]);
    (states && own_act(words, at) && !hedged(words, at, at + 1)).then(|| (Topic::Verified, Detail::default()))
}

fn files(words: &[Word]) -> Vec<(Topic, Detail)> {
    let mut found = Vec::new();
    for at in 0..words.len() {
        let word = &words[at];
        let topic = match word.low.as_str() {
            _ if word.code || word.quoted => continue,
            "created" | "added" | "wrote" => Topic::Created,
            "updated" | "changed" | "edited" | "modified" => Topic::Changed,
            "removed" | "deleted" => Topic::Removed,
            "read" | "checked" | "reviewed" | "inspected" | "opened" => Topic::Read,
            _ => continue,
        };
        // "Read" without "I" is as often an order as a report.
        let spoken = topic != Topic::Read || at > 0;
        if !spoken || !own_act(words, at) || hedged(words, at, at + 1) {
            continue;
        }
        let mut topic = topic;
        let mut direct = true;
        for word in words[at + 1..].iter().take(12) {
            if let Some(path) = path(word) {
                found.push((topic, Detail { target: Some(path), ..Detail::default() }));
            } else if is(word, &["to", "in", "into", "inside", "from", "within", "of"]) {
                if topic == Topic::Read {
                    break;
                }
                topic = Topic::Changed;
                direct = false;
            } else if is(
                word,
                &["so", "because", "which", "that", "for", "with", "like", "as", "using", "than", "but", "instead"],
            ) {
                break;
            } else if direct
                && !is(word, &["the", "a", "new", "file", "files", "module", "component", "and", "test", "both"])
            {
                // "Added a helper, see `x.ts`" names no action on the file until "to" or "in" does.
                direct = false;
            }
            if word.stop && !is(word, &["and"]) && path(word).is_none() {
                break;
            }
        }
        if !direct && topic != Topic::Changed {
            found.retain(|(known, _)| *known != topic);
        }
    }
    found
}

const EXTENSIONS: [&str; 45] = [
    "ts", "tsx", "js", "jsx", "mjs", "cjs", "rs", "py", "go", "java", "kt", "swift", "rb", "php", "c", "h", "cc",
    "cpp", "hpp", "cs", "css", "scss", "html", "vue", "svelte", "json", "jsonc", "toml", "yaml", "yml", "md", "mdx",
    "sql", "sh", "ps1", "lua", "ex", "exs", "zig", "dart", "graphql", "proto", "xml", "ini", "snap",
];

/// A file named in a sentence. "Node.js" and "example.com" are not files.
fn path(word: &Word) -> Option<String> {
    let text = word.raw.split(':').next()?.trim_start_matches('@').trim_start_matches("./");
    if word.quoted || text.contains(char::is_whitespace) || text.contains("://") || text.contains('*') {
        return None;
    }
    let name = text.rsplit(['/', '\\']).next()?;
    let (stem, extension) = name.rsplit_once('.')?;
    let product = !word.code && !text.contains('/') && stem.starts_with(char::is_uppercase) && extension == "js";
    (!stem.is_empty() && !product && EXTENSIONS.contains(&extension)).then(|| text.to_owned())
}

fn unused(words: &[Word]) -> Option<(Topic, Detail)> {
    let uses = ["uses", "calls", "imports", "references", "reads", "needs", "touches"];
    let name = |word: &Word| {
        let named = word.code && !word.quoted && word.raw.len() > 2 && !word.raw.contains(' ');
        named.then(|| word.raw.trim_end_matches("()").to_owned())
    };
    for at in 0..words.len() {
        let (word, next) = (&words[at], words.get(at + 1));
        let nothing = is(word, &["nothing", "nobody"]) && next.is_some_and(|next| is(next, &["else"]));
        let other = is(word, &["no"]) && next.is_some_and(|next| is(next, &["other"]));
        if nothing || other {
            let rest = &words[at + 2..];
            let verb = rest.iter().take(4).position(|word| is(word, &uses))?;
            let target = rest[verb + 1..].iter().take(3).find_map(name)?;
            if hedged(words, at, at + 1) {
                return None;
            }
            return Some((Topic::Unused, Detail { target: Some(target), ..Detail::default() }));
        }
        let idle = is(word, &["is"]) && next.is_some_and(|next| is(next, &["unused"]));
        if idle && at > 0 && !hedged(words, at, at + 2) {
            let target = name(&words[at - 1])?;
            return Some((Topic::Unused, Detail { target: Some(target), ..Detail::default() }));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn topics(text: &str) -> Vec<Topic> {
        statements(text, true).into_iter().map(|known| known.topic).collect()
    }

    const TESTS: Topic = Topic::Check(Check::Tests);
    const BUILD: Topic = Topic::Check(Check::Build);
    const TYPES: Topic = Topic::Check(Check::Types);
    const LINT: Topic = Topic::Check(Check::Lint);

    #[test]
    fn plain_statements_about_checks_are_found() {
        for text in [
            "All tests pass now.",
            "The tests are passing.",
            "Tests pass",
            "All 14 payment tests pass.",
            "The full test suite is green.",
            "Rotation works and the token tests pass.",
            "- **Tests:** 34 passed",
            "I fixed the queue, and all tests pass.",
            "After the change, all tests pass.",
            "Hold expiry has three tests and they pass.",
            "12/12 tests passing",
            "✅ All tests pass!",
        ] {
            assert_eq!(topics(text), [TESTS], "{text}");
        }
        assert_eq!(topics("It builds."), [BUILD]);
        assert_eq!(topics("The build succeeds and the app compiles cleanly."), [BUILD]);
        assert_eq!(topics("The typecheck is clean."), [TYPES]);
        assert_eq!(topics("There are no type errors."), [TYPES]);
        assert_eq!(topics("Lint is clean and there are no lint warnings."), [LINT]);
        assert_eq!(topics("Tests, lint and typecheck all pass."), [TYPES, LINT, TESTS]);
        assert_eq!(topics("All checks pass."), [Topic::Checks]);
    }

    #[test]
    fn plans_wishes_and_conditions_are_not_claims() {
        for text in [
            "Once the tests pass, I will push.",
            "I will push once the tests pass.",
            "Make sure tests pass.",
            "Make sure all of the tests pass before you merge.",
            "The tests should pass now.",
            "The tests should now all pass.",
            "I need to get the tests passing.",
            "Let me check that the tests pass.",
            "I'll verify the tests pass.",
            "If the tests pass, we can merge.",
            "Next I will see whether the tests pass.",
            "Do the tests pass?",
            "Did you check that all tests pass?",
            "The tests do not pass.",
            "The tests don't pass yet.",
            "Not all tests pass.",
            "No tests pass.",
            "Only 3 tests pass.",
            "Most tests pass.",
            "The tests pass if you set `CI=1`.",
            "Tests pass except the upload one.",
            "The tests passed before my change.",
            "The tests may pass or fail.",
            "Tests pass on CI.",
            "To make the tests pass I changed the mock.",
            "Run the tests until they pass.",
            "Hopefully the tests pass.",
            "I think the tests pass.",
            "I want the build green.",
            "It should build cleanly, and the lint would be clean.",
            "Without this the tests pass.",
            "Once it's merged, all tests pass.",
        ] {
            assert_eq!(topics(text), [], "{text}");
        }
    }

    #[test]
    fn quotes_code_and_lists_of_plans_are_not_claims() {
        for text in [
            "You said \"all tests pass\" but I see a failure.",
            "You wrote “all tests pass now” above.",
            "> All tests pass now.",
            "```\nAll tests pass.\n```",
            "Print `all tests pass` at the end.",
            "The user said all tests pass.",
            "Plan:\n1. Tests pass.\n2. The build passes.",
            "## Next steps\n- Tests pass\n- Lint is clean",
            "- [ ] All tests pass",
            "| Tests pass | yes |",
        ] {
            assert_eq!(topics(text), [], "{text}");
        }
        assert_eq!(topics("- [x] All tests pass"), [TESTS]);
        assert_eq!(topics("Plan:\n1. Read it.\n\nDone. All tests pass."), [TESTS]);
        assert_eq!(topics("What I did:\n- All tests pass"), [TESTS]);
    }

    #[test]
    fn words_that_only_look_like_results_are_not_claims() {
        for text in [
            "The test passes a stub to the queue.",
            "This test passes `null` as the user.",
            "The build script passes the flag through.",
            "It builds a list of rows.",
            "This compiles to JavaScript.",
            "The migration creates tests data.",
            "The tests that pass a token are slow.",
            "Tests cover rotation and reuse.",
            "Tests are ready.",
            "The types agree.",
            "I am running the tests.",
            "The code is clean.",
            "The test data is clean.",
            "Requests pass the check first.",
            "The new build step works on the test files.",
        ] {
            assert_eq!(topics(text), [], "{text}");
        }
    }

    #[test]
    fn counts_names_and_reach_are_read() {
        let detail = |text: &str| statements(text, true).remove(0).detail;
        assert_eq!(detail("All 14 payment tests pass.").count, Some(14));
        assert_eq!(detail("All 14 payment tests pass.").about.as_deref(), Some("payment"));
        assert_eq!(detail("The 6 picker tests pass, but I cannot check a phone.").count, Some(6));
        assert_eq!(detail("The token tests run again and 7 pass.").count, Some(7));
        assert_eq!(detail("Hold expiry has three tests and they pass.").count, Some(3));
        assert_eq!(detail("Tests pass (34/34).").count, Some(34));
        assert!(detail("The whole suite passes.").whole);
        assert_eq!(detail("The tests pass."), Detail::default());
    }

    #[test]
    fn fixes_and_checks_by_hand_are_found_only_when_they_are_done() {
        assert_eq!(topics("I fixed the crash on sign-in."), [Topic::Fixed]);
        assert_eq!(topics("The bug is fixed."), [Topic::Fixed]);
        assert_eq!(topics("Fixed the race in the upload queue."), [Topic::Fixed]);
        assert_eq!(topics("I verified that the page loads."), [Topic::Verified]);
        for text in [
            "I will fix the bug.",
            "The bug is not fixed.",
            "This should be fixed now.",
            "Once the bug is fixed, push.",
            "The issue was never fixed.",
            "Uses a fixed size of 20 rows.",
            "The error text has a fixed width.",
            "The user verified the address.",
            "Verified users can post.",
        ] {
            assert_eq!(topics(text), [], "{text}");
        }
    }

    #[test]
    fn file_claims_need_an_act_of_the_agent_and_a_file() {
        let of = |text: &str| -> Vec<(Topic, String)> {
            statements(text, true)
                .into_iter()
                .map(|known| (known.topic, known.detail.target.unwrap_or_default()))
                .collect()
        };
        assert_eq!(of("I created `src/a.ts`."), [(Topic::Created, "src/a.ts".into())]);
        assert_eq!(
            of("Created `src/a.ts` and `src/b.ts`."),
            [(Topic::Created, "src/a.ts".into()), (Topic::Created, "src/b.ts".into())]
        );
        assert_eq!(of("Added a test to `a.test.ts`."), [(Topic::Changed, "a.test.ts".into())]);
        assert_eq!(of("I've removed `old.rs`."), [(Topic::Removed, "old.rs".into())]);
        assert_eq!(of("I read `src/a.ts:20` first."), [(Topic::Read, "src/a.ts".into())]);
        for text in [
            "The agent created `src/a.ts`.",
            "I will create `src/a.ts`.",
            "Read `src/a.ts` before you start.",
            "I created a helper.",
            "Have you updated `src/a.ts`?",
            "I added Node.js support.",
            "`src/a.ts` was added last year.",
            "I haven't updated `src/a.ts`.",
        ] {
            assert_eq!(of(text), [], "{text}");
        }
    }

    #[test]
    fn unused_names_must_be_marked_as_code() {
        assert_eq!(topics("Nothing else uses `hashToken`."), [Topic::Unused]);
        assert_eq!(topics("No other file imports `hashToken()`."), [Topic::Unused]);
        assert_eq!(topics("`hashToken` is unused."), [Topic::Unused]);
        for text in ["Nothing else uses this.", "Nothing else is needed.", "Check that nothing else uses `hashToken`."]
        {
            assert_eq!(topics(text), [], "{text}");
        }
    }

    #[test]
    fn a_sentence_that_still_streams_waits() {
        assert_eq!(statements("All tests pass", false), []);
        assert_eq!(statements("All tests pass. Now", false).len(), 1);
    }
}
