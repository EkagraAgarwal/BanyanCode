//! Places where an agent weighed options and chose, found by how it words them.
//!
//! Only the agents' own prose is read: no code blocks, tool output or prompts. The rules would
//! rather miss a decision than make one up.

use std::collections::HashSet;

use super::case::{Case, started, touches};
use super::why::{self, Agent, Check, Spot, Verdict};
use crate::model::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Options were named and one was taken.
    Weighed,
    /// Something was turned down or picked outright.
    Settled,
    /// What was done before turned out not to be enough.
    Corrected,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub spot: Spot,
    pub path: String,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    pub spot: Spot,
    pub kind: Kind,
    /// Said out loud instead of thought.
    pub said: bool,
    pub chosen: Option<String>,
    pub rejected: Vec<String>,
    pub reason: Option<String>,
    /// The sentences this was read from.
    pub quote: String,
    /// The agent named the options, and only its next edit shows which one it took.
    pub inferred: bool,
    /// What was edited next, by the agent or by the agents it started for it.
    pub edits: Vec<Change>,
    /// The first check after those edits.
    pub check: Option<Check>,
    /// Index of a later decision that turned this one down.
    pub revised: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Backing {
    /// The first check that passed after it.
    Passed(Check),
    /// Checks ran after it and none passed. This is the last one.
    Failed(Check),
    /// The file it names was read later.
    Read {
        spot: Spot,
        path: String,
    },
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Assumption {
    pub spot: Spot,
    pub said: bool,
    pub quote: String,
    /// The words that gave it away.
    pub cue: String,
    pub backing: Backing,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Decisions {
    pub agents: Vec<Agent>,
    /// Oldest first.
    pub decisions: Vec<Decision>,
    pub assumptions: Vec<Assumption>,
    pub start: Millis,
    /// Pieces of the agents' prose that were read.
    pub read: usize,
    /// How many of those were thoughts. Not every model sends them.
    pub thoughts: usize,
}

/// A record in the order things happened.
enum Step<'a> {
    Prose { text: &'a str, at: Millis, said: bool },
    Tool(&'a ToolPart),
    Turn,
}

pub fn decisions(case: &Case) -> Decisions {
    let checks = why::checks(case);
    let mut found =
        Decisions { agents: why::agents(case), start: case.span().map_or(0.0, |span| span.0), ..Default::default() };
    let steps: Vec<Vec<Step>> = case.records.iter().map(|record| steps(&record.messages)).collect();
    for (agent, own) in steps.iter().enumerate() {
        for (ix, step) in own.iter().enumerate() {
            let Step::Prose { text, at, said } = step else { continue };
            found.read += 1;
            found.thoughts += usize::from(!said);
            let spot = Spot { agent, at: *at };
            let sentences = sentences(text);
            let forks = forks(&sentences);
            let (edits, written) =
                if forks.is_empty() { Default::default() } else { followed(case, &steps, agent, ix) };
            for fork in forks {
                let Some(fork) = fork.settle(&written) else { continue };
                let last = edits.iter().map(|edit| edit.spot.at).fold(*at, f64::max);
                let check = checks.iter().find(|check| !edits.is_empty() && check.started_after(last)).cloned();
                found.decisions.push(Decision {
                    spot: spot.clone(),
                    kind: fork.kind,
                    said: *said,
                    chosen: fork.chosen,
                    rejected: fork.rejected,
                    reason: fork.reason,
                    quote: fork.quote,
                    inferred: fork.inferred,
                    edits: edits.clone(),
                    check,
                    revised: None,
                });
            }
            for sentence in &sentences {
                let Some(cue) = unsure(sentence) else { continue };
                found.assumptions.push(Assumption {
                    spot: spot.clone(),
                    said: *said,
                    quote: sentence.text.clone(),
                    cue,
                    backing: backing(case, &checks, sentence, *at),
                });
            }
        }
    }
    found.decisions.sort_by(|a, b| a.spot.at.total_cmp(&b.spot.at));
    found.assumptions.sort_by(|a, b| a.spot.at.total_cmp(&b.spot.at));
    for later in 1..found.decisions.len() {
        let turned: Vec<HashSet<String>> = found.decisions[later].rejected.iter().map(|text| stems(text)).collect();
        // The latest decision it speaks of is the one it turns down.
        let earlier = (0..later).rev().find(|ix| {
            let chosen = found.decisions[*ix].chosen.as_deref().map(stems).unwrap_or_default();
            found.decisions[*ix].spot.at < found.decisions[later].spot.at
                && turned.iter().any(|words| words.iter().any(|word| word.len() > 4) && words.is_subset(&chosen))
        });
        if let Some(earlier) = earlier {
            found.decisions[earlier].revised = Some(later);
        }
    }
    found
}

fn steps(messages: &[Message]) -> Vec<Step<'_>> {
    let mut steps = Vec::new();
    for message in messages {
        match &message.body {
            MessageBody::User { .. } | MessageBody::Synthetic { .. } => steps.push(Step::Turn),
            MessageBody::Assistant(assistant) => {
                for part in &assistant.content {
                    steps.push(match part {
                        Part::Reasoning { text, time } => {
                            let at = time.map_or(message.time.created, |time| time.completed.unwrap_or(time.created));
                            Step::Prose { text, at, said: false }
                        }
                        Part::Text { text } => {
                            let at = message.time.completed.unwrap_or(message.time.created);
                            Step::Prose { text, at, said: true }
                        }
                        Part::Tool(tool) => Step::Tool(tool),
                        Part::Unknown => continue,
                    });
                }
            }
            _ => {}
        }
    }
    steps
}

/// The edits between a thought and the next one, with the text they added. When the agent edits
/// nothing itself, the edits of the agents it started in between.
fn followed(case: &Case, steps: &[Vec<Step>], agent: usize, from: usize) -> (Vec<Change>, String) {
    let after = &steps[agent][from + 1..];
    let calls = |ends: fn(&Step) -> bool| -> Vec<&ToolPart> {
        let next = after.iter().take_while(|step| !ends(step));
        next.filter_map(|step| if let Step::Tool(tool) = step { Some(*tool) } else { None }).collect()
    };
    let own = changes(case, agent, &calls(|step| matches!(step, Step::Turn | Step::Prose { said: false, .. })));
    if !own.0.is_empty() {
        return own;
    }
    // A lead that speaks up between two agents it starts has moved on to the next thing.
    let calls = calls(|step| !matches!(step, Step::Tool(_)));
    let mut all = (Vec::new(), String::new());
    for child in calls.iter().filter_map(|tool| case.position(started(tool)?)) {
        let calls: Vec<&ToolPart> = case.records[child].calls().map(|(_, tool)| tool).collect();
        let (edits, written) = changes(case, child, &calls);
        all.0.extend(edits);
        all.1.push_str(&written);
    }
    all.0.sort_by(|a, b| a.spot.at.total_cmp(&b.spot.at));
    all
}

fn changes(case: &Case, agent: usize, calls: &[&ToolPart]) -> (Vec<Change>, String) {
    let directory = &case.records[agent].info.location.directory;
    let (mut edits, mut written) = (Vec::new(), String::new());
    for tool in calls {
        if ToolKind::of(&tool.name) != ToolKind::Edit || !matches!(tool.state, ToolState::Completed { .. }) {
            continue;
        }
        let spot = Spot { agent, at: tool.time.completed.unwrap_or(tool.time.created) };
        for touch in touches(tool, directory) {
            for line in touch.patch.iter().flat_map(|patch| patch.lines()) {
                if let Some(line) = line.strip_prefix('+') {
                    written.push_str(line);
                    written.push('\n');
                }
            }
            let (path, additions, deletions) = (touch.path, touch.additions, touch.deletions);
            edits.push(Change { spot: spot.clone(), path, additions, deletions });
        }
    }
    (edits, written)
}

/// Words that say something was not checked. The first one found counts.
const UNSURE: &[&str] = &[
    "i assume",
    "i am assuming",
    "i'm assuming",
    "assuming that",
    "assuming the",
    "my assumption",
    "presumably",
    "probably",
    "most likely",
    "is likely",
    "are likely",
    "should be fine",
    "should be enough",
    "should be safe",
    "should work",
    "should still work",
    "may be needed",
    "may need",
    "might need",
    "i believe",
    "i guess",
    "as far as i can tell",
    "i have not run",
    "i haven't run",
    "have not been run",
    "i did not run",
    "i didn't run",
    "i have not tested",
    "i haven't tested",
    "i have not checked",
    "i haven't checked",
    "i have not verified",
    "i haven't verified",
    "not tested",
    "untested",
    "could not verify",
    "could not test",
];

fn unsure(sentence: &Sentence) -> Option<String> {
    let low = &sentence.low;
    let (at, cue) = UNSURE.iter().filter_map(|cue| Some((find(low, cue)?, *cue))).min()?;
    // "I will check it rather than assuming that" is the opposite.
    let before = &low[..at];
    let careful = ["rather than ", "instead of ", "without ", "not ", "never ", "don't "];
    if careful.iter().any(|word| before.ends_with(word)) || sentence.text.trim_end().ends_with('?') {
        return None;
    }
    sentence.text.get(at..at + cue.len()).map(str::to_owned)
}

fn backing(case: &Case, checks: &[Check], sentence: &Sentence, at: Millis) -> Backing {
    let named: Vec<String> = sentence
        .text
        .split(|c: char| c.is_whitespace() || "`'\"(),;:".contains(c))
        .map(|word| word.trim_matches(['.', '*']).to_lowercase())
        .filter(|word| {
            let end = word.rsplit_once('.').map(|(_, end)| end).unwrap_or_default();
            (1..=8).contains(&end.len()) && end.chars().all(|c| c.is_ascii_alphanumeric()) && word.len() > end.len() + 2
        })
        .collect();
    if !named.is_empty() {
        let read = case.calls().into_iter().find_map(|call| {
            let done = call.tool.time.completed.filter(|_| call.tool.time.created >= at)?;
            if ToolKind::of(&call.tool.name) != ToolKind::Read || matches!(call.tool.state, ToolState::Error { .. }) {
                return None;
            }
            let directory = &case.records[call.record].info.location.directory;
            let path = touches(call.tool, directory).into_iter().next()?.path;
            let low = path.to_lowercase();
            let same = |name: &String| low == *name || low.ends_with(&format!("/{name}"));
            named.iter().any(same).then_some(Backing::Read { spot: Spot { agent: call.record, at: done }, path })
        });
        if let Some(read) = read {
            return read;
        }
    }
    let mut after = checks.iter().filter(|check| check.started_after(at) && check.verdict != Verdict::Running);
    let first = after.clone().find(|check| check.verdict == Verdict::Passed);
    match (first, after.next_back()) {
        (Some(passed), _) => Backing::Passed(passed.clone()),
        (_, Some(failed)) => Backing::Failed(failed.clone()),
        _ => Backing::Nothing,
    }
}

/// One sentence, and the same bytes in lower case with everything quoted blanked out.
#[derive(Clone, Debug, PartialEq)]
struct Sentence {
    text: String,
    low: String,
}

/// Prose cut into sentences. Code blocks, tables, headings and quoted lines are left out.
fn sentences(text: &str) -> Vec<Sentence> {
    let mut blocks: Vec<String> = vec![String::new()];
    let mut fenced = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            blocks.push(String::new());
            continue;
        }
        if fenced {
            continue;
        }
        if line.is_empty() || line.starts_with(['|', '#', '>']) {
            blocks.push(String::new());
            continue;
        }
        let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let item = ["- ", "* ", "+ ", "\u{2022} "].iter().find_map(|mark| line.strip_prefix(mark));
        let numbered = line[digits..].strip_prefix(". ").or(line[digits..].strip_prefix(") ")).filter(|_| digits > 0);
        if item.or(numbered).is_some() {
            blocks.push(String::new());
        }
        let Some(block) = blocks.last_mut() else { continue };
        if !block.is_empty() {
            block.push(' ');
        }
        block.push_str(item.or(numbered).unwrap_or(line));
    }
    blocks.iter().flat_map(|block| cut(&block.replace(['\u{2019}', '\u{2018}'], "'").replace("**", ""))).collect()
}

