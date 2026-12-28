//! Finds steps that took time or money and led nowhere, and what to write down so that it
//! happens less. All times and costs are estimates.
//!
//! The server gives the cost of a whole message, so its calls and its text share that cost evenly.
//! Every finding names the shares and the stretches of time it covers. Totals take each share and
//! each second once, however many findings cover it.

use std::cell::OnceCell;

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use super::case::{Case, rough_tokens, started};
use super::receipts::log::{Deed, Ran, cut, deed};
use super::receipts::words::{alike, bag, shared};
use super::receipts::{Evidence, evidence};
use crate::model::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    SameFailure,
    Rework,
    UnusedAgent,
    Waiting,
    Reread,
    ReadByMany,
    BadInput,
    Provider,
    Bulky,
    Unfinished,
}

impl Kind {
    pub const ALL: [Self; 10] = [
        Self::SameFailure,
        Self::Rework,
        Self::UnusedAgent,
        Self::Waiting,
        Self::Reread,
        Self::ReadByMany,
        Self::BadInput,
        Self::Provider,
        Self::Bulky,
        Self::Unfinished,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SameFailure => "Run again, nothing changed",
            Self::Rework => "Edits written twice",
            Self::UnusedAgent => "Work nobody used",
            Self::Waiting => "Nobody working",
            Self::Reread => "Read again, unchanged",
            Self::ReadByMany => "Read by several agents",
            Self::BadInput => "Calls with wrong input",
            Self::Provider => "Provider trouble",
            Self::Bulky => "Long output, not used",
            Self::Unfinished => "Stopped before the end",
        }
    }

    /// A line for AGENTS.md or an agent's prompt.
    pub fn advice(self) -> &'static str {
        match self {
            Self::SameFailure => {
                "When a command fails, change something before you run it again. If it fails the same way twice, look at the setup it needs."
            }
            Self::Rework => "Decide where a change belongs before the first edit, then write it once.",
            Self::UnusedAgent => {
                "Wait for a helper's answer before you start work that depends on it, and say what you took from it."
            }
            Self::Waiting => {
                "Ask all open questions at once, and go on with the next step as soon as a helper is done."
            }
            Self::Reread => "Do not read a file again when nobody changed it since. Use what you have already read.",
            Self::ReadByMany => {
                "When you hand over a task, include the lines of code it is about, not just the file name."
            }
            Self::BadInput => {
                "Read the exact lines right before you edit them, and check that a path exists before you use it."
            }
            Self::Provider => {
                "After a provider error, wait or switch to another model instead of starting the step over."
            }
            Self::Bulky => "Limit long output: read only the lines you need, and cut command output with a filter.",
            Self::Unfinished => "Before you stop, run the checks once and list what is still open.",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub kind: Kind,
    pub text: String,
    /// About how long it took, in milliseconds.
    pub time: Millis,
    /// About what it cost.
    pub cost: f64,
    pub evidence: Vec<Evidence>,
    shares: Vec<Share>,
    loads: Vec<(usize, f64)>,
    spans: Vec<(Millis, Millis)>,
}

/// One call, or the text, of one message.
type Share = (usize, usize);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// The dearest first.
    pub findings: Vec<Finding>,
    /// Lost time and money, with nothing counted twice.
    pub time: Millis,
    pub cost: f64,
    /// Time in which the session was at work, without breaks before the user's next message.
    pub total_time: Millis,
    pub total_cost: f64,
    pub partial: bool,
    pub running: bool,
    pub steps: usize,
    /// Where the lost stretches lie in the time at work, from 0 to 1, with the finding they belong to.
    pub strip: Vec<(f32, f32, usize)>,
}

/// What one kind of waste adds up to over several sessions.
#[derive(Clone, Debug, PartialEq)]
pub struct Habit {
    pub kind: Kind,
    pub times: usize,
    pub sessions: usize,
    pub time: Millis,
    pub cost: f64,
}

/// The kinds that show up in most sessions first.
pub fn habits(reports: &[Report]) -> Vec<Habit> {
    let mut habits: Vec<Habit> = Kind::ALL
        .into_iter()
        .filter_map(|kind| {
            let mut habit = Habit { kind, times: 0, sessions: 0, time: 0.0, cost: 0.0 };
            for report in reports {
                let found: Vec<Finding> = report.findings.iter().filter(|found| found.kind == kind).cloned().collect();
                habit.times += found.len();
                habit.sessions += usize::from(!found.is_empty());
                habit.time += found.iter().map(|found| found.time).sum::<f64>();
                habit.cost += found.iter().map(|found| found.cost).sum::<f64>();
            }
            (habit.times > 0).then_some(habit)
        })
        .collect();
    habits.sort_by(|a, b| {
        b.sessions
            .cmp(&a.sessions)
            .then(b.times.cmp(&a.times))
            .then(b.cost.total_cmp(&a.cost))
            .then(b.time.total_cmp(&a.time))
    });
    habits
}

