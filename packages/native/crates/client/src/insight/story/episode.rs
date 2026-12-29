//! Cuts the steps of every agent into episodes, one for each chapter.

use crate::insight::case::{Case, Touch, failure, field, started, touches};
use crate::model::*;

/// Nothing happened for this long: the next step opens a new chapter.
const QUIET: Millis = 12.0 * 60_000.0;
/// Agents that only look around and start this close together share a chapter.
const TOGETHER: Millis = 90_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Read,
    Search,
    Web,
    Change,
    Check,
    Run,
    Hand,
    Other,
}

pub struct Deed<'a> {
    pub act: Act,
    pub tool: &'a ToolPart,
    pub failed: Option<String>,
    pub touches: Vec<Touch>,
    /// The agent it started, as a place in [`Case::records`].
    pub child: Option<usize>,
}

impl Deed<'_> {
    pub fn target(&self) -> &str {
        field(self.tool.state.input(), &["command", "code", "pattern", "query", "url", "kind", "check"])
            .and_then(|text| text.lines().next())
            .unwrap_or_default()
            .trim()
    }

    pub fn end(&self) -> Millis {
        self.tool.time.completed.unwrap_or(self.tool.time.created)
    }

    pub fn is_open(&self) -> bool {
        self.tool.state.is_live()
    }
}

pub struct Step<'a> {
    pub record: usize,
    pub assistant: &'a Assistant,
    pub from: Millis,
    pub to: Millis,
    pub open: bool,
    pub deeds: Vec<Deed<'a>>,
}

impl<'a> Step<'a> {
    fn read(case: &Case, record: usize, message: &'a Message, assistant: &'a Assistant, directory: &str) -> Self {
        let deeds: Vec<Deed> = assistant
            .content
            .iter()
            .filter_map(|part| match part {
                Part::Tool(tool) => Some(Deed {
                    act: act(tool),
                    failed: failed(tool),
                    touches: touches(tool, directory),
                    child: started(tool).and_then(|id| case.position(id)),
                    tool,
                }),
                _ => None,
            })
            .collect();
        let from = message.time.created;
        let to = message.time.completed.unwrap_or_else(|| deeds.iter().map(Deed::end).fold(from, f64::max));
        Self { record, assistant, from, to, open: message.time.completed.is_none(), deeds }
    }

    pub fn has(&self, act: Act) -> bool {
        self.deeds.iter().any(|deed| deed.act == act)
    }

    pub fn said(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        self.assistant.content.iter().filter_map(|part| match part {
            Part::Text { text } if !text.trim().is_empty() => Some(text.as_str()),
            _ => None,
        })
    }

    pub fn thought(&self) -> impl Iterator<Item = (&'a str, Millis)> + use<'a> {
        self.assistant.content.iter().filter_map(|part| match part {
            Part::Reasoning { text, time } if !text.trim().is_empty() => {
                Some((text.as_str(), time.map_or(0.0, |time| time.completed.unwrap_or(time.created))))
            }
            _ => None,
        })
    }
}

fn act(tool: &ToolPart) -> Act {
    match ToolKind::of(&tool.name) {
        ToolKind::Read => Act::Read,
        ToolKind::Search => Act::Search,
        ToolKind::Web => Act::Web,
        ToolKind::Edit => Act::Change,
        ToolKind::Verify => Act::Check,
        ToolKind::Agent => Act::Hand,
        ToolKind::Shell if field(tool.state.input(), &["command", "code"]).is_some_and(is_check) => Act::Check,
        ToolKind::Shell => Act::Run,
        ToolKind::Other => Act::Other,
    }
}

/// Whether a command tests, builds or lints. Looks at whole words, so "latest" is no test.
pub fn is_check(command: &str) -> bool {
    const WORDS: &[&str] = &[
        "test",
        "tests",
        "typecheck",
        "tsc",
        "lint",
        "eslint",
        "oxlint",
        "clippy",
        "check",
        "pytest",
        "jest",
        "vitest",
        "build",
        "verify",
        "mypy",
        "ruff",
        "biome",
        "playwright",
        "ctest",
        "nextest",
        "fmt",
    ];
    const LOOKS: &[&str] =
        &["cat", "ls", "rg", "grep", "find", "head", "tail", "sed", "echo", "git", "cd", "mkdir", "rm"];
    command.split(['&', '|', ';', '\n']).any(|part| {
        let mut words = part.split_whitespace().skip_while(|word| word.contains('=')).peekable();
        !words.peek().is_some_and(|first| LOOKS.contains(first))
            && words.take(5).any(|word| {
                let name = word.rsplit('/').next().unwrap_or(word);
                WORDS.contains(&name)
                    || name.split([':', '-']).any(|piece| WORDS.contains(&piece)) && !name.contains('.')
            })
    })
}

fn failed(tool: &ToolPart) -> Option<String> {
    failure(tool).or_else(|| {
        let status = field(tool.state.metadata(), &["status"])?;
        matches!(status, "failed" | "errored").then(|| format!("The check {status}"))
    })
}

pub struct Asked<'a> {
    pub text: &'a str,
    pub at: Millis,
    pub record: usize,
    /// The agent was in the middle of something.
    pub cut_in: bool,
}