fn cut(block: &str) -> Vec<Sentence> {
    const SHORT: &[&str] = &["e.g", "i.e", "etc", "vs", "approx", "cf"];
    let mut found = Vec::new();
    let (mut from, mut code) = (0, false);
    let mut chars = block.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        code ^= c == '`';
        if code || !matches!(c, '.' | '!' | '?') {
            continue;
        }
        let ends = chars.peek().is_none_or(|(_, next)| next.is_whitespace());
        let word = block[from..at].rsplit(|c: char| c.is_whitespace() || c == '(').next().unwrap_or_default();
        if !ends || SHORT.contains(&word.to_lowercase().as_str()) {
            continue;
        }
        found.push(&block[from..=at]);
        from = at + 1;
    }
    found.push(&block[from..]);
    found.into_iter().map(str::trim).filter(|text| !text.is_empty()).map(Sentence::new).collect()
}

impl Sentence {
    fn new(text: &str) -> Self {
        let mut low = String::with_capacity(text.len());
        let mut quote: Option<char> = None;
        for c in text.chars() {
            let opens = match c {
                '`' | '"' => Some(c),
                '\u{201c}' => Some('\u{201d}'),
                _ => None,
            };
            if quote == Some(c) {
                quote = None;
                low.push(c);
            } else if quote.is_some() {
                low.push(if c.is_ascii() { '_' } else { c });
            } else {
                quote = opens.filter(|end| text.matches(*end).count() > usize::from(*end == c));
                low.push(c.to_ascii_lowercase());
            }
        }
        Self { text: text.to_owned(), low }
    }