/// Rules for AGENTS.md, one per kind.
pub fn rules(kinds: &[Kind]) -> String {
    let mut text = String::from("## Working habits\n\n");
    for kind in kinds {
        text.push_str(&format!("- {}\n", kind.advice()));
    }
    text
}

/// A gap in which no agent worked counts from this length on.
const PAUSE: Millis = 30_000.0;
/// An output is long from about this many tokens on.
const LONG: f64 = 4_000.0;

/// One assistant message, with its agent.
struct Turn<'a> {
    record: usize,
    message: &'a Message,
    assistant: &'a Assistant,
    end: Millis,
    /// Calls, plus one for text if there is any.
    shares: usize,
}

struct Step {
    deed: Deed,
    share: Share,
    input: Value,
    name: String,
}

/// The words of one message: what was written, sent to a tool or changed in a file.
struct Said {
    record: usize,
    at: Millis,
    /// The assistant message it stands for.
    turn: Option<usize>,
    words: FxHashSet<String>,
}

struct Log<'a> {
    case: &'a Case,
    turns: Vec<Turn<'a>>,
    /// By the time they ended.
    steps: Vec<Step>,
    /// Only some findings need the words, and they take the longest to collect.
    said: OnceCell<Vec<Said>>,
}

impl<'a> Log<'a> {
    fn new(case: &'a Case, now: Millis) -> Self {
        let (mut turns, mut steps) = (Vec::new(), Vec::new());
        for (ix, record) in case.records.iter().enumerate() {
            for (message, assistant) in record.assistants() {
                let turn = turns.len();
                let mut calls = 0;
                for part in &assistant.content {
                    let Part::Tool(tool) = part else { continue };
                    if let Some(deed) = deed(ix, tool, &record.info.location.directory) {
                        let input = tool.state.input().cloned().unwrap_or_default();
                        steps.push(Step { deed, share: (turn, calls), input, name: tool.name.clone() });
                    }
                    calls += 1;
                }
                let text =
                    assistant.content.iter().any(|part| matches!(part, Part::Text { text } if !text.trim().is_empty()));
                let end = message.time.completed.unwrap_or(now).max(message.time.created);
                turns.push(Turn { record: ix, message, assistant, end, shares: (calls + usize::from(text)).max(1) });
            }
        }
        steps.sort_by(|a, b| a.deed.end.total_cmp(&b.deed.end));
        Self { case, turns, steps, said: OnceCell::new() }
    }

    fn said(&self) -> &[Said] {
        self.said.get_or_init(|| {
            let mut said = Vec::new();
            // Turns were collected in this same order.
            let mut turns = 0..self.turns.len();
            for (record, entry) in self.case.records.iter().enumerate() {
                for message in &entry.messages {
                    let words = match &message.body {
                        MessageBody::User { text, .. } | MessageBody::Synthetic { text, .. } => bag(text),
                        MessageBody::Assistant(assistant) => {
                            let texts = assistant.content.iter().filter_map(|part| match part {
                                Part::Text { text } | Part::Reasoning { text, .. } => Some(bag(text)),
                                _ => None,
                            });
                            texts.flatten().collect()
                        }
                        _ => continue,
                    };
                    let turn = matches!(message.body, MessageBody::Assistant(_)).then(|| turns.next()).flatten();
                    said.push(Said { record, at: message.time.created, turn, words });
                }
            }
            let place: FxHashMap<usize, usize> =
                said.iter().enumerate().filter_map(|(ix, said)| Some((said.turn?, ix))).collect();
            for step in &self.steps {
                if let Some(said) = place.get(&step.share.0).and_then(|ix| said.get_mut(*ix)) {
                    said.words.extend(bag(&step.input.to_string()));
                    said.words.extend(step.deed.words.iter().cloned());
                }
            }
            said
        })
    }

    fn agent(&self, record: usize) -> &str {
        self.case.records[record].agent()
    }

    fn show(&self, step: &Step) -> Evidence {
        evidence(self.case, &step.deed, if step.deed.ran == Ran::Failed { 2 } else { 0 })
    }

    /// Whether an edit to this path, by anyone, ended between two moments.
    fn changed(&self, path: Option<&str>, from: Millis, to: Millis) -> bool {
        self.steps.iter().any(|step| {
            step.deed.is_edit()
                && step.deed.end > from
                && step.deed.start < to
                && path.is_none_or(|path| step.deed.touches.iter().any(|touch| touch.path == path))
        })
    }