/// The steps one chapter tells of. Several agents only when they looked around together.
pub struct Episode<'a> {
    pub asked: Option<Asked<'a>>,
    pub steps: Vec<Step<'a>>,
    /// The step of the parent that did nothing but start this agent.
    pub handed: Option<Step<'a>>,
    /// How long nobody did anything before it.
    pub quiet: Option<Millis>,
    /// The first episode of its agent.
    pub first: bool,
    /// Older messages were summed up along the way.
    pub condensed: bool,
}

impl<'a> Episode<'a> {
    fn new(asked: Option<Asked<'a>>) -> Self {
        Self { asked, steps: Vec::new(), handed: None, quiet: None, first: false, condensed: false }
    }

    pub fn record(&self) -> usize {
        self.steps.first().map(|step| step.record).or(self.asked.as_ref().map(|asked| asked.record)).unwrap_or_default()
    }

    pub fn records(&self) -> Vec<usize> {
        let mut records = Vec::new();
        for step in &self.steps {
            if !records.contains(&step.record) {
                records.push(step.record);
            }
        }
        if records.is_empty() {
            records.push(self.record());
        }
        records
    }

    pub fn from(&self) -> Millis {
        let first = self.steps.iter().chain(&self.handed).map(|step| step.from).fold(f64::INFINITY, f64::min);
        first.min(self.asked.as_ref().map_or(f64::INFINITY, |asked| asked.at))
    }

    pub fn to(&self) -> Millis {
        self.steps.iter().map(|step| step.to).fold(self.asked.as_ref().map_or(0.0, |asked| asked.at), f64::max)
    }

    pub fn deeds(&self) -> impl Iterator<Item = &Deed<'a>> {
        self.steps.iter().flat_map(|step| &step.deeds)
    }

    pub fn has(&self, act: Act) -> bool {
        self.deeds().any(|deed| deed.act == act)
    }

    fn only_looked(&self) -> bool {
        self.asked.is_none()
            && self.deeds().next().is_some()
            && !self.deeds().any(|deed| matches!(deed.act, Act::Change | Act::Check | Act::Hand))
    }

    /// A check of this episode failed and has not passed since.
    fn unsettled(&self) -> bool {
        self.deeds().filter(|deed| deed.act == Act::Check).last().is_some_and(|deed| deed.failed.is_some())
    }
}

pub fn episodes(case: &Case) -> Vec<Episode<'_>> {
    let directory = case.root().map(|root| root.info.location.directory.clone()).unwrap_or_default();
    let mut found: Vec<Episode> = Vec::new();
    let active: Vec<(usize, Millis, Millis)> = case
        .records
        .iter()
        .enumerate()
        .filter_map(|(ix, record)| {
            let (from, to) = record.span()?;
            Some((ix, from, to))
        })
        .collect();
    for ix in 0..case.records.len() {
        found.extend(cut(case, ix, &directory, &active));
    }
    fold_hand_overs(case, &mut found);
    found.sort_by(|a, b| a.from().total_cmp(&b.from()));
    join_scouts(&mut found);
    let steps: usize = found.iter().map(|episode| episode.steps.len()).sum();
    shorten(&mut found, (6.0 + (steps as f64).sqrt() * 1.6).min(28.0) as usize);
    mark_quiet(&mut found);
    found
}