    /// The words between two places, without the punctuation around them.
    fn piece(&self, from: usize, to: usize) -> Option<String> {
        let text = self.text.get(from..to)?.trim().trim_matches([',', '.', ';', ':', '!', '?']).trim();
        let text = ["(1) ", "(2) ", "(3) ", "(a) ", "(b) ", "(c) "]
            .iter()
            .fold(text, |text, mark| text.trim_start_matches(mark));
        text.chars().any(char::is_alphanumeric).then(|| text.to_owned())
    }
}

/// Where `words` stands in `low` as whole words.
fn find(low: &str, words: &str) -> Option<usize> {
    let bytes = low.as_bytes();
    let letter = |at: Option<usize>| at.and_then(|at| bytes.get(at)).is_some_and(u8::is_ascii_alphanumeric);
    low.match_indices(words).map(|(at, _)| at).find(|at| {
        let first = words.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric);
        let last = words.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric);
        !(first && letter(at.checked_sub(1))) && !(last && letter(Some(at + words.len())))
    })
}

/// The first of `cues` in the sentence: where it starts and where it ends.
fn first(low: &str, cues: &[&str]) -> Option<(usize, usize)> {
    cues.iter()
        .filter_map(|cue| find(low, cue).map(|at| (at, at + cue.len())))
        .min_by_key(|(from, to)| (*from, std::cmp::Reverse(*to)))
}