    /// Whether the agent's memory of the session was shortened between two moments.
    fn compacted(&self, record: usize, from: Millis, to: Millis) -> bool {
        self.case.records[record].messages.iter().any(|message| {
            matches!(message.body, MessageBody::Compaction { .. })
                && message.time.created >= from
                && message.time.created <= to
        })
    }

    /// The time some shares took. A message whose calls are all covered counts with its thinking.
    fn spans_of(&self, shares: &[Share]) -> Vec<(Millis, Millis)> {
        let mut by_turn: FxHashMap<usize, FxHashSet<usize>> = FxHashMap::default();
        for (turn, nth) in shares {
            by_turn.entry(*turn).or_default().insert(*nth);
        }
        let mut spans = Vec::new();
        for (ix, covered) in by_turn {
            let turn = &self.turns[ix];
            if covered.len() >= turn.shares {
                spans.push((turn.message.time.created, turn.end));
                continue;
            }
            let calls = self.steps.iter().filter(|step| step.share.0 == ix && covered.contains(&step.share.1));
            spans.extend(calls.map(|step| (step.deed.start, step.deed.end)));
        }
        spans
    }

    fn find(&self, kind: Kind, text: String, shares: Vec<Share>, evidence: Vec<Evidence>) -> Finding {
        let spans = self.spans_of(&shares);
        self.weigh(Finding { kind, text, time: 0.0, cost: 0.0, evidence, shares, loads: Vec::new(), spans })
    }

    fn weigh(&self, mut finding: Finding) -> Finding {
        finding.time = length(&finding.spans);
        finding.cost = self.sum(std::slice::from_ref(&finding));
        finding
    }

    /// The cost of everything some findings cover, each part of it once.
    fn sum(&self, findings: &[Finding]) -> f64 {
        let shares: FxHashSet<Share> = findings.iter().flat_map(|finding| finding.shares.iter().copied()).collect();
        let mut whole: FxHashMap<usize, f64> = FxHashMap::default();
        for (turn, _) in &shares {
            *whole.entry(*turn).or_default() += 1.0 / self.turns[*turn].shares as f64;
        }
        // Long outputs weigh on messages that may be covered already, so they only take from the rest.
        let mut rest: FxHashMap<usize, f64> = FxHashMap::default();
        for (turn, part) in findings.iter().flat_map(|finding| &finding.loads) {
            *rest.entry(*turn).or_insert(1.0) *= 1.0 - part.clamp(0.0, 1.0);
        }
        let turns: FxHashSet<usize> = whole.keys().chain(rest.keys()).copied().collect();
        turns
            .into_iter()
            .map(|turn| {
                let covered = whole.get(&turn).copied().unwrap_or_default().min(1.0);
                let part = covered + (1.0 - covered) * (1.0 - rest.get(&turn).copied().unwrap_or(1.0));
                self.turns[turn].assistant.cost.unwrap_or_default() * part
            })
            .fold(0.0, |all, part| all + part)
    }
}

/// Overlapping stretches joined into one, in order.
fn joined(spans: &[(Millis, Millis)]) -> Vec<(Millis, Millis)> {
    let mut spans: Vec<(Millis, Millis)> = spans.iter().copied().filter(|(from, to)| to > from).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut found: Vec<(Millis, Millis)> = Vec::new();
    for (from, to) in spans {
        match found.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => found.push((from, to)),
        }
    }
    found
}

fn length(spans: &[(Millis, Millis)]) -> Millis {
    joined(spans).iter().map(|(from, to)| to - from).fold(0.0, |all, part| all + part)
}

/// The parts of `spans` inside `frames`, which must be joined.
fn within(spans: &[(Millis, Millis)], frames: &[(Millis, Millis)]) -> Vec<(Millis, Millis)> {
    let cut = |span: &(Millis, Millis)| {
        let span = *span;
        frames.iter().map(move |frame| (span.0.max(frame.0), span.1.min(frame.1))).filter(|(from, to)| to > from)
    };
    spans.iter().flat_map(cut).collect()
}

