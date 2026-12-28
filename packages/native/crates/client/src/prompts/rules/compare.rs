//! Lays the draft next to the rules by the words they share. No model is asked, so every match
//! is shown with both texts, and close calls are left out.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use super::gather::Source;
use super::outline::outline;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// The sentence in the draft, with its list mark when it is alone on the line.
    pub range: Range<usize>,
    pub draft: String,
    pub rule: String,
    pub source: String,
}

/// The draft says what a rule already says.
pub type Repeat = Match;
/// The draft asks for what a rule forbids, or the other way round.
pub type Clash = Match;

/// A rule about the same things as the draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Near {
    pub rule: String,
    pub source: String,
    pub sent: bool,
}

/// A sentence of the draft that would hold for every prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standing {
    pub range: Range<usize>,
    /// A list item, ready for AGENTS.md.
    pub rule: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    pub repeats: Vec<Repeat>,
    pub clashes: Vec<Clash>,
    pub near: Vec<Near>,
    pub standing: Vec<Standing>,
}

/// How a line begins that brings a rule into the draft, and one that sets a rule aside.
pub const KEEP: &str = "Keep to this rule: ";
pub const ASIDE: &str = "This once, leave this rule aside: ";

/// More than this is no prompt but a pasted document.
const SENTENCES: usize = 200;
const RULES: usize = 3000;

const STOP: &[&str] = &[
    "a", "an", "the", "this", "that", "these", "those", "it", "its", "to", "of", "in", "on", "at", "for", "from",
    "with", "by", "as", "and", "or", "but", "so", "if", "then", "than", "when", "while", "into", "is", "are", "was",
    "be", "been", "do", "does", "not", "no", "never", "don't", "doesn't", "always", "please", "my", "our", "your",
    "their", "there", "also", "only", "just", "we", "i", "you", "they", "them", "me", "us", "can", "will", "should",
    "would", "could", "must", "have", "has", "up", "out", "any", "all", "some", "every", "each", "sure", "new", "want",
    "need", "needs", "too", "very", "now", "again", "avoid", "without", "ever", "let's", "after", "before", "here",
];

/// Too common to carry a match alone.
const COMMON: &[&str] = &[
    "test", "code", "file", "change", "thing", "work", "user", "error", "name", "line", "function", "project", "page",
    "run", "type", "app", "add", "use", "make", "write", "data", "value", "way", "time", "part", "remove",
];

const NEGATIVE: &[&str] =
    &["not", "never", "no", "don't", "dont", "doesn't", "avoid", "skip", "without", "mustn't", "cannot", "can't"];

struct Word {
    low: String,
    /// The same word in its plainest form.
    stem: String,
    breaks: bool,
}

struct Sentence {
    range: Range<usize>,
    words: Vec<Word>,
    content: HashSet<String>,
    negative: bool,
    question: bool,
}

pub fn compare(draft: &str, sources: &[Source]) -> Reading {
    let mut reading = Reading::default();
    // Lines that name a rule on purpose are not judged by it.
    let mut named: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    for line in draft.split_inclusive('\n') {
        if line.starts_with(KEEP) || line.starts_with(ASIDE) {
            named.push(at..at + line.len());
        }
        at += line.len();
    }
    let is_named = |rule: &str| named.iter().any(|line| draft[line.clone()].contains(rule));
    let said: Vec<Sentence> = sentences(draft, true)
        .into_iter()
        .take(SENTENCES)
        .filter(|sentence| !named.iter().any(|line| line.contains(&sentence.range.start)))
        .collect();
    let mut rules: Vec<(String, &Source, Vec<Sentence>)> = Vec::new();
    for source in sources.iter().filter(|source| source.why != super::Why::Other) {
        let sections = outline(&source.text).into_iter().flat_map(|section| section.rules);
        for rule in sections.filter(|rule| !rule.code).take(RULES) {
            let parts = sentences(&rule.text, false);
            if !is_named(&rule.text) {
                rules.push((rule.text, source, parts));
            }
        }
    }
    let mut used: HashSet<usize> = HashSet::new();
    for sentence in said.iter().filter(|sentence| !sentence.question) {
        let found = |ix: usize| {
            let (rule, source, _) = &rules[ix];
            Match {
                range: sentence.range.clone(),
                draft: draft[sentence.range.clone()].trim().to_owned(),
                rule: rule.clone(),
                source: source.name.clone(),
            }
        };
        let repeat = rules
            .iter()
            .position(|(_, source, parts)| source.why.is_sent() && parts.iter().any(|part| same(sentence, part)));
        if let Some(ix) = repeat {
            used.insert(ix);
            reading.repeats.push(found(ix));
            continue;
        }
        let clash = rules.iter().position(|(_, _, parts)| parts.iter().any(|part| against(sentence, part)));
        if let Some(ix) = clash {
            used.insert(ix);
            reading.clashes.push(found(ix));
        }
    }
    reading.near = near(&said, &rules, &used);
    let known = |range: &Range<usize>| reading.repeats.iter().any(|repeat| repeat.range == *range);
    reading.standing = said
        .iter()
        .filter(|sentence| !sentence.question && !known(&sentence.range))
        .filter_map(|sentence| {
            let rule = standing(draft, sentence)?;
            Some(Standing { range: sentence.range.clone(), rule })
        })
        .collect();
    reading
}