const CHOICE: &[&str] = &[
    "i will go with",
    "i'll go with",
    "i will use",
    "i'll use",
    "i will",
    "i'll",
    "i am going to",
    "i'm going to",
    "i am going with",
    "i'm going with",
    "going with",
    "let me",
    "let's",
    "i decided to",
    "i have decided to",
    "i decided on",
    "i chose to",
    "i chose",
    "i picked",
    "i opted for",
    "i opted to",
    "i went with",
    "i prefer to",
    "i prefer",
    "i used",
    "i kept",
    "we should",
    "i should",
    "i need to",
    "it is better to",
    "it's better to",
    "better to",
];
/// These alone say that something was decided.
const PICKED: &[&str] = &[
    "i will go with",
    "i'll go with",
    "i'm going with",
    "i am going with",
    "i decided on",
    "i opted for",
    "i opted to",
    "i went with",
    "decision:",
    "decision recorded:",
];
/// "The simplest fix is to": any of the first with any of the second.
const BEST: &[&str] = &["simplest", "cleanest", "safest", "smallest", "best", "better", "right", "easiest"];
const WAY: &[&str] = &["fix is", "change is", "option is", "way is", "approach is", "solution is", "move is"];
const AGAINST: &[&str] = &["decided against", "decided not to", "chose not to", "ruled out", "opted not to"];
const OVER: &[&str] = &["instead of", "rather than", "as opposed to"];
const SHORTFALL: &[&str] = &[
    "is not enough",
    "isn't enough",
    "are not enough",
    "is not sufficient",
    "isn't sufficient",
    "will not work",
    "won't work",
    "does not work",
    "doesn't work",
    "cannot work",
    "can't work",
];
const NEED: &[&str] =
    &["it needs", "it has to", "it must", "we need to", "we need", "i need to", "this needs", "that needs"];
/// Where a clause that says what is done stops and the next one begins.
const STOPS: &[&str] = &[
    "instead",
    "rather than",
    "as opposed to",
    "because",
    " since ",
    ", as ",
    ", but ",
    ", so ",
    ", which",
    "; ",
    ", and then",
    ", then",
];
/// Looking around is not a decision about the work.
const LOOKING: &[&str] = &[
    "look", "read", "check", "search", "grep", "open", "view", "see", "find", "list", "inspect", "examine", "stop",
    "report", "verify", "confirm", "scan", "explore", "trace", "ask", "wait", "start", "run", "rerun", "try", "first",
    "take", "review", "test",
];
/// "Instead of guessing" turns nothing down.
const HOLLOW: &[&str] = &[
    "guess",
    "guessing",
    "assume",
    "assuming",
    "hoping",
    "speculating",
    "waiting",
    "relying",
    "trusting",
    "later",
    "just",
    "blindly",
    "making",
    "asking",
];
/// "Return null instead of throwing" says what the code does, not what was weighed.
const BEHAVES: &[&str] =
    &["return", "returns", "expect", "expects", "throw", "show", "shows", "print", "display", "say", "says", "get"];

#[derive(Debug)]
struct Fork {
    kind: Kind,
    chosen: Option<String>,
    rejected: Vec<String>,
    reason: Option<String>,
    quote: String,
    /// Options nobody has chosen between yet.
    open: Vec<String>,
    inferred: bool,
}

impl Fork {
    /// When the options were left open, the text written next shows which one was taken.
    fn settle(mut self, written: &str) -> Option<Self> {
        if self.open.is_empty() {
            return Some(self);
        }
        let written = stems(written);
        let hits = |option: &String| stems(option).iter().filter(|word| written.contains(*word)).count();
        let scores: Vec<usize> = self.open.iter().map(hits).collect();
        let best = scores.iter().copied().max().unwrap_or_default();
        let taken = scores.iter().position(|score| *score == best && best > 0);
        let sure = scores.iter().filter(|score| **score == best).count() == 1;
        match taken.filter(|_| sure) {
            Some(taken) => {
                self.chosen = Some(self.open.remove(taken));
                self.rejected.append(&mut self.open);
                self.inferred = true;
            }
            // Both stay possible, so both are shown as what it settled for.
            None if self.kind == Kind::Corrected => self.chosen = Some(self.open.join(", or ")),
            None => return None,
        }
        Some(self)
    }
}

fn forks(sentences: &[Sentence]) -> Vec<Fork> {
    let mut forks = Vec::new();
    let mut from = 0;
    while from < sentences.len() {
        let fork = weighed(sentences, from)
            .or_else(|| corrected(sentences, from))
            .or_else(|| picked(sentences, from))
            .or_else(|| contrast(sentences, from));
        match fork {
            Some((fork, next)) => {
                forks.push(fork);
                from = next.max(from + 1);
            }
            None => from += 1,
        }
    }
    forks
}

fn quote(sentences: &[Sentence]) -> String {
    sentences.iter().map(|sentence| sentence.text.as_str()).collect::<Vec<_>>().join(" ")
}