/// What the session lost up to `now`, which is the moment being looked at.
pub fn report(case: &Case, now: Millis) -> Report {
    let log = Log::new(case, now);
    let frames = at_work(case, &log);
    let mut findings = Vec::new();
    same_failure(&log, &mut findings);
    rework(&log, &mut findings);
    unused(&log, &mut findings);
    waiting(&log, &frames, &mut findings);
    reread(&log, &mut findings);
    read_by_many(&log, &mut findings);
    bad_input(&log, &mut findings);
    provider(&log, &mut findings);
    bulky(&log, &mut findings);
    unfinished(case, &log, &mut findings);

    let total_time = length(&frames);
    let messages: f64 = log.turns.iter().filter_map(|turn| turn.assistant.cost).sum();
    // The totals of a session are today's, so they do not fit a moment in its past.
    let past = case.records.iter().any(|record| record.info.time.updated > now + 1_000.0);
    let reported: f64 = case.records.iter().map(|record| record.info.cost).sum();
    let total_cost = if past { messages } else { messages.max(reported) };
    for finding in &mut findings {
        finding.time = length(&within(&finding.spans, &frames));
    }
    let weight = |finding: &Finding| {
        finding.time / total_time.max(1.0) + if total_cost > 0.0 { finding.cost / total_cost } else { 0.0 }
    };
    findings.sort_by(|a, b| weight(b).total_cmp(&weight(a)).then(a.kind.cmp(&b.kind)));
    let strip = strip(&findings, &frames, total_time);
    let spans: Vec<(Millis, Millis)> = findings.iter().flat_map(|finding| finding.spans.iter().copied()).collect();
    Report {
        time: length(&within(&spans, &frames)),
        cost: log.sum(&findings).min(total_cost),
        findings,
        total_time,
        total_cost,
        partial: case.is_partial(),
        running: log.turns.iter().any(|turn| turn.message.time.completed.is_none()),
        steps: log.steps.len(),
        strip,
    }
}

/// Places the findings on a line that leaves out the user's breaks.
fn strip(findings: &[Finding], frames: &[(Millis, Millis)], total: Millis) -> Vec<(f32, f32, usize)> {
    let mut strip = Vec::new();
    for (ix, finding) in findings.iter().enumerate() {
        let mut before = 0.0;
        for frame in frames {
            for (from, to) in joined(&within(&finding.spans, &[*frame])) {
                let place = |at: Millis| ((before + at - frame.0) / total.max(1.0)) as f32;
                strip.push((place(from), place(to), ix));
            }
            before += frame.1 - frame.0;
        }
    }
    strip
}

/// From each of the user's messages to the last thing done before the next one.
fn at_work(case: &Case, log: &Log) -> Vec<(Millis, Millis)> {
    let Some(root) = case.root() else { return Vec::new() };
    let mut asked: Vec<Millis> = root
        .messages
        .iter()
        .filter(|message| matches!(message.body, MessageBody::User { .. }))
        .map(|message| message.time.created)
        .collect();
    let first = log.turns.iter().map(|turn| turn.message.time.created).fold(f64::INFINITY, f64::min);
    if !first.is_finite() {
        return Vec::new();
    }
    if asked.first().is_none_or(|asked| *asked > first) {
        asked.insert(0, first);
    }
    let mut frames = Vec::new();
    for (ix, &from) in asked.iter().enumerate() {
        let next = asked.get(ix + 1).copied().unwrap_or(f64::INFINITY);
        let last = log
            .turns
            .iter()
            .filter(|turn| turn.message.time.created < next && turn.end > from)
            .map(|turn| turn.end.min(next))
            .fold(from, f64::max);
        frames.push((from, last));
    }
    joined(&frames)
}

fn times(count: usize) -> String {
    match count {
        2 => "twice".into(),
        count => format!("{count} times"),
    }
}

/// Output without durations, which differ on every run.
fn steady(output: &str) -> String {
    let timing = |word: &&str| {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        !(word.starts_with(|c: char| c.is_ascii_digit()) && (word.ends_with("ms") || word.ends_with('s')))
    };
    output.split_whitespace().filter(timing).collect::<Vec<_>>().join(" ")
}

/// The same command with the same end, and no edit in between.
fn same_failure(log: &Log, findings: &mut Vec<Finding>) {
    let mut chains: Vec<Vec<&Step>> = Vec::new();
    for step in &log.steps {
        let deed = &step.deed;
        if !matches!(deed.kind, ToolKind::Shell | ToolKind::Verify) || deed.target.is_empty() {
            continue;
        }
        let again =
            chains.iter_mut().rev().find(|chain| chain.last().is_some_and(|last| last.deed.target == deed.target));
        if let Some(chain) = again
            && let Some(last) = chain.last()
            && last.deed.ran == deed.ran
            && (deed.ran == Ran::Failed || (!deed.checks.is_empty() && last.deed.record == deed.record))
            && steady(&last.deed.output) == steady(&deed.output)
            && !log.changed(None, last.deed.start, deed.start)
        {
            chain.push(step);
            continue;
        }
        chains.push(vec![step]);
    }
    for chain in chains.into_iter().filter(|chain| chain.len() > 1) {
        let end = if chain[0].deed.ran == Ran::Failed { "failed the same way each time" } else { "passed each time" };
        let command = cut(chain[0].deed.target.lines().next().unwrap_or_default(), 80);
        let text = format!("{command} ran {} with no edit in between and {end}.", times(chain.len()));
        let shares = chain[1..].iter().map(|step| step.share).collect();
        findings.push(log.find(Kind::SameFailure, text, shares, chain.iter().map(|step| log.show(step)).collect()));
    }
}