fn cut<'a>(case: &'a Case, ix: usize, directory: &str, active: &[(usize, Millis, Millis)]) -> Vec<Episode<'a>> {
    let record = &case.records[ix];
    let lead = record.info.parent.is_none();
    let mut found: Vec<Episode> = Vec::new();
    let mut now = Episode::new(None);
    let mut close = |now: &mut Episode<'a>, asked: Option<Asked<'a>>| {
        let done = std::mem::replace(now, Episode::new(asked));
        if !done.steps.is_empty() || done.asked.is_some() {
            found.push(done);
        }
    };
    let mut worked = false;
    for message in &record.messages {
        match &message.body {
            // The first message of a subagent is its task, not something the user said.
            MessageBody::User { text, .. } if lead || worked => {
                let at = message.time.created;
                let cut_in = now.steps.last().is_some_and(|step| step.open || step.to > at);
                close(&mut now, Some(Asked { text, at, record: ix, cut_in }));
            }
            MessageBody::Compaction { .. } => now.condensed = true,
            MessageBody::Assistant(assistant) => {
                worked = true;
                let step = Step::read(case, ix, message, assistant, directory);
                let silent = step.said().next().is_none() && step.thought().next().is_none();
                let empty = step.deeds.is_empty() && silent && !step.open && assistant.cost.is_none();
                if empty && let Some(last) = now.steps.last_mut() {
                    last.to = last.to.max(step.to);
                    continue;
                }
                if breaks(case, &now, &step, lead, active) {
                    close(&mut now, None);
                }
                now.steps.push(step);
            }
            _ => {}
        }
    }
    close(&mut now, None);
    if let Some(first) = found.iter_mut().find(|episode| !episode.steps.is_empty()) {
        first.first = true;
    }
    found
}

/// Whether `step` begins something new after what `now` holds.
fn breaks(case: &Case, now: &Episode, step: &Step, lead: bool, active: &[(usize, Millis, Millis)]) -> bool {
    let Some(last) = now.steps.last() else { return false };
    let resting = |at: Millis| active.iter().all(|(_, from, to)| at < *from || at >= *to || *to >= step.from);
    if step.from - last.to > QUIET && resting(last.to) {
        return true;
    }
    if lead {
        let below = |ix: &usize| case.records[*ix].info.parent.is_some();
        let returned = active.iter().any(|(ix, _, to)| below(ix) && *to > last.from && *to <= step.from);
        // Work that came back ends a chapter, and so does work handed out.
        if returned || last.has(Act::Hand) && !step.has(Act::Hand) {
            return true;
        }
    }
    if now.unsettled() {
        return false;
    }
    let changed = now.has(Act::Change);
    let begins = !step.deeds.is_empty() && !step.has(Act::Check);
    if !changed {
        // The lead stops looking and starts to change things.
        return lead && step.has(Act::Change) && now.deeds().next().is_some();
    }
    let checked = now.deeds().filter(|deed| matches!(deed.act, Act::Check | Act::Change)).last();
    let settled = checked.is_some_and(|deed| deed.act == Act::Check);
    let fresh = step.has(Act::Change) && {
        let known: Vec<&str> = now.deeds().flat_map(|deed| &deed.touches).map(|touch| touch.path.as_str()).collect();
        let mut touched = step.deeds.iter().filter(|deed| deed.act == Act::Change).flat_map(|deed| &deed.touches);
        touched.all(|touch| !known.contains(&touch.path.as_str()))
    };
    // A change that held, or was left alone after a command, ends a round.
    begins && settled || lead && fresh && last.has(Act::Run)
}