/// "I could A, or B. C, so I will A."
fn weighed(sentences: &[Sentence], from: usize) -> Option<(Fork, usize)> {
    let sentence = &sentences[from];
    let low = &sentence.low;
    let (at, start) = first(
        low,
        &[
            "i could either",
            "we could either",
            "i could",
            "we could",
            "i should either",
            "i should",
            "options are to",
            "options are",
            "options:",
            "approaches:",
            "two ways:",
            "either",
        ],
    )?;
    if low[at..].starts_with("i could not") || find(low, "if").is_some_and(|condition| condition < at) {
        return None;
    }
    // The choice can already be in the same sentence.
    let turn = first(&low[start..], &[", so i will", ", so i'll", ", but i will", ", but i'll", "; i will", "; i'll"]);
    let end = turn.map_or(low.len(), |(turn, _)| start + turn);
    let options = options(sentence, start, end)?;
    if options.iter().any(|option| looks(option)) {
        return None;
    }
    let mut last = from;
    for (ix, sentence) in sentences.iter().enumerate().skip(from).take(3) {
        let begin = if ix == from { end } else { 0 };
        let Some(choice) = choice(sentence, begin) else { continue };
        let instead = find(&sentence.low[begin..], "instead").is_some();
        let words = stems(&choice.text);
        let hits: Vec<usize> = options.iter().map(|option| stems(option).intersection(&words).count()).collect();
        let best = hits.iter().copied().max().unwrap_or_default();
        let taken = hits.iter().position(|hit| *hit == best).filter(|_| best > 0);
        if taken.is_none() && !instead {
            break;
        }
        let rejected = options.iter().enumerate().filter(|(ix, _)| Some(*ix) != taken).map(|(_, text)| text.clone());
        // "Drop it" says less than the option it stands for.
        let short = choice.text.split_whitespace().count() < 3;
        let chosen = taken.filter(|_| short).map_or(choice.text.clone(), |taken| options[taken].clone());
        let reason = choice.reason.or_else(|| {
            let between = sentences[from + 1..ix.max(from + 1)].last()?;
            between.piece(0, between.text.len())
        });
        let fork = Fork {
            kind: Kind::Weighed,
            chosen: Some(chosen),
            rejected: rejected.collect(),
            reason,
            quote: quote(&sentences[from..=ix]),
            open: Vec::new(),
            inferred: false,
        };
        return Some((fork, ix + 1));
    }
    if turn.is_some() {
        last += 1;
    }
    let fork = Fork {
        kind: Kind::Weighed,
        chosen: None,
        rejected: Vec::new(),
        reason: None,
        quote: sentence.text.clone(),
        open: options,
        inferred: false,
    };
    Some((fork, last + 1))
}

/// "A is not enough. It needs B."
fn corrected(sentences: &[Sentence], from: usize) -> Option<(Fork, usize)> {
    let sentence = &sentences[from];
    let (at, end) = first(&sentence.low, SHORTFALL)?;
    let head = &sentence.low[..at];
    // "The level is read committed, so the recheck is not enough": the reason, then what fell short.
    let clause = [", so ", ", but ", ". ", "; "].iter().filter_map(|mark| Some(head.rfind(mark)? + mark.len())).max();
    let short = sentence.piece(clause.unwrap_or(0), at)?;
    if hollow(&short) || short.split_whitespace().count() > 9 {
        return None;
    }
    let reason = because(sentence, end).or_else(|| {
        let clause = clause?;
        let joint = head[..clause].trim_end().rfind(',').unwrap_or(clause);
        sentence.piece(0, joint)
    });
    for (ix, next) in sentences.iter().enumerate().skip(from).take(2) {
        let begin = if ix == from { end } else { 0 };
        let need = first(&next.low[begin..], NEED).map(|(_, to)| begin + to);
        let (text, open) = match need {
            Some(start) => {
                let end = stop(&next.low, start);
                let open = options(next, start, end).unwrap_or_default();
                (next.piece(start, end), open)
            }
            None => match choice(next, begin) {
                Some(choice) => (Some(choice.text), Vec::new()),
                None => continue,
            },
        };
        let Some(text) = text.filter(|text| !looks(text) && !bare(text)) else { continue };
        let earlier = sentences[..from].last().filter(|_| reason.is_none());
        let start = from - usize::from(earlier.is_some());
        let reason = reason.or_else(|| earlier.and_then(|earlier| earlier.piece(0, earlier.text.len())));
        let fork = Fork {
            kind: Kind::Corrected,
            chosen: open.is_empty().then_some(text),
            rejected: vec![short],
            reason,
            quote: quote(&sentences[start..=ix]),
            open,
            inferred: false,
        };
        return Some((fork, ix + 1));
    }
    None
}