/// Lines that say something: not blank, not only brackets.
fn told(lines: impl Iterator<Item = String>) -> Vec<String> {
    lines
        .map(|line| line.trim().to_owned())
        .filter(|line| line.chars().filter(|c| c.is_alphanumeric()).count() >= 3)
        .collect()
}

fn side(patch: &str, mark: char) -> Vec<String> {
    let header = if mark == '+' { "+++" } else { "---" };
    told(
        patch
            .lines()
            .filter(|line| line.starts_with(mark) && !line.starts_with(header))
            .map(|line| line[1..].to_owned()),
    )
}

fn rework(log: &Log, findings: &mut Vec<Finding>) {
    let edits: Vec<&Step> = log.steps.iter().filter(|step| step.deed.is_edit()).collect();
    for (ix, first) in edits.iter().enumerate() {
        for touch in &first.deed.touches {
            let Some(patch) = touch.patch.as_deref() else { continue };
            let added = side(patch, '+');
            if added.is_empty() {
                continue;
            }
            // The first later edit of this file that takes most of these lines out again.
            let later = edits[ix + 1..].iter().find_map(|later| {
                let touch = later.deed.touches.iter().find(|other| other.path == touch.path)?;
                let patch = touch.patch.as_deref()?;
                let removed = side(patch, '-');
                let gone = added.iter().filter(|line| removed.contains(line)).count();
                (gone * 2 > added.len()).then(|| (*later, side(patch, '+')))
            });
            let Some((later, back)) = later else { continue };
            let before = side(patch, '-');
            let undone = !before.is_empty() && before.iter().all(|line| back.contains(line));
            let how = if undone { "taken back" } else { "rewritten" };
            let who = if later.deed.record == first.deed.record {
                String::new()
            } else {
                format!(" by {}", log.agent(later.deed.record))
            };
            let text = format!("An edit to {} was {how}{who} in a later edit.", touch.path);
            findings.push(log.find(Kind::Rework, text, vec![first.share], vec![log.show(first), log.show(later)]));
            break;
        }
    }
}

/// A helper that changed no file, and whose answer leaves no mark on anything done afterwards.
fn unused(log: &Log, findings: &mut Vec<Finding>) {
    let case = log.case;
    for (ix, record) in case.records.iter().enumerate().skip(1) {
        let Some(parent) = record.info.parent.as_deref().and_then(|parent| case.position(parent)) else { continue };
        let turns: Vec<usize> = (0..log.turns.len()).filter(|turn| log.turns[*turn].record == ix).collect();
        let done = turns.iter().all(|turn| log.turns[*turn].message.time.completed.is_some());
        let edits = log.steps.iter().any(|step| step.deed.record == ix && step.deed.is_edit());
        let helpers = case.records.iter().any(|other| other.info.parent.as_ref() == Some(&record.info.id));
        let Some(end) = turns.iter().map(|turn| log.turns[*turn].end).reduce(f64::max) else { continue };
        if !done || edits || helpers {
            continue;
        }
        let answer = turns.iter().rev().find_map(|turn| {
            log.turns[*turn].assistant.content.iter().rev().find_map(|part| match part {
                Part::Text { text } => Some(text.as_str()),
                _ => None,
            })
        });
        let went_on = log.turns.iter().any(|turn| turn.record == parent && turn.message.time.created >= end);
        let Some(answer) = answer.filter(|_| went_on) else { continue };
        // What the parent knew before the answer came does not show that it used the answer.
        let known = || log.said().iter().filter(|said| said.record == parent && said.at < end);
        let mut news = bag(answer);
        news.retain(|word| {
            word.chars().count() >= 5 && !known().any(|said| said.words.iter().any(|other| alike(word, other)))
        });
        let name = record.agent().to_lowercase();
        let used = log
            .said()
            .iter()
            .filter(|said| said.record != ix && said.at >= end)
            .any(|said| said.words.contains(&name) || !shared(&news, &said.words).is_empty());
        if news.len() < 4 || used {
            continue;
        }
        let task = log.steps.iter().find(|step| {
            step.deed.kind == ToolKind::Agent && step.deed.record == parent && {
                case.records[parent]
                    .calls()
                    .any(|(_, tool)| tool.time.created == step.deed.start && started(tool) == Some(&*record.info.id))
            }
        });
        let shares: Vec<Share> =
            turns.iter().flat_map(|turn| (0..log.turns[*turn].shares).map(|nth| (*turn, nth))).collect();
        let text = format!(
            "Nothing done later seems to use what {} found for \"{}\".",
            record.agent(),
            cut(record.title(), 80)
        );
        let mut evidence: Vec<Evidence> = task.map(|step| log.show(step)).into_iter().collect();
        evidence.push(Evidence {
            session: record.info.id.clone(),
            agent: record.agent().to_owned(),
            at: end,
            kind: ToolKind::Other,
            what: format!("Its answer: {}", cut(answer.lines().next().unwrap_or_default(), 160)),
            lines: Vec::new(),
            failed: false,
        });
        findings.push(log.find(Kind::UnusedAgent, text, shares, evidence));
    }
}

