//! Two sessions next to each other: the numbers, where their ways parted, and what each did to the
//! same files. It counts and lines things up, and leaves the judging to the reader.

use std::sync::Arc;

use rustc_hash::FxHashSet;

use crate::insight::case::{Case, Record, failure, field, touches};
use crate::insight::gantt::Chart;
use crate::model::*;

/// Steps lined up per session. Beyond this the table of the alignment gets too large.
pub const STEPS: usize = 1_500;
/// Diff lines read per file and side.
pub const LINES: usize = 2_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub session: Id,
    pub agent: String,
    /// Below the lead.
    pub helper: bool,
    pub at: Millis,
    pub took: Millis,
    pub kind: ToolKind,
    /// What the step worked on: a file, a command, a search.
    pub target: String,
    pub label: String,
    pub failed: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Runs {
    pub all: usize,
    pub failed: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    pub id: Id,
    pub title: String,
    pub request: String,
    pub agent: String,
    /// Every model that answered, the lead's first.
    pub models: Vec<String>,
    pub outcome: Option<Outcome>,
    pub running: bool,
    pub partial: bool,
    pub started: Millis,
    /// Time from each request to the end of its work, added up.
    pub took: Millis,
    pub cost: f64,
    pub tokens: Tokens,
    pub agents: usize,
    pub steps: Vec<Step>,
    pub failed: usize,
    pub tests: Runs,
    /// Lines over all edits. A line written twice counts twice.
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// The same kind of step on the same thing.
    Same,
    /// The same kind of step, on something else.
    Alike,
    /// Side by side only to save room.
    Apart,
}

/// One row of the two lanes. Indexes into the steps of each side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pair {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub fit: Fit,
}