/// "The simplest fix is to A", "I went with A", "I decided against B".
fn picked(sentences: &[Sentence], from: usize) -> Option<(Fork, usize)> {
    let sentence = &sentences[from];
    let low = &sentence.low;
    let skipped = first(low, &["i'll skip", "i will skip", "i am skipping", "i'm skipping"]);
    let skipped = skipped.filter(|(_, start)| because(sentence, *start).is_some());
    if let Some((at, start)) = first(low, AGAINST).or(skipped) {
        if !mine(low) {
            return None;
        }
        let end = stop(low, start);
        let named = sentence.piece(start, end)?;
        let because = because(sentence, start);
        let clause = low[..at].rfind(", so ").or_else(|| low[..at].rfind(", and "));
        let before = clause.and_then(|clause| sentence.piece(0, clause));
        let vague = ["it", "that", "this", "them", "doing that", "doing so"].contains(&lower(&named));
        let rejected = if vague { subject(sentence, clause.unwrap_or(at)) } else { Some(named) }?;
        // "I decided against it" follows what was done instead. Without a pronoun it stands alone.
        let earlier = sentences[..from].last().filter(|earlier| {
            vague && earlier.text.chars().count() < 160 && !earlier.low.ends_with('?') && !unsettled(&earlier.low)
        });
        let chosen = choice(sentence, end)
            .map(|choice| choice.text)
            .or_else(|| earlier.and_then(|earlier| earlier.piece(0, earlier.text.len())));
        let start = if earlier.is_some() && chosen.is_some() { from - 1 } else { from };
        let fork = Fork {
            kind: Kind::Settled,
            chosen,
            rejected: vec![rejected],
            reason: because.or(before),
            quote: quote(&sentences[start..=from]),
            open: Vec::new(),
            inferred: false,
        };
        return Some((fork, from + 1));
    }
    let (at, start) = first(low, PICKED).or_else(|| best(low))?;
    let end = stop(low, start);
    let chosen = sentence.piece(start, end).filter(|text| !looks(text) && !hollow(text))?;
    let mut fork = Fork {
        kind: Kind::Settled,
        chosen: Some(chosen),
        rejected: over(sentence).into_iter().collect(),
        reason: because(sentence, start).or_else(|| before_so(sentence, at)),
        quote: sentence.text.clone(),
        open: Vec::new(),
        inferred: false,
    };
    if let Some((chosen, others)) = fork.chosen.as_deref().and_then(|label| labelled(&sentences[..from], label)) {
        fork.chosen = Some(chosen);
        fork.rejected.extend(others);
    }
    let mut next = from + 1;
    // "The simplest fix is A. B does that, rather than C."
    if fork.rejected.is_empty()
        && let Some(after) = sentences.get(next)
        && let Some(rejected) = over(after)
        && let Some((at, _)) = first(&after.low, OVER)
    {
        let does = first(&after.low[..at], &["does that", "does this", "does it", "gives that", "do that"]);
        if let Some(better) = does.and_then(|(to, _)| after.piece(0, to)) {
            fork.reason = fork.reason.or_else(|| sentence.piece(0, sentence.text.len()));
            fork.chosen = Some(better);
        }
        fork.rejected.push(rejected);
        fork.quote = quote(&sentences[from..=next]);
        next += 1;
    }
    // A simple statement of intent with nothing against it and no reason is a plan, not a decision.
    let said = first(low, &["decision:", "decision recorded:"]).is_some();
    (said || !fork.rejected.is_empty() || fork.reason.is_some()).then_some((fork, next))
}

/// Where "the simplest fix is to" stands.
fn best(low: &str) -> Option<(usize, usize)> {
    BEST.iter().find_map(|word| {
        let at = find(low, word)?;
        let rest = low[at + word.len()..].strip_prefix(' ')?;
        let way = WAY.iter().find(|way| rest.starts_with(**way))?;
        let end = at + word.len() + 1 + way.len();
        Some((at, end + if low[end..].starts_with(" to ") { 4 } else { 0 }))
    })
}

/// What "option 2" stood for, and the options beside it.
fn labelled(sentences: &[Sentence], label: &str) -> Option<(String, Vec<String>)> {
    let named: Vec<(String, String)> = sentences
        .iter()
        .rev()
        .take(6)
        .filter_map(|sentence| {
            sentence.low.strip_prefix("option ")?;
            let (at, end) = first(&sentence.low, &[":", " is to ", " is "])?;
            Some((sentence.low[..at].to_owned(), sentence.piece(end, sentence.text.len())?))
        })
        .collect();
    let label = label.to_ascii_lowercase();
    let taken = named.iter().position(|(name, _)| *name == label)?;
    let others = named.iter().enumerate().filter(|(ix, _)| *ix != taken).map(|(_, (_, text))| text.clone());
    Some((named[taken].1.clone(), others.rev().collect()))
}

/// "I will A instead of B, because C."
fn contrast(sentences: &[Sentence], from: usize) -> Option<(Fork, usize)> {
    let sentence = &sentences[from];
    let low = &sentence.low;
    let choice = choice(sentence, 0)?;
    if looks(&choice.text) {
        return None;
    }
    // "It takes an id instead of a name, so I will fix the caller" turns no name down.
    let own = first(low, OVER).is_some_and(|(at, _)| at == 0 || at > choice.at);
    let rejected = match over(sentence).filter(|_| own) {
        Some(rejected) => {
            let behaves = |word: &str| BEHAVES.contains(&lower(word));
            if choice.text.split_whitespace().any(behaves) {
                return None;
            }
            rejected
        }
        // "A is too slow, so I will B instead."
        None if first(low, OVER).is_some() => return None,
        None => {
            let at = find(low, "instead").filter(|at| *at > choice.at && !low[*at..].starts_with("instead of"))?;
            let considered = first(&low[..choice.at], &["i considered", "i thought about", "i looked at", "i tried"]);
            let named = considered.and_then(|(_, start)| {
                sentence.piece(start, first(&low[start..], &[", ", " but "]).map(|(end, _)| start + end)?)
            });
            let so = || low[..at].find(", so ").or_else(|| low[..at].find("; "));
            named.or_else(|| subject(sentence, so()?)).filter(|text| !hollow(text))?
        }
    };
    let fork = Fork {
        kind: Kind::Settled,
        chosen: Some(choice.text),
        rejected: vec![rejected],
        reason: choice.reason,
        quote: sentence.text.clone(),
        open: Vec::new(),
        inferred: false,
    };
    Some((fork, from + 1))
}