fn waiting(log: &Log, frames: &[(Millis, Millis)], findings: &mut Vec<Finding>) {
    let busy = joined(&log.turns.iter().map(|turn| (turn.message.time.created, turn.end)).collect::<Vec<_>>());
    let gaps = busy.windows(2).map(|pair| (pair[0].1, pair[1].0));
    let mut gaps: Vec<_> = gaps.filter(|gap| length(&within(&[*gap], frames)) >= PAUSE).collect();
    let spans = gaps.clone();
    gaps.sort_by(|a, b| (b.1 - b.0).total_cmp(&(a.1 - a.0)));
    let around: Vec<(&Turn, &Turn)> = gaps
        .iter()
        .take(3)
        .filter_map(|gap| {
            let before = log.turns.iter().find(|turn| turn.end == gap.0)?;
            Some((before, log.turns.iter().find(|turn| turn.message.time.created == gap.1)?))
        })
        .collect();
    let Some((before, after)) = around.first() else { return };
    let between = |before: &Turn, after: &Turn| {
        let (left, right) = (log.agent(before.record), log.agent(after.record));
        if before.record == after.record {
            format!("between two steps of {left}")
        } else {
            format!("after {left} was done and before {right} went on")
        }
    };
    let place = between(before, after);
    let text = match gaps.len() {
        1 => format!("No agent worked for a while, {place}. The log does not say why."),
        count => format!("No agent worked for {count} stretches. The longest was {place}. The log does not say why."),
    };
    let evidence = around.iter().map(|(before, after)| Evidence {
        session: log.case.records[after.record].info.id.clone(),
        agent: log.agent(after.record).to_owned(),
        at: after.message.time.created,
        kind: ToolKind::Other,
        what: format!(
            "Quiet for {}s, {}",
            ((after.message.time.created - before.end) / 1_000.0).round(),
            between(before, after)
        ),
        lines: Vec::new(),
        failed: false,
    });
    let evidence = evidence.collect();
    let (shares, loads) = (Vec::new(), Vec::new());
    findings.push(log.weigh(Finding {
        kind: Kind::Waiting,
        text,
        time: 0.0,
        cost: 0.0,
        evidence,
        shares,
        loads,
        spans,
    }));
}

/// The same read or search by the same agent, with nothing changed since.
fn reread(log: &Log, findings: &mut Vec<Finding>) {
    let looks = |step: &&Step| {
        matches!(step.deed.kind, ToolKind::Read | ToolKind::Search)
            && step.deed.ran != Ran::Failed
            && !step.deed.target.is_empty()
    };
    let mut chains: Vec<Vec<&Step>> = Vec::new();
    for step in log.steps.iter().filter(looks) {
        let record = step.deed.record;
        let same = |chain: &&mut Vec<&Step>| {
            chain
                .last()
                .is_some_and(|last| last.deed.record == record && last.name == step.name && last.input == step.input)
        };
        if let Some(chain) = chains.iter_mut().rev().find(same)
            && let Some(last) = chain.last()
        {
            let path = (step.deed.kind == ToolKind::Read).then_some(step.deed.target.as_str());
            let (from, to) = (last.deed.start, step.deed.start);
            if !log.changed(path, from, to) && !log.compacted(record, from, to) {
                chain.push(step);
                continue;
            }
        }
        chains.push(vec![step]);
    }
    for chain in chains.into_iter().filter(|chain| chain.len() > 1) {
        let first = &chain[0].deed;
        let who = log.agent(first.record);
        let count = times(chain.len());
        let text = if first.kind == ToolKind::Read {
            format!("{who} read {} {count}, though it had not changed.", first.target)
        } else {
            format!("{who} searched for {} {count}, though nothing had changed.", cut(&first.target, 80))
        };
        let shares = chain[1..].iter().map(|step| step.share).collect();
        findings.push(log.find(Kind::Reread, text, shares, chain.iter().map(|step| log.show(step)).collect()));
    }
}