/// The draft without one of its sentences.
pub fn without(draft: &str, range: &Range<usize>) -> Option<String> {
    let (before, after) = (draft.get(..range.start)?, draft.get(range.end..)?);
    draft.get(range.clone())?;
    let alone = (before.is_empty() || before.ends_with('\n')) && (after.is_empty() || after.starts_with(['\n', '\r']));
    let after =
        if alone { after.strip_prefix("\r\n").or_else(|| after.strip_prefix('\n')).unwrap_or(after) } else { after };
    let after = if before.ends_with([' ', '\n']) || before.is_empty() { after.trim_start_matches(' ') } else { after };
    let mut text = format!("{before}{after}");
    // The gap where a paragraph was.
    while text.contains("\n\n\n") {
        text = text.replace("\n\n\n", "\n\n");
    }
    Some(if after.trim().is_empty() { text.trim_end().to_owned() } else { text })
}

/// Splits into sentences. Fenced blocks are left out, and list marks belong to the sentence that
/// has its line to itself.
fn sentences(text: &str, ranges: bool) -> Vec<Sentence> {
    let mut found = Vec::new();
    let mut fence = false;
    let mut at = 0;
    for full in text.split_inclusive('\n') {
        let start = at;
        at += full.len();
        let line = full.trim_end();
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence || trimmed.is_empty() || trimmed.starts_with('>') {
            continue;
        }
        let mut from = 0;
        let bytes = line.as_bytes();
        let first = found.len();
        for (ix, c) in line.char_indices() {
            let ends = matches!(c, '.' | '!' | '?' | ';') && bytes.get(ix + 1).is_none_or(|next| *next == b' ');
            // "1. " is a list mark, "e.g. " a short form.
            let short = c == '.' && {
                let word = line[from..ix].rsplit(' ').next().unwrap_or_default();
                word.chars().all(|c| c.is_ascii_digit()) || matches!(word, "e.g" | "i.e" | "vs")
            };
            if ends && !short {
                push(&mut found, text, start + from..start + ix + 1);
                from = ix + 1;
            }
        }
        push(&mut found, text, start + from..start + line.len());
        if ranges && found.len() == first + 1 {
            found[first].range.start = start;
        }
    }
    found
}

fn push(found: &mut Vec<Sentence>, text: &str, range: Range<usize>) {
    let part = &text[range.clone()];
    let start = range.end - part.trim_start().len();
    let words = words(part);
    if words.is_empty() {
        return;
    }
    let content =
        words.iter().filter(|word| !STOP.contains(&word.low.as_str())).map(|word| word.stem.clone()).collect();
    let negative = words.iter().any(|word| NEGATIVE.contains(&word.low.as_str()));
    let question = part.trim_end().ends_with('?');
    found.push(Sentence { range: start..range.end, words, content, negative, question });
}

fn words(text: &str) -> Vec<Word> {
    let mut found = Vec::new();
    for chunk in text.split_whitespace() {
        let edge = |c: char| !c.is_alphanumeric();
        let core = chunk.trim_matches(edge).to_lowercase().replace('’', "'");
        let breaks = chunk.trim_end_matches(['`', '"', ')']).ends_with([',', ';', ':']);
        if core.is_empty() {
            if let Some(last) = found.last_mut().filter(|_| breaks || chunk == "-") {
                let last: &mut Word = last;
                last.breaks = true;
            }
            continue;
        }
        found.push(Word { stem: stem(&core), low: core, breaks });
    }
    found
}