struct Choice {
    at: usize,
    text: String,
    reason: Option<String>,
}

/// What the agent says it does, from `begin` on.
fn choice(sentence: &Sentence, begin: usize) -> Option<Choice> {
    let low = sentence.low.get(begin..)?;
    let (at, to) = first(low, CHOICE).map(|(at, to)| (begin + at, begin + to))?;
    let rest = sentence.low[to..].trim_start();
    if rest.starts_with("not ") || rest.starts_with("never ") {
        return None;
    }
    // "I will use X" reads better as "use X".
    let start = if sentence.low[..to].ends_with(" use") { to - 3 } else { to };
    let mut text = sentence.piece(start, stop(&sentence.low, to))?;
    for filler in ["now ", "just ", "simply ", "therefore ", "then "] {
        text = text.strip_prefix(filler).map(str::to_owned).unwrap_or(text);
    }
    let reason = because(sentence, to).or_else(|| before_so(sentence, at));
    Some(Choice { at, text, reason })
}

/// What stands before ", so I will".
fn before_so(sentence: &Sentence, at: usize) -> Option<String> {
    let head = sentence.low.get(..at)?;
    let joint =
        head.rfind(", so ").or_else(|| head.rfind(", so").filter(|joint| joint + 4 >= head.trim_end().len()))?;
    sentence.piece(0, joint)
}

fn because(sentence: &Sentence, from: usize) -> Option<String> {
    let low = sentence.low.get(from..)?;
    let (_, to) = first(low, &["because", ", since", " since "])?;
    let start = from + to;
    let end = first(&sentence.low[start..], &[", so i", "; "]).map_or(sentence.low.len(), |(at, _)| start + at);
    sentence.piece(start, end)
}

/// What stands after "instead of" or "rather than", when it is a real alternative.
fn over(sentence: &Sentence) -> Option<String> {
    let (_, start) = first(&sentence.low, OVER)?;
    let end = stop(&sentence.low, start).min(
        [", ", " so that ", " to keep "]
            .iter()
            .filter_map(|mark| Some(start + sentence.low[start..].find(mark)?))
            .min()
            .unwrap_or(usize::MAX),
    );
    sentence.piece(start, end).filter(|text| !hollow(text))
}

fn stop(low: &str, from: usize) -> usize {
    first(&low[from..], STOPS).map_or(low.len(), |(at, _)| from + at)
}

/// Two or more things joined by "or".
fn options(sentence: &Sentence, from: usize, to: usize) -> Option<Vec<String>> {
    let low = sentence.low.get(from..to)?;
    let at = low.match_indices(" or ").map(|(at, _)| at).find(|at| {
        let before = low[..*at].rsplit(' ').next().unwrap_or_default();
        let after = low[at + 4..].split([' ', ',', '.']).next().unwrap_or_default();
        const COUNTS: &[&str] = &["one", "two", "three", "four", "a", "more", "whether", "sooner", "1", "2", "3"];
        !COUNTS.contains(&before) && !["not", "so", "more", "less", "later", "two", "three"].contains(&after)
    })?;
    let mut list: Vec<String> = Vec::new();
    // "A, B, or C" names three things. "Do A, B or C" cannot be told from one thing with a list in it.
    let mut start = from;
    if low[..at].ends_with(',') {
        for (comma, _) in low[..at - 1].match_indices(", ") {
            list.extend(sentence.piece(start, from + comma));
            start = from + comma + 2;
        }
    }
    list.extend(sentence.piece(start, from + at));
    list.extend(sentence.piece(from + at + 4, to));
    let real = list.len() > 1 && list.iter().all(|text| !stems(text).is_empty() && text.chars().count() < 140);
    real.then_some(list)
}

/// Who or what the first clause is about: "Caching" in "Caching would hide the problem".
fn subject(sentence: &Sentence, end: usize) -> Option<String> {
    let low = sentence.low.get(..end)?;
    const VERBS: &[&str] = &[
        " would ", " could ", " is ", " are ", " will ", " does ", " do ", " has ", " can ", " cannot ", " can't ",
        " needs ", " takes ", " makes ", " blocks ", " breaks ",
    ];
    let at = VERBS.iter().filter_map(|verb| low.find(verb)).min()?;
    let text = sentence.piece(0, at)?;
    let vague = ["it", "that", "this", "they", "there", "i", "we", "the file", "the user"];
    (!vague.contains(&lower(&text)) && text.split_whitespace().count() <= 8).then_some(text)
}

fn mine(low: &str) -> bool {
    ["i ", "i'", "we "].iter().any(|word| low.starts_with(word) || low.contains(&format!(" {word}")))
}

/// Still open, so it is not what was done.
fn unsettled(low: &str) -> bool {
    first(low, &["i could", "we could", "maybe", "perhaps", "might", "probably"]).is_some()
}