/// A file read by an agent and again by the helpers it sent off, or by three agents and more.
fn read_by_many(log: &Log, findings: &mut Vec<Finding>) {
    let mut files: Vec<(&str, Vec<&Step>)> = Vec::new();
    for step in log.steps.iter().filter(|step| step.deed.kind == ToolKind::Read && step.deed.ran != Ran::Failed) {
        let path = step.deed.target.as_str();
        let known = files.iter_mut().rev().find(|(known, _)| *known == path);
        match known {
            Some((_, reads))
                if !reads.last().is_some_and(|last| log.changed(Some(path), last.deed.start, step.deed.start)) =>
            {
                // Reading twice by the same agent is a finding of its own.
                if reads.iter().all(|read| read.deed.record != step.deed.record) {
                    reads.push(step);
                }
            }
            _ => files.push((path, vec![step])),
        }
    }
    for (path, reads) in files {
        let parent = |step: &Step| {
            let parent = log.case.records[step.deed.record].info.parent.as_deref();
            parent.and_then(|parent| log.case.position(parent))
        };
        let handed = reads[1..].iter().any(|step| parent(step) == Some(reads[0].deed.record));
        if reads.len() < 2 || !(handed || reads.len() > 2) {
            continue;
        }
        let names: Vec<&str> = reads.iter().map(|step| log.agent(step.deed.record)).collect();
        let list = match &names[..] {
            [first, second] => format!("{first} and {second} both"),
            [rest @ .., last] => format!("{} and {last} each", rest.join(", ")),
            [] => continue,
        };
        let text = format!("{list} read {path} while it stayed the same.");
        let shares = reads[1..].iter().map(|step| step.share).collect();
        findings.push(log.find(Kind::ReadByMany, text, shares, reads.iter().map(|step| log.show(step)).collect()));
    }
}

fn bad_input(log: &Log, findings: &mut Vec<Finding>) {
    const SIGNS: &[&str] = &[
        "command not found",
        "not recognized as",
        "no such file",
        "unknown option",
        "unrecognized argument",
        "invalid option",
        "missing script",
        "unexpected argument",
        "cannot find path",
    ];
    let mut groups: Vec<Vec<&Step>> = Vec::new();
    for step in log.steps.iter().filter(|step| step.deed.ran == Ran::Failed) {
        let deed = &step.deed;
        let wrong = match deed.kind {
            ToolKind::Shell | ToolKind::Verify => {
                let output = deed.output.to_lowercase();
                deed.checks.is_empty() && SIGNS.iter().any(|sign| output.contains(sign))
                    || ["command not found", "missing script", "not recognized as"]
                        .iter()
                        .any(|sign| output.contains(sign))
            }
            ToolKind::Agent | ToolKind::Web => false,
            _ => true,
        };
        if !wrong {
            continue;
        }
        match groups.iter_mut().find(|group| group[0].name == step.name && group[0].deed.record == deed.record) {
            Some(group) => group.push(step),
            None => groups.push(vec![step]),
        }
    }
    for group in groups {
        let who = log.agent(group[0].deed.record);
        let name = group[0].name.replace('_', " ");
        let why = group[0].deed.lines(1).into_iter().next().unwrap_or_else(|| "no reason given".into());
        let count = if group.len() == 1 { "failed".to_owned() } else { format!("failed {}", times(group.len())) };
        let text = format!("{name} by {who} {count} because of its input: {}", cut(&why, 120));
        let shares = group.iter().map(|step| step.share).collect();
        findings.push(log.find(Kind::BadInput, text, shares, group.iter().map(|step| log.show(step)).collect()));
    }
}