fn stem(word: &str) -> String {
    let plain = match word {
        "edit" | "modify" | "touch" | "alter" | "editing" | "changing" | "modifying" => "change",
        "create" | "introduce" | "adding" => "add",
        "delete" | "deleting" | "removing" | "drop" => "remove",
        "colour" | "colours" | "colors" => "color",
        "using" => "use",
        "committing" => "commit",
        "pushing" => "push",
        "writing" => "write",
        "running" => "run",
        "exported" | "exporting" => "export",
        _ => "",
    };
    if !plain.is_empty() {
        return plain.to_owned();
    }
    let word = word.strip_suffix("'s").unwrap_or(word);
    if word.contains(['/', '.', '_', '(']) {
        return word.to_owned();
    }
    if let Some(short) = word.strip_suffix("ies").filter(|short| short.len() > 2) {
        return format!("{short}y");
    }
    match word.strip_suffix('s') {
        Some(short) if short.len() > 2 && !short.ends_with(['s', 'u', 'i']) => short.to_owned(),
        _ => word.to_owned(),
    }
}

/// Both say the same: nearly every word of the draft's sentence is in the rule, and most of the
/// rule's in the sentence.
fn same(draft: &Sentence, rule: &Sentence) -> bool {
    if draft.negative != rule.negative || draft.content.len() < 2 {
        return false;
    }
    let shared = draft.content.intersection(&rule.content).count();
    if shared == draft.content.len() && shared == rule.content.len() {
        return true;
    }
    let exact = |word: &&String| word.contains(['/', '_', '.']) || word.bytes().any(|b| b.is_ascii_digit());
    if draft.content.difference(&rule.content).any(|word| exact(&word)) {
        return false;
    }
    shared >= 3 && shared * 4 >= draft.content.len() * 3 && shared * 5 >= rule.content.len() * 3
}

fn against(draft: &Sentence, rule: &Sentence) -> bool {
    if !draft.negative {
        return forbidden(rule).iter().any(|ban| ban.hits(draft));
    }
    // "Skip the tests" against "every fix starts with a test".
    let firm = ["every", "always", "must", "needs", "each", "all"];
    if rule.negative || !rule.words.iter().any(|word| firm.contains(&word.low.as_str())) {
        return false;
    }
    forbidden(draft).iter().any(|ban| {
        !matches!(ban.verb.as_deref(), Some("change" | "remove"))
            && ban.objects.iter().all(|word| rule.content.contains(word))
    })
}

/// One thing a sentence says not to do.
struct Ban {
    verb: Option<String>,
    objects: HashSet<String>,
}

impl Ban {
    fn hits(&self, draft: &Sentence) -> bool {
        let shared = self.objects.intersection(&draft.content).count();
        let enough =
            if self.objects.len() <= 2 { shared == self.objects.len() } else { shared * 4 >= self.objects.len() * 3 };
        let telling = self.objects.len() > 1 || self.objects.iter().all(|word| !COMMON.contains(&word.as_str()));
        let has = |verbs: &[&str]| verbs.iter().any(|verb| draft.content.contains(*verb));
        let same = match self.verb.as_deref() {
            Some("change") => {
                has(&["change", "refactor", "rename", "rewrite", "update", "fix", "move", "clean", "remove"])
            }
            Some("remove") => has(&["remove"]),
            Some("add" | "use" | "make" | "write") => has(&[
                "add",
                "use",
                "make",
                "write",
                "switch",
                "convert",
                "put",
                "install",
                "set",
                "implement",
                "build",
            ]),
            _ => true,
        };
        enough && telling && same
    }
}