/// A step that only starts one agent opens that agent's chapter instead of being one.
fn fold_hand_overs<'a>(case: &Case, found: &mut Vec<Episode<'a>>) {
    let mut ix = 0;
    while ix < found.len() {
        let episode = &found[ix];
        let hands: Vec<usize> = episode.deeds().filter_map(|deed| deed.child).collect();
        let plain = episode.asked.is_none()
            && episode.steps.len() == 1
            && !episode.condensed
            && ![Act::Change, Act::Check, Act::Run].into_iter().any(|act| episode.has(act));
        let [child] = hands[..] else {
            ix += 1;
            continue;
        };
        let place = found.iter().position(|other| other.first && other.record() == child && other.handed.is_none());
        let Some(place) = place.filter(|place| plain && *place != ix && case.records.len() > child) else {
            ix += 1;
            continue;
        };
        let step = found[ix].steps.pop();
        found[place].handed = step;
        found.remove(ix);
    }
}

fn join_scouts(found: &mut Vec<Episode>) {
    let mut ix = 0;
    while ix < found.len() {
        let alone = |episode: &Episode| episode.first && episode.only_looked();
        let root = |episode: &Episode| episode.record() == 0;
        if !alone(&found[ix]) || root(&found[ix]) {
            ix += 1;
            continue;
        }
        let (from, to) = (found[ix].from(), found[ix].to());
        let mut next = ix + 1;
        while next < found.len() {
            let near = found[next].from() - from < TOGETHER && found[next].from() < to;
            if near && alone(&found[next]) && found[next].handed.is_none() {
                let mut other = found.remove(next);
                found[ix].steps.append(&mut other.steps);
                continue;
            }
            next += 1;
        }
        ix += 1;
    }
}

/// Joins the smallest neighbours of one agent until the story has at most `most` chapters.
fn shorten(found: &mut Vec<Episode>, most: usize) {
    while found.len() > most {
        let weight = |episode: &Episode| episode.steps.len();
        let pairs = (0..found.len()).filter_map(|ix| {
            let record = found[ix].record();
            let next = (ix + 1..found.len()).find(|next| found[*next].record() == record)?;
            let joins = found[next].asked.is_none() && found[next].handed.is_none() && found[ix].records().len() == 1;
            // Joined episodes must follow each other, or the story would jump back in time.
            let adjacent = (ix + 1..next).all(|between| found[between].from() < found[ix].to());
            joins.then_some((!adjacent, weight(&found[ix]) + weight(&found[next]), ix, next))
        });
        let Some((_, _, ix, next)) = pairs.min() else { return };
        let mut later = found.remove(next);
        found[ix].steps.append(&mut later.steps);
        found[ix].condensed |= later.condensed;
    }
}

fn mark_quiet(found: &mut [Episode]) {
    let ends: Vec<(Millis, Millis)> = found.iter().map(|episode| (episode.from(), episode.to())).collect();
    for ix in 1..found.len() {
        let before = ends[..ix].iter().map(|end| end.1).fold(0.0, f64::max);
        let gap = ends[ix].0 - before;
        if gap > QUIET {
            found[ix].quiet = Some(gap);
        }
    }
}

/// The checks of an episode that failed, and what became of them.
pub struct Trouble {
    /// Place of the deed of the first and the last failure, counted over the episode.
    pub first: usize,
    pub last: usize,
    pub count: usize,
    /// Place of the same check passing after the last failure.
    pub passed: Option<usize>,
}

pub fn trouble(episode: &Episode) -> Option<Trouble> {
    let deeds: Vec<&Deed> = episode.deeds().collect();
    let failed: Vec<usize> =
        (0..deeds.len()).filter(|ix| deeds[*ix].act == Act::Check && deeds[*ix].failed.is_some()).collect();
    let (first, last) = (*failed.first()?, *failed.last()?);
    let target = deeds[last].target();
    let passed = (last + 1..deeds.len()).find(|ix| {
        let deed = deeds[*ix];
        deed.act == Act::Check && deed.failed.is_none() && !deed.is_open() && deed.target() == target
    });
    Some(Trouble { first, last, count: failed.len(), passed })
}