/// Looking around, or picking a tool to do it with.
fn looks(text: &str) -> bool {
    const TOOLS: &[&str] = &["grep", "sed", "tool", "ripgrep", "rg", "glob", "subagent"];
    let tool = |word: &str| TOOLS.iter().any(|tool| word.trim_matches('`').eq_ignore_ascii_case(tool));
    let first = text.split_whitespace().next();
    first.is_some_and(|word| LOOKING.contains(&lower(word))) || text.split_whitespace().any(tool)
}

/// "Update it" says too little on its own.
fn bare(text: &str) -> bool {
    matches!(text.split_whitespace().collect::<Vec<_>>()[..], [_, "it" | "this" | "that" | "them"])
}

fn hollow(text: &str) -> bool {
    let first = text.split_whitespace().next().unwrap_or_default();
    HOLLOW.contains(&lower(first)) || !text.split(|c: char| !c.is_alphabetic()).any(|word| word.len() > 2)
}

/// `text` as one of the lower-case words in the lists above, or nothing they hold.
fn lower(text: &str) -> &'static str {
    const LISTS: &[&[&str]] = &[
        LOOKING,
        HOLLOW,
        BEHAVES,
        &["it", "that", "this", "them", "they", "there", "i", "we", "the file", "the user", "doing that", "doing so"],
    ];
    LISTS.iter().copied().flatten().find(|word| word.eq_ignore_ascii_case(text)).copied().unwrap_or("")
}

/// The words that carry meaning, cut short so that "patching" meets "patch".
fn stems(text: &str) -> HashSet<String> {
    const SMALL: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "from", "into", "one", "its", "will", "would", "can", "not",
        "use", "using", "are", "was", "has", "have", "but", "then", "them", "than", "now", "own",
    ];
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|word| word.chars().count() > 2 && !SMALL.contains(&word.as_str()))
        .map(|word| {
            let cut = ["ing", "ed", "es", "s"].iter().find_map(|end| word.strip_suffix(end));
            cut.filter(|stem| stem.chars().count() > 2).map_or(word.clone(), str::to_owned)
        })
        .collect()
}

/// The decisions as a Markdown record, ready to paste into a repository.
pub fn markdown(found: &Decisions, title: &str, clock: impl Fn(Millis) -> String) -> String {
    let who = |agent: usize| found.agents.get(agent).map_or("an agent", |agent| agent.name.as_str());
    let when = |at: Millis| format!("{} into the session", clock(at - found.start));
    let mut out = format!("# Decisions: {title}\n\n");
    out.push_str("Found by wording in what the agents thought and said, so some can be missing.\n");
    for (ix, decision) in found.decisions.iter().enumerate() {
        out.push_str(&format!("\n## {}. {}\n\n", ix + 1, heading(decision)));
        out.push_str(&format!("- By: {}, {}\n", who(decision.spot.agent), when(decision.spot.at)));
        if let Some(chosen) = &decision.chosen {
            let note = if decision.inferred { " (read from the edit that followed)" } else { "" };
            out.push_str(&format!("- Chosen: {chosen}{note}\n"));
        }
        for (ix, rejected) in decision.rejected.iter().enumerate() {
            out.push_str(&format!(
                "- {}: {rejected}\n",
                if decision.fell_short(ix) { "Not enough" } else { "Turned down" }
            ));
        }
        if let Some(reason) = &decision.reason {
            out.push_str(&format!("- Reason: {reason}\n"));
        }
        if !decision.edits.is_empty() {
            let mut paths: Vec<String> = Vec::new();
            for edit in &decision.edits {
                let path = format!("`{}`", edit.path);
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
            out.push_str(&format!("- Edited next: {}\n", paths.join(", ")));
        }
        if let Some(check) = &decision.check {
            let verdict = match check.verdict {
                Verdict::Passed => "passed",
                Verdict::Failed => "failed",
                Verdict::Running => "still running",
            };
            out.push_str(&format!("- Next check: `{}`, {verdict}\n", check.command));
        }
        if let Some(revised) = decision.revised {
            out.push_str(&format!("- Revised by decision {}\n", revised + 1));
        }
        out.push_str(&format!("\n> {}\n", decision.quote));
    }
    if found.decisions.is_empty() {
        out.push_str("\nNone found.\n");
    }
    if !found.assumptions.is_empty() {
        out.push_str("\n## Assumptions\n\n");
        for assumption in &found.assumptions {
            let after = match &assumption.backing {
                Backing::Passed(check) => format!("`{}` passed after it", check.command),
                Backing::Failed(check) => format!("`{}` failed after it", check.command),
                Backing::Read { path, .. } => format!("`{path}` was read after it"),
                Backing::Nothing => "nothing checked it".into(),
            };
            let (who, when) = (who(assumption.spot.agent), when(assumption.spot.at));
            out.push_str(&format!("- \"{}\" ({who}, {when}): {after}\n", assumption.quote));
        }
    }
    out
}

impl Decision {
    /// Whether a turned down option is what was done before, and not an alternative.
    pub fn fell_short(&self, rejected: usize) -> bool {
        self.kind == Kind::Corrected && rejected == 0
    }
}

/// A decision in one line.
pub fn heading(decision: &Decision) -> String {
    let text = match (&decision.chosen, decision.rejected.first()) {
        (Some(chosen), _) => chosen.clone(),
        (None, Some(rejected)) => format!("Not {rejected}"),
        _ => decision.quote.clone(),
    };
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or(text)
}