fn forbidden(sentence: &Sentence) -> Vec<Ban> {
    let words = &sentence.words;
    let low = |ix: usize| words.get(ix).map_or("", |word| word.low.as_str());
    let mut bans = Vec::new();
    for ix in 0..words.len() {
        let opens = ix == 0 || words[ix - 1].breaks;
        let from = match low(ix) {
            "never" | "don't" | "dont" | "avoid" | "skip" => ix + 1,
            "no" if opens => ix + 1,
            "not" if opens || matches!(low(ix - 1), "do" | "must" | "should" | "does") => ix + 1,
            "instead" if low(ix + 1) == "of" => ix + 2,
            "rather" if low(ix + 1) == "than" => ix + 2,
            _ => continue,
        };
        let mut end = from;
        while end < words.len() {
            if ["without", "unless", "until", "except", "when", "if", "but", "because", "instead", "rather"]
                .contains(&low(end))
            {
                break;
            }
            end += 1;
            if words[end - 1].breaks {
                break;
            }
        }
        // "Unless I ask": a prompt that names it is the asking.
        let tail = words[end.min(words.len())..].iter().take(8);
        let asked = ["ask", "asking", "asked", "told", "say", "permission", "request", "requested", "approval"];
        if tail.clone().any(|word| asked.contains(&word.low.as_str())) {
            continue;
        }
        let mut verb = None;
        for (n, part) in words[from.min(end)..end].split(|word| word.low == "or").enumerate() {
            let mut part = part.iter().filter(|word| !STOP.contains(&word.low.as_str())).peekable();
            let acts = ["change", "remove", "add", "use", "make", "write"];
            if let Some(first) = part.next_if(|word| acts.contains(&word.stem.as_str())) {
                verb = Some(first.stem.clone());
            } else if n > 0 && part.peek().is_none() {
                continue;
            }
            let objects: HashSet<String> = part.map(|word| word.stem.clone()).collect();
            if !objects.is_empty() {
                bans.push(Ban { verb: verb.clone(), objects });
            }
        }
    }
    bans
}

/// The rules that share the rarest words with the draft.
fn near(said: &[Sentence], rules: &[(String, &Source, Vec<Sentence>)], used: &HashSet<usize>) -> Vec<Near> {
    let draft: HashSet<&String> = said.iter().flat_map(|sentence| &sentence.content).collect();
    let mut known: HashMap<&String, usize> = HashMap::new();
    let content: Vec<HashSet<&String>> =
        rules.iter().map(|(_, _, parts)| parts.iter().flat_map(|part| &part.content).collect()).collect();
    for words in &content {
        for word in words {
            *known.entry(word).or_default() += 1;
        }
    }
    let mut scored: Vec<(f32, usize)> = content
        .iter()
        .enumerate()
        .filter(|(ix, _)| !used.contains(ix))
        .filter_map(|(ix, words)| {
            let shared: Vec<&&String> =
                words.iter().filter(|word| draft.contains(**word) && !COMMON.contains(&word.as_str())).collect();
            let named = shared.iter().any(|word| word.contains(['/', '.', '_']) && word.len() > 4);
            let score: f32 = shared.iter().map(|word| (1. + rules.len() as f32 / known[**word] as f32).ln()).sum();
            (shared.len() > 1 || named).then_some((score, ix))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(3)
        .map(|(_, ix)| {
            let (rule, source, _) = &rules[ix];
            Near { rule: rule.clone(), source: source.name.clone(), sent: source.why.is_sent() }
        })
        .collect()
}

/// The sentence as a rule of its own, when it is meant for more than this prompt.
fn standing(draft: &str, sentence: &Sentence) -> Option<String> {
    let words = &sentence.words;
    let low = |ix: usize| words.get(ix).map_or("", |word| word.low.as_str());
    let lead = words
        .iter()
        .take_while(|word| {
            ["please", "and", "also", "remember", "to", "you", "should", "must", "note", "but"]
                .contains(&word.low.as_str())
        })
        .count();
    // "It always fails" tells of a bug, "always run the tests" is a rule.
    let begins = matches!(low(lead), "always" | "never") || (low(lead) == "don't" && low(lead + 1) == "ever");
    let phrases = [
        "from now on",
        "in this project",
        "in this repo",
        "in this codebase",
        "every time you",
        "whenever you",
        "in general",
        "as a rule",
        "we always",
        "we never",
    ];
    let text = draft.get(sentence.range.clone())?.trim();
    let flat = text.to_lowercase();
    if words.len() < 3 || !(begins || phrases.iter().any(|phrase| flat.contains(phrase))) {
        return None;
    }
    let text = text.trim_start_matches(['-', '*', '+', ' ']);
    let drop = ["please ", "also ", "and ", "but ", "remember to ", "from now on, ", "from now on "];
    let mut text = text;
    while let Some(rest) = drop.iter().find_map(|word| {
        let head = text.get(..word.len())?;
        head.eq_ignore_ascii_case(word).then(|| &text[word.len()..])
    }) {
        text = rest.trim_start();
    }
    let mut chars = text.chars();
    let first = chars.next()?.to_uppercase();
    let end = if text.ends_with(['.', '!', ':']) { "" } else { "." };
    Some(format!("- {first}{}{end}", chars.as_str()))
}