fn provider(log: &Log, findings: &mut Vec<Finding>) {
    for (ix, turn) in log.turns.iter().enumerate() {
        let point = |what: String, at: Millis| Evidence {
            session: log.case.records[turn.record].info.id.clone(),
            agent: log.agent(turn.record).to_owned(),
            at,
            kind: ToolKind::Other,
            what,
            lines: Vec::new(),
            failed: true,
        };
        let who = log.agent(turn.record);
        let created = turn.message.time.created;
        let reason = |error: &StructuredError| {
            let line = error.message.lines().next().unwrap_or_default().trim_end_matches('.').to_owned();
            if line.is_empty() { "no reason given".to_owned() } else { cut(&line, 120) }
        };
        let stopped = turn.assistant.error.as_ref().filter(|error| {
            let kind = format!("{} {}", error.kind, error.message).to_lowercase();
            !kind.contains("abort") && !kind.contains("interrupt")
        });
        if let Some(error) = stopped {
            let why = reason(error);
            let text = format!("A step of {who} ended with an error: {why}.");
            let shares = (0..turn.shares).map(|nth| (ix, nth)).collect();
            findings.push(log.find(Kind::Provider, text, shares, vec![point(why, turn.end)]));
            continue;
        }
        let Some(retry) = &turn.assistant.retry else { continue };
        let why = reason(&retry.error);
        let count = retry.attempt.max(1) as usize;
        let again = if count == 1 { "once".to_owned() } else { times(count) };
        let text = format!("The provider had to be asked again {again} for a step of {who}: {why}.");
        let until = if retry.at > created { retry.at.min(turn.end) } else { created };
        let (shares, loads) = (Vec::new(), Vec::new());
        findings.push(log.weigh(Finding {
            kind: Kind::Provider,
            text,
            time: 0.0,
            cost: 0.0,
            evidence: vec![point(why, until)],
            shares,
            loads,
            spans: vec![(created, until)],
        }));
    }
}

/// A long output none of whose names come up again in what its agent wrote or did.
fn bulky(log: &Log, findings: &mut Vec<Finding>) {
    for step in &log.steps {
        let deed = &step.deed;
        let size = rough_tokens(&deed.output);
        if size < LONG || deed.kind == ToolKind::Edit || deed.kind == ToolKind::Agent || deed.ran == Ran::Failed {
            continue;
        }
        let turn = step.share.0;
        let later: Vec<&Said> = log
            .said()
            .iter()
            .filter(|said| said.record == deed.record && (said.turn == Some(turn) || said.at >= deed.end))
            .collect();
        // Nothing came after it yet, so nobody can say.
        if !later.iter().any(|said| said.turn.is_some_and(|other| other != turn)) {
            continue;
        }
        let asked = bag(&step.input.to_string());
        let mut news = bag(&deed.output);
        news.retain(|word| word.chars().count() >= 6 && !asked.contains(word));
        let used = news.iter().filter(|word| later.iter().any(|said| said.words.contains(*word))).count();
        let touched = log.steps.iter().any(|other| {
            other.share != step.share
                && other.deed.record == deed.record
                && other.deed.start >= deed.start
                && other.deed.touches.iter().any(|touch| touch.path == deed.target)
        });
        if used > 1 || touched {
            continue;
        }
        let loads: Vec<(usize, f64)> = log
            .turns
            .iter()
            .enumerate()
            .filter(|(_, turn)| turn.record == deed.record && turn.message.time.created >= deed.end)
            .take_while(|(_, turn)| !log.compacted(deed.record, deed.end, turn.message.time.created))
            .filter_map(|(ix, turn)| {
                let total = turn.assistant.tokens?.total();
                (total > 0.0).then(|| (ix, (size / total).min(1.0)))
            })
            .collect();
        let text = format!(
            "{} gave about {:.0}k tokens of output, and nothing in it seems to be used later.",
            deed.what,
            size / 1_000.0
        );
        findings.push(log.weigh(Finding {
            kind: Kind::Bulky,
            text,
            time: 0.0,
            cost: 0.0,
            evidence: vec![log.show(step)],
            shares: vec![step.share],
            loads,
            spans: vec![(deed.start, deed.end)],
        }));
    }
}

fn unfinished(case: &Case, log: &Log, findings: &mut Vec<Finding>) {
    let Some(root) = case.root() else { return };
    let how = match root.info.outcome {
        Some(Outcome::Interrupted) => "was interrupted",
        Some(Outcome::Failed) => "ended as failed",
        _ => return,
    };
    let Some(last) = log.turns.iter().max_by(|a, b| a.end.total_cmp(&b.end)) else { return };
    // Looking at the past: it had not stopped yet.
    if log.turns.iter().any(|turn| turn.message.time.completed.is_none())
        || root.info.time.updated > last.end + 60_000.0
    {
        return;
    }
    let edited = log.steps.iter().rfind(|step| step.deed.is_edit());
    let checked = log.steps.iter().rfind(|step| !step.deed.checks.is_empty());
    let (text, evidence) = match (edited, checked) {
        (_, Some(check)) if check.deed.ran == Ran::Failed => {
            (format!("The session {how} while its last check was failing."), vec![log.show(check)])
        }
        (Some(edit), check) if check.is_none_or(|check| check.deed.start < edit.deed.end) => {
            (format!("The session {how} after edits that no check has looked at."), vec![log.show(edit)])
        }
        _ => return,
    };
    findings.push(log.find(Kind::Unfinished, text, Vec::new(), evidence));
}