/// One side at the point where the two went different ways.
#[derive(Clone, Debug, PartialEq)]
pub struct Way {
    /// None when this side had no more steps of its own.
    pub step: Option<usize>,
    /// The last thing it thought, or said when it did not share its thinking.
    pub reason: Option<String>,
    pub thought: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fork {
    /// Row of [`Versus::pairs`] the fork stands before.
    pub row: usize,
    /// What both had done before it, in any order: labels of the first side's steps.
    pub common: Vec<String>,
    pub left: Way,
    pub right: Way,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub edits: usize,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub path: String,
    pub left: Option<Change>,
    pub right: Option<Change>,
}

impl File {
    pub fn both(&self) -> bool {
        self.left.is_some() && self.right.is_some()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Versus {
    pub left: Side,
    pub right: Side,
    pub pairs: Vec<Pair>,
    pub same: usize,
    pub fork: Option<Fork>,
    /// Files both changed first, then the larger changes.
    pub files: Vec<File>,
    pub same_request: bool,
}

impl Versus {
    /// `now` ends work that still runs. `label` names a call.
    pub fn build(left: &Case, right: &Case, now: Millis, label: impl Fn(&ToolPart) -> String) -> Option<Self> {
        let (a, b) = (side(left, now, &label)?, side(right, now, &label)?);
        let pairs = align(&a.steps, &b.steps);
        let fork = fork(&pairs, (left, &a.steps), (right, &b.steps));
        Some(Self {
            same: pairs.iter().filter(|pair| pair.fit == Fit::Same).count(),
            fork,
            files: files(left, right),
            same_request: !a.request.is_empty() && words(&a.request) == words(&b.request),
            pairs,
            left: a,
            right: b,
        })
    }
}

fn side(case: &Case, now: Millis, label: &impl Fn(&ToolPart) -> String) -> Option<Side> {
    let root = case.root()?;
    let mut side = Side {
        id: root.info.id.clone(),
        title: root.title().to_owned(),
        request: request(case).to_owned(),
        agent: root.agent().to_owned(),
        models: Vec::new(),
        outcome: root.info.outcome,
        running: false,
        partial: case.is_partial(),
        started: root.info.time.created,
        took: 0.0,
        cost: 0.0,
        tokens: Tokens::default(),
        agents: case.records.len(),
        steps: Vec::new(),
        failed: 0,
        tests: Runs::default(),
        additions: 0,
        deletions: 0,
    };
    for record in &case.records {
        let (cost, tokens) = spent(record);
        side.cost += cost;
        side.tokens.input += tokens.input;
        side.tokens.output += tokens.output;
        side.tokens.reasoning += tokens.reasoning;
        side.tokens.cache.read += tokens.cache.read;
        side.tokens.cache.write += tokens.cache.write;
        let own = record.info.model.iter().map(|model| &model.id);
        for model in own.chain(record.assistants().map(|(_, assistant)| &assistant.model.id)) {
            if !model.is_empty() && !side.models.contains(model) {
                side.models.push(model.clone());
            }
        }
    }
    let first = Chart::build(case, now, Some(0), |_| String::new());
    side.took = first.turns.iter().map(|turn| turn.to - turn.from).sum();
    side.running = Chart::build(case, now, None, |_| String::new()).running;
    for call in case.calls() {
        let record = &case.records[call.record];
        let (tool, kind) = (call.tool, ToolKind::of(&call.tool.name));
        let directory = &record.info.location.directory;
        let failed = failure(tool);
        side.failed += usize::from(failed.is_some());
        if is_test(tool) && !tool.state.is_live() {
            side.tests.all += 1;
            side.tests.failed += usize::from(failed.is_some());
        }
        let files = touches(tool, directory);
        if kind == ToolKind::Edit {
            side.additions += files.iter().map(|file| file.additions).sum::<u32>();
            side.deletions += files.iter().map(|file| file.deletions).sum::<u32>();
        }
        let input = tool.state.input();
        let target = match kind {
            ToolKind::Read | ToolKind::Edit => files.first().map(|file| file.path.clone()),
            ToolKind::Search => field(input, &["pattern", "query", "symbol", "name"]).map(str::to_owned),
            ToolKind::Shell | ToolKind::Verify => field(input, &["command", "code", "kind", "check"]).map(squeeze),
            ToolKind::Web => field(input, &["url", "query"]).map(str::to_owned),
            ToolKind::Agent => field(input, &["title", "description"]).map(str::to_owned),
            ToolKind::Other => Some(tool.name.clone()),
        };
        side.steps.push(Step {
            session: record.info.id.clone(),
            agent: record.agent().to_owned(),
            helper: call.record > 0,
            at: tool.time.created,
            took: tool.time.completed.unwrap_or(tool.time.created) - tool.time.created,
            kind,
            target: target.unwrap_or_default(),
            label: label(tool),
            failed,
        });
    }
    Some(side)
}

/// What the messages say an agent used, or the session's own sum when some are missing.
fn spent(record: &Record) -> (f64, Tokens) {
    let info = (record.info.cost, record.info.tokens);
    let mut sum = (0.0, Tokens::default());
    for (message, assistant) in record.assistants() {
        let (Some(cost), Some(tokens)) = (assistant.cost, assistant.tokens) else {
            if message.time.completed.is_some() {
                return info;
            }
            continue;
        };
        sum.0 += cost;
        sum.1.input += tokens.input;
        sum.1.output += tokens.output;
        sum.1.reasoning += tokens.reasoning;
        sum.1.cache.read += tokens.cache.read;
        sum.1.cache.write += tokens.cache.write;
    }
    if record.partial || info.0 > sum.0 { info } else { sum }
}

fn squeeze(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether a call ran tests, going by the program it started.
pub fn is_test(tool: &ToolPart) -> bool {
    match ToolKind::of(&tool.name) {
        ToolKind::Verify => tool.name == "test" || field(tool.state.input(), &["command"]).is_some_and(tests),
        ToolKind::Shell => field(tool.state.input(), &["command", "code"]).is_some_and(tests),
        _ => false,
    }
}

fn tests(command: &str) -> bool {
    const RUNNERS: [&str; 10] =
        ["test", "tests", "pytest", "vitest", "jest", "playwright", "rspec", "phpunit", "ctest", "nextest"];
    const OTHERS: [&str; 10] = ["git", "cat", "ls", "rg", "grep", "echo", "sed", "cd", "mkdir", "rm"];
    command.split(['&', ';', '|', '\n']).any(|part| {
        let mut words = part.split_whitespace().skip_while(|word| word.contains('='));
        let Some(first) = words.next() else { return false };
        let runner = |word: &str| RUNNERS.contains(&word.split(':').next().unwrap_or(word));
        !OTHERS.contains(&first) && (runner(first) || words.take(3).any(runner))
    })
}

/// The first thing the user asked for.
pub fn request(case: &Case) -> &str {
    let messages = case.root().map(|root| root.messages.as_slice()).unwrap_or_default();
    let asked = messages.iter().find_map(|message| match &message.body {
        MessageBody::User { text, .. } if !text.trim().is_empty() => Some(text.trim()),
        _ => None,
    });
    asked.unwrap_or_default()
}

fn words(text: &str) -> FxHashSet<String> {
    const COMMON: [&str; 24] = [
        "the", "and", "for", "that", "this", "with", "when", "into", "from", "not", "are", "can", "its", "all", "add",
        "was", "has", "have", "one", "you", "out", "but", "then", "they",
    ];
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|word| word.chars().count() > 2 && !COMMON.contains(&word.as_str()))
        .collect()
}

/// What a session is about, for finding the one most like it.
pub struct Topic {
    asked: FxHashSet<String>,
    files: FxHashSet<String>,
}

impl Topic {
    pub fn of(case: &Case) -> Self {
        let title = case.root().map(Record::title).unwrap_or_default();
        let files = |record: &Record| -> Vec<String> {
            let directory = record.info.location.directory.clone();
            record.calls().flat_map(|(_, tool)| touches(tool, &directory)).map(|touch| touch.path).collect()
        };
        Self {
            asked: words(&format!("{title} {}", request(case))),
            files: case.records.iter().flat_map(files).collect(),
        }
    }

    /// 0 for nothing in common, 1 for the same words and files.
    pub fn like(&self, other: &Self) -> f64 {
        let share = |a: &FxHashSet<String>, b: &FxHashSet<String>| {
            let common = a.intersection(b).count() as f64;
            let all = (a.len() + b.len()) as f64 - common;
            if all > 0.0 { common / all } else { 0.0 }
        };
        let asked = share(&self.asked, &other.asked);
        // Without files on record the request alone has to decide.
        if self.files.is_empty() || other.files.is_empty() {
            return asked * 0.9;
        }
        asked * 0.7 + share(&self.files, &other.files) * 0.3
    }
}

/// How a pair was picked, so the page can say so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// The open session and the one most like it.
    Open,
    /// Nothing is like the open session, so the two most alike of all.
    Closest,
}

/// The two sessions to show before the user chose any. Indexes into `cases`.
pub fn pick(cases: &[Arc<Case>], open: Option<&str>) -> Option<(usize, usize, Pick)> {
    const ENOUGH: f64 = 0.35;
    let topics: Vec<Topic> = cases.iter().map(|case| Topic::of(case)).collect();
    let best = |of: usize, among: std::ops::Range<usize>| {
        among
            .filter(|&ix| ix != of)
            .map(|ix| (ix, topics[of].like(&topics[ix])))
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
    };
    let open = open.and_then(|id| cases.iter().position(|case| case.root().is_some_and(|root| &*root.info.id == id)));
    let near = open.and_then(|open| Some((open, best(open, 0..cases.len())?)));
    if let Some((open, (other, like))) = near
        && like >= ENOUGH
    {
        return Some((open, other, Pick::Open));
    }
    let closest = (0..cases.len())
        .filter_map(|ix| best(ix, ix + 1..cases.len()).map(|(other, like)| (ix, other, like)))
        .max_by(|a, b| a.2.total_cmp(&b.2).then(b.0.cmp(&a.0)));
    match (closest, near) {
        (Some((a, b, like)), _) if like >= ENOUGH => {
            // The older attempt goes left, since the other one came after it.
            let started = |ix: usize| cases[ix].root().map_or(0.0, |root| root.info.time.created);
            let (first, second) = if started(a) <= started(b) { (a, b) } else { (b, a) };
            Some((first, second, Pick::Closest))
        }
        (_, near) => near.map(|(open, (other, _))| (open, other, Pick::Open)),
    }
}

/// Every session but `to`, the ones most like it first.
pub fn ranked(cases: &[Arc<Case>], to: &Case) -> Vec<usize> {
    let topic = Topic::of(to);
    let own = to.root().map(|root| root.info.id.clone());
    let mut ranked: Vec<(usize, f64)> = cases
        .iter()
        .enumerate()
        .filter(|(_, case)| case.root().map(|root| &root.info.id) != own.as_ref())
        .map(|(ix, case)| (ix, topic.like(&Topic::of(case))))
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    ranked.into_iter().map(|(ix, _)| ix).collect()
}

fn fit(a: &Step, b: &Step) -> Fit {
    if a.kind != b.kind {
        return Fit::Apart;
    }
    if !a.target.is_empty() && a.target == b.target {
        return Fit::Same;
    }
    let program = |step: &Step| step.target.split(' ').take(2).collect::<Vec<_>>().join(" ");
    match a.kind {
        // Two reads of different files have nothing in common worth a line between them.
        ToolKind::Read | ToolKind::Edit | ToolKind::Other => Fit::Apart,
        ToolKind::Shell | ToolKind::Verify if program(a) != program(b) => Fit::Apart,
        _ => Fit::Alike,
    }
}

/// Lines up two runs so that as many steps as possible stand next to the same step.
fn align(left: &[Step], right: &[Step]) -> Vec<Pair> {
    let (left, right) = (&left[..left.len().min(STEPS)], &right[..right.len().min(STEPS)]);
    let wide = right.len() + 1;
    // Most common steps that the rest of both runs can still have, from each pair of positions.
    let mut best = vec![0_u32; (left.len() + 1) * wide];
    let worth = |fit: Fit| match fit {
        Fit::Same => 5,
        Fit::Alike => 2,
        Fit::Apart => 0,
    };
    for a in (0..left.len()).rev() {
        for b in (0..right.len()).rev() {
            let gain = worth(fit(&left[a], &right[b]));
            let skip = best[(a + 1) * wide + b].max(best[a * wide + b + 1]);
            let take = if gain > 0 { best[(a + 1) * wide + b + 1] + gain } else { 0 };
            best[a * wide + b] = skip.max(take);
        }
    }
    let mut pairs = Vec::new();
    let (mut a, mut b) = (0, 0);
    let (mut lone_a, mut lone_b) = (Vec::new(), Vec::new());
    let flush = |pairs: &mut Vec<Pair>, lone_a: &mut Vec<usize>, lone_b: &mut Vec<usize>| {
        for ix in 0..lone_a.len().max(lone_b.len()) {
            pairs.push(Pair { left: lone_a.get(ix).copied(), right: lone_b.get(ix).copied(), fit: Fit::Apart });
        }
        (*lone_a, *lone_b) = (Vec::new(), Vec::new());
    };
    while a < left.len() && b < right.len() {
        let (here, fit) = (best[a * wide + b], fit(&left[a], &right[b]));
        if worth(fit) > 0 && here == best[(a + 1) * wide + b + 1] + worth(fit) {
            flush(&mut pairs, &mut lone_a, &mut lone_b);
            pairs.push(Pair { left: Some(a), right: Some(b), fit });
            (a, b) = (a + 1, b + 1);
        } else if here == best[(a + 1) * wide + b] {
            lone_a.push(a);
            a += 1;
        } else {
            lone_b.push(b);
            b += 1;
        }
    }
    lone_a.extend(a..left.len());
    lone_b.extend(b..right.len());
    flush(&mut pairs, &mut lone_a, &mut lone_b);
    pairs
}

/// Steps that commit a run to a way of solving the task. Looking around does not.
fn commits(step: &Step) -> bool {
    matches!(step.kind, ToolKind::Edit | ToolKind::Agent)
}

fn fork(pairs: &[Pair], left: (&Case, &[Step]), right: (&Case, &[Step])) -> Option<Fork> {
    let apart = |pair: &Pair| pair.fit != Fit::Same;
    let acts = |pair: &Pair| {
        let of = |ix: Option<usize>, steps: &[Step]| ix.and_then(|ix| steps.get(ix)).is_some_and(commits);
        apart(pair) && (of(pair.left, left.1) || of(pair.right, right.1))
    };
    let row = pairs.iter().position(acts).or_else(|| pairs.iter().position(apart))?;
    let own = |of: fn(&Pair) -> Option<usize>, steps: &[Step]| {
        let rest = || pairs[row..].iter().filter(|pair| apart(pair)).filter_map(of);
        rest().find(|&ix| commits(&steps[ix])).or_else(|| rest().next())
    };
    let way = |step: Option<usize>, case: &Case, steps: &[Step]| {
        let found = step.and_then(|ix| steps.get(ix)).and_then(|step| reason(case, step));
        let (reason, thought) = found.map_or((None, false), |(text, thought)| (Some(text), thought));
        Way { step, reason, thought }
    };
    let (first, second) = (own(|pair| pair.left, left.1), own(|pair| pair.right, right.1));
    let before = |ix: Option<usize>, steps: &[Step]| ix.unwrap_or(steps.len());
    let theirs = &right.1[..before(second, right.1)];
    let mut common: Vec<String> = Vec::new();
    for step in &left.1[..before(first, left.1)] {
        if theirs.iter().any(|other| fit(step, other) == Fit::Same) && !common.contains(&step.label) {
            common.push(step.label.clone());
        }
    }
    Some(Fork { row, common, left: way(first, left.0, left.1), right: way(second, right.0, right.1) })
}

/// The last thought before a step, or the last words when the agent shared no thought.
fn reason(case: &Case, step: &Step) -> Option<(String, bool)> {
    let record = &case.records[case.position(&step.session)?];
    let (mut thought, mut said) = (None, None);
    for (_, assistant) in record.assistants() {
        for part in &assistant.content {
            match part {
                Part::Tool(tool) if tool.time.created >= step.at => {
                    let thought = thought.map(|text: &str| (text.to_owned(), true));
                    return thought.or_else(|| said.map(|text: &str| (text.to_owned(), false)));
                }
                Part::Reasoning { text, .. } if !text.trim().is_empty() => thought = Some(text.trim()),
                Part::Text { text } if !text.trim().is_empty() => said = Some(text.trim()),
                _ => {}
            }
        }
    }
    None
}

fn files(left: &Case, right: &Case) -> Vec<File> {
    let mut files: Vec<File> = Vec::new();
    for (case, second) in [(left, false), (right, true)] {
        for call in case.calls() {
            if ToolKind::of(&call.tool.name) != ToolKind::Edit {
                continue;
            }
            for touch in touches(call.tool, &case.records[call.record].info.location.directory) {
                let ix = files.iter().position(|file| file.path == touch.path).unwrap_or_else(|| {
                    files.push(File { path: touch.path.clone(), left: None, right: None });
                    files.len() - 1
                });
                let side = if second { &mut files[ix].right } else { &mut files[ix].left };
                let change = side.get_or_insert_default();
                change.edits += 1;
                change.additions += touch.additions;
                change.deletions += touch.deletions;
            }
        }
    }
    let size = |file: &File| -> u32 {
        [file.left, file.right].iter().flatten().map(|change| change.additions + change.deletions).sum()
    };
    files.sort_by(|a, b| b.both().cmp(&a.both()).then(size(b).cmp(&size(a))).then(a.path.cmp(&b.path)));
    files
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// The start of one edit: its text names the agent.
    Edit,
    /// Lines left out between two parts of a diff.
    Gap,
    Context,
    Add,
    Delete,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub mark: Mark,
    pub text: String,
    /// The edit it belongs to, for going there.
    pub session: Id,
    pub at: Millis,
}

/// The two diffs of one file, with lines that both wrote next to each other.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Twin {
    pub left: Vec<Line>,
    pub right: Vec<Line>,
    /// Indexes into both sides.
    pub rows: Vec<(Option<usize>, Option<usize>)>,
    /// Lines both sides added or removed alike, and all lines each side changed.
    pub shared: usize,
    pub changed: (usize, usize),
    /// Edits whose diff the server did not send.
    pub missing: usize,
}

impl Twin {
    pub fn build(left: &Case, right: &Case, path: &str) -> Self {
        let mut twin = Self::default();
        (twin.left, twin.missing) = diff(left, path);
        let (lines, missing) = diff(right, path);
        (twin.right, twin.missing) = (lines, twin.missing + missing);
        let changes = |line: &&Line| matches!(line.mark, Mark::Add | Mark::Delete);
        twin.changed = (twin.left.iter().filter(changes).count(), twin.right.iter().filter(changes).count());
        (twin.rows, twin.shared) = twin_rows(&twin.left, &twin.right);
        twin
    }
}

fn diff(case: &Case, path: &str) -> (Vec<Line>, usize) {
    let (mut lines, mut missing) = (Vec::new(), 0);
    for call in case.calls() {
        if ToolKind::of(&call.tool.name) != ToolKind::Edit {
            continue;
        }
        let record = &case.records[call.record];
        for touch in touches(call.tool, &record.info.location.directory) {
            if touch.path != path || lines.len() >= LINES {
                continue;
            }
            let Some(patch) = &touch.patch else {
                missing += 1;
                continue;
            };
            let (session, at) = (&record.info.id, call.tool.time.created);
            let line = |mark: Mark, text: &str| Line { mark, text: text.to_owned(), session: session.clone(), at };
            lines.push(line(Mark::Edit, record.agent()));
            lines.extend(read_patch(patch).into_iter().map(|(mark, text)| line(mark, text)));
        }
    }
    lines.truncate(LINES);
    (lines, missing)
}

fn read_patch(patch: &str) -> Vec<(Mark, &str)> {
    let mut lines = Vec::new();
    // Without hunk marks the text is plain added and removed lines.
    let mut inside = !patch.lines().any(|line| line.starts_with("@@"));
    let mut first = true;
    for line in patch.lines() {
        if line.starts_with("@@") {
            if !first {
                lines.push((Mark::Gap, ""));
            }
            (inside, first) = (true, false);
            continue;
        }
        if line.starts_with("diff --git ") || line.starts_with("Index: ") {
            inside = false;
        }
        if !inside || line.starts_with('\\') {
            continue;
        }
        let mark = match line.chars().next() {
            Some('+') => Mark::Add,
            Some('-') => Mark::Delete,
            _ => Mark::Context,
        };
        let text = line.strip_prefix(['+', '-', ' ']).unwrap_or(line);
        lines.push((mark, text.trim_end_matches('\r')));
    }
    lines
}

/// Rows of two diffs and the number of changes both made.
type Rows = (Vec<(Option<usize>, Option<usize>)>, usize);

fn twin_rows(left: &[Line], right: &[Line]) -> Rows {
    let wide = right.len() + 1;
    let equal = |a: usize, b: usize| {
        let (a, b) = (&left[a], &right[b]);
        a.mark == b.mark && !matches!(a.mark, Mark::Gap | Mark::Edit) && a.text.trim() == b.text.trim()
    };
    // A line with no words matches everywhere, so it must not decide anything.
    let worth = |a: usize| if left[a].text.chars().any(char::is_alphanumeric) { 8 } else { 1 };
    let mut best = vec![0_u32; (left.len() + 1) * wide];
    for a in (0..left.len()).rev() {
        for b in (0..right.len()).rev() {
            let skip = best[(a + 1) * wide + b].max(best[a * wide + b + 1]);
            let join = if equal(a, b) { best[(a + 1) * wide + b + 1] + worth(a) } else { 0 };
            best[a * wide + b] = skip.max(join);
        }
    }
    let joins = |a: usize, b: usize| equal(a, b) && best[a * wide + b] == best[(a + 1) * wide + b + 1] + worth(a);
    let (mut rows, mut shared) = (Vec::new(), 0);
    let (mut a, mut b) = (0, 0);
    while a < left.len() || b < right.len() {
        let start = (a, b);
        while a < left.len() && b < right.len() && !joins(a, b) {
            if best[a * wide + b] == best[(a + 1) * wide + b] { a += 1 } else { b += 1 }
        }
        let joined = a < left.len() && b < right.len();
        if !joined {
            (a, b) = (left.len(), right.len());
        }
        for ix in 0..(a - start.0).max(b - start.1) {
            let pick = |from: usize, to: usize| (from + ix < to).then_some(from + ix);
            rows.push((pick(start.0, a), pick(start.1, b)));
        }
        if joined {
            rows.push((Some(a), Some(b)));
            shared += usize::from(matches!(left[a].mark, Mark::Add | Mark::Delete));
            (a, b) = (a + 1, b + 1);
        }
    }
    (rows, shared)
}

/// The last words of the lead: what each side says it did.
pub fn answer(case: &Case) -> Option<&str> {
    let root = case.root()?;
    root.assistants()
        .filter_map(|(_, assistant)| {
            assistant.content.iter().rev().find_map(|part| match part {
                Part::Text { text } if !text.trim().is_empty() => Some(text.trim()),
                _ => None,
            })
        })
        .last()
}
