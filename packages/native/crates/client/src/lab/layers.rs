//! Ten things that can be said about every file, each sorted into a few steps, so any two can be compared.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::atlas::{Atlas, is_test};
use super::history::Record;
use super::touches::Touch;
use crate::model::{Id, MessageBody, Millis, Part, ToolKind, ToolState};
use crate::store::Store;

const DAY: Millis = 86_400_000.0;
/// People and agents that get a colour of their own. The rest share one.
const NAMES: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Measure {
    UsedBy,
    Size,
    Age,
    Churn,
    Authors,
    LastAuthor,
    LastAgent,
    Touched,
    Tested,
    Uncommitted,
}

impl Measure {
    pub const ALL: [Self; 10] = [
        Self::UsedBy,
        Self::Size,
        Self::Age,
        Self::Churn,
        Self::Authors,
        Self::Uncommitted,
        Self::Tested,
        Self::Touched,
        Self::LastAuthor,
        Self::LastAgent,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::UsedBy => "Files that use it",
            Self::Size => "Size",
            Self::Age => "Time since last commit",
            Self::Churn => "Lines changed ever",
            Self::Authors => "Number of authors",
            Self::LastAuthor => "Last author",
            Self::LastAgent => "Last agent",
            Self::Touched => "Touched in this session",
            Self::Tested => "Tested or not",
            Self::Uncommitted => "Uncommitted lines",
        }
    }

    /// Names have no order, so height cannot show them.
    pub fn ordered(self) -> bool {
        !matches!(self, Self::LastAuthor | Self::LastAgent)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tested {
    ByTest,
    No,
    IsTest,
}

/// The strongest thing an agent did with a file in this session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum How {
    Read,
    Edited,
    /// Edited by an agent that had not read it before.
    Blind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Work {
    pub how: How,
    /// Who did that.
    pub by: usize,
    /// Who touched it last.
    pub last: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fact {
    pub path: String,
    pub used_by: u32,
    pub bytes: f64,
    pub tested: Tested,
    pub work: Option<Work>,
}

/// Everything known about the files. What could not be read holds the reason.
pub struct Facts {
    pub files: Vec<Fact>,
    pub agents: Vec<String>,
    pub records: Result<Arc<HashMap<String, Record>>, String>,
    /// Added and removed lines by path, for files that differ from the last commit.
    pub uncommitted: Result<HashMap<String, u32>, String>,
    pub now: Millis,
}

/// How a step looks. The view gives each its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// 0 to 4, faint to strong.
    Level(u8),
    Name(u8),
    Good,
    Fine,
    Bad,
    Quiet,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub label: String,
    pub count: usize,
    pub tone: Tone,
    /// 0 to 4, for height.
    pub level: u8,
}

/// One measure over all files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layer {
    pub steps: Vec<Step>,
    /// The step of each file.
    pub of: Vec<u8>,
}

/// A file that stands out on both measures, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub file: usize,
    pub reason: String,
    pub score: f32,
}

/// A short name for each session: "Server" for "Server: passkey routes", else what kind of agent it is.
pub fn agent_names(store: &Store, sessions: &[Id]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for id in sessions {
        let info = store.session(id).map(|session| &session.info);
        let titled = info.and_then(|info| info.title.as_deref()?.split_once(':')).map(|(start, _)| start.trim());
        let kind = info.and_then(|info| info.agent.as_deref()).unwrap_or("Agent");
        let short = titled.filter(|name| !name.is_empty() && name.chars().count() <= 16).unwrap_or(kind);
        let mut letters = short.chars();
        let name: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
        let same = names.iter().filter(|known| **known == name || known.starts_with(&format!("{name} "))).count();
        names.push(if same == 0 { name } else { format!("{name} {}", same + 1) });
    }
    names
}

/// Leaves out calls that failed: they neither showed nor changed the file.
pub fn landed(store: &Store, touches: Vec<Touch>) -> Vec<Touch> {
    let sessions: HashSet<&Id> = touches.iter().map(|touch| &touch.session).collect();
    let messages = sessions.iter().filter_map(|id| store.transcript(id)).flat_map(|transcript| &transcript.messages);
    let parts = messages.flat_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => &assistant.content[..],
        _ => &[],
    });
    let failed: HashSet<String> = parts
        .filter_map(|part| match part {
            Part::Tool(tool) if matches!(tool.state, ToolState::Error { .. }) => Some(tool.id.clone()),
            _ => None,
        })
        .collect();
    drop(sessions);
    touches.into_iter().filter(|touch| !failed.contains(&touch.call)).collect()
}

/// Joins the code graph with what agents did. `file_of` finds the graph file a path means.
pub fn files(atlas: &Atlas, touches: &[Touch], sessions: &[Id], file_of: impl Fn(&str) -> Option<u32>) -> Vec<Fact> {
    let mut files: Vec<Fact> = atlas
        .files
        .iter()
        .map(|file| Fact {
            path: file.path.clone(),
            used_by: 0,
            bytes: file.bytes,
            tested: if is_test(&file.path) { Tested::IsTest } else { Tested::No },
            work: None,
        })
        .collect();
    for link in &atlas.links {
        let from_test = files.get(link.from as usize).is_some_and(|file| file.tested == Tested::IsTest);
        let Some(to) = files.get_mut(link.to as usize) else { continue };
        to.used_by += 1;
        if from_test && to.tested == Tested::No {
            to.tested = Tested::ByTest;
        }
    }
    let mut seen = HashSet::new();
    for touch in touches {
        let Some(agent) = sessions.iter().position(|id| *id == touch.session) else { continue };
        let Some(ix) = file_of(&touch.path) else { continue };
        let Some(file) = files.get_mut(ix as usize) else { continue };
        let new = seen.insert((agent, ix));
        let how = match touch.kind {
            ToolKind::Edit if new => How::Blind,
            ToolKind::Edit => How::Edited,
            _ => How::Read,
        };
        let work = file.work.get_or_insert(Work { how, by: agent, last: agent });
        work.last = agent;
        if how > work.how {
            (work.how, work.by) = (how, agent);
        }
    }
    files
}

impl Facts {
    fn record(&self, file: usize) -> Option<&Record> {
        self.records.as_ref().ok()?.get(&self.files.get(file)?.path)
    }

    fn lines(&self, file: usize) -> u32 {
        let known = self.uncommitted.as_ref().ok();
        known.zip(self.files.get(file)).and_then(|(known, file)| known.get(&file.path)).copied().unwrap_or(0)
    }

    fn agent(&self, ix: usize) -> &str {
        self.agents.get(ix).map_or("An agent", String::as_str)
    }

    /// The number a measure has for a file, or None where it has none.
    fn number(&self, measure: Measure, file: usize) -> Option<f64> {
        match measure {
            Measure::UsedBy => Some(f64::from(self.files[file].used_by)),
            Measure::Size => Some(self.files[file].bytes),
            Measure::Age => self.record(file).map(|record| ((self.now - record.last) / DAY).max(0.0)),
            Measure::Churn => self.record(file).map(|record| f64::from(record.churn)),
            Measure::Authors => self.record(file).map(|record| record.authors.len() as f64),
            Measure::Uncommitted => Some(f64::from(self.lines(file))),
            _ => None,
        }
    }

    /// Why a measure has nothing to show, in words.
    fn missing(&self, measure: Measure) -> Option<String> {
        match measure {
            Measure::Age | Measure::Churn | Measure::Authors | Measure::LastAuthor => self.records.as_ref().err(),
            Measure::Uncommitted => self.uncommitted.as_ref().err(),
            Measure::LastAgent | Measure::Touched if self.files.iter().all(|file| file.work.is_none()) => {
                return Some("No agent has read or edited a file of the code map in this session.".into());
            }
            _ => None,
        }
        .cloned()
    }

    pub fn layer(&self, measure: Measure) -> Result<Layer, String> {
        if let Some(reason) = self.missing(measure) {
            return Err(reason);
        }
        let all = 0..self.files.len();
        Ok(match measure {
            Measure::LastAuthor => {
                self.named(all.map(|ix| self.record(ix).map(|record| record.last_author.as_str())), "Never committed")
            }
            Measure::LastAgent => {
                let last = |ix: usize| self.files[ix].work.map(|work| self.agent(work.last));
                self.named(all.map(last), "Not touched")
            }
            Measure::Touched => sorted(
                all.map(|ix| self.files[ix].work.map_or(0, |work| work.how as u8 + 1)),
                &[
                    ("Not touched", Tone::Quiet, 0),
                    ("Read", Tone::Level(4), 1),
                    ("Edited after reading it", Tone::Good, 3),
                    ("Edited without reading it", Tone::Bad, 4),
                ],
            ),
            Measure::Tested => sorted(
                all.map(|ix| self.files[ix].tested as u8),
                &[("A test uses it", Tone::Good, 1), ("No test uses it", Tone::Bad, 4), ("Is a test", Tone::Quiet, 0)],
            ),
            Measure::Age => {
                let step = |ix| match self.number(measure, ix) {
                    None => 5,
                    Some(days) => [7.0, 30.0, 90.0, 180.0].iter().filter(|limit| days >= **limit).count() as u8,
                };
                sorted(
                    all.map(step),
                    &[
                        ("Less than a week", Tone::Level(0), 0),
                        ("1 to 4 weeks", Tone::Level(1), 1),
                        ("1 to 3 months", Tone::Level(2), 2),
                        ("3 to 6 months", Tone::Level(3), 3),
                        ("More than 6 months", Tone::Level(4), 4),
                        ("Never committed", Tone::Quiet, 0),
                    ],
                )
            }
            _ => self.counted(measure),
        })
    }

    fn counted(&self, measure: Measure) -> Layer {
        let values: Vec<Option<f64>> = (0..self.files.len()).map(|ix| self.number(measure, ix)).collect();
        let bounds = bounds(values.iter().flatten().copied().collect());
        let last = bounds.len().saturating_sub(1).max(1);
        let text = |value: f64| if measure == Measure::Size { bytes(value) } else { format!("{value}") };
        let mut names: Vec<(String, Tone, u8)> = Vec::new();
        for (ix, high) in bounds.iter().enumerate() {
            let low = match ix.checked_sub(1) {
                None => values.iter().flatten().copied().fold(*high, f64::min),
                Some(before) if measure == Measure::Size => bounds[before],
                Some(before) => bounds[before] + 1.0,
            };
            let label = if low == *high { text(*high) } else { format!("{} to {}", text(low), text(*high)) };
            let level = (ix * 4 / last) as u8;
            names.push((label, Tone::Level(level), level));
        }
        names.push(("Never committed".into(), Tone::Quiet, 0));
        let step = |value: &Option<f64>| match value {
            Some(value) => bounds.iter().take_while(|bound| *value > **bound).count().min(bounds.len() - 1) as u8,
            None => bounds.len() as u8,
        };
        let steps: Vec<(&str, Tone, u8)> =
            names.iter().map(|(label, tone, level)| (&label[..], *tone, *level)).collect();
        sorted(values.iter().map(step), &steps)
    }

    fn named<'a>(&self, names: impl Iterator<Item = Option<&'a str>>, none: &str) -> Layer {
        let names: Vec<Option<&str>> = names.collect();
        let mut counts: HashMap<&str, usize> = HashMap::new();
        names.iter().flatten().for_each(|name| *counts.entry(name).or_default() += 1);
        let mut order: Vec<(&str, usize)> = counts.into_iter().collect();
        order.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let shown = order.len().min(NAMES);
        let rest = format!("{} others", order.len() - shown);
        let mut steps: Vec<(&str, Tone, u8)> =
            order[..shown].iter().enumerate().map(|(ix, (name, _))| (*name, Tone::Name(ix as u8), 2)).collect();
        steps.push((&rest, Tone::Fine, 2));
        steps.push((none, Tone::Quiet, 0));
        let step = |name: &Option<&str>| match name {
            Some(name) => order[..shown].iter().position(|(known, _)| known == name).unwrap_or(shown) as u8,
            None => shown as u8 + 1,
        };
        sorted(names.iter().map(step), &steps)
    }

    /// How much a file stands out on a measure, 0 to 1.2, with the reason. None when it does not.
    fn notable(&self, measure: Measure, layer: &Layer, most: f64, file: usize) -> Option<(f32, String)> {
        let fact = self.files.get(file)?;
        let level = layer.steps.get(*layer.of.get(file)? as usize)?.level;
        let graded = |text: String| {
            let share = self.number(measure, file)? / most.max(1.0);
            (level >= 3).then(|| (f32::from(level) / 4.0 + 0.2 * share as f32, text))
        };
        match measure {
            Measure::UsedBy => graded(match fact.used_by {
                1 => "1 file uses it".into(),
                count => format!("{count} files use it"),
            }),
            Measure::Size => graded(format!("it is {}", bytes(fact.bytes))),
            Measure::Age => graded(format!("its last commit was {} ago", ago(self.now - self.record(file)?.last))),
            Measure::Churn => graded(format!("{} lines changed over its life", self.record(file)?.churn)),
            Measure::Authors => graded(format!("{} people have changed it", self.record(file)?.authors.len())),
            Measure::Uncommitted => {
                let lines = self.lines(file);
                let share = f64::from(lines) / most.max(1.0);
                (lines > 0).then(|| (0.4 + 0.8 * share as f32, format!("{lines} changed lines are not committed")))
            }
            Measure::LastAuthor => {
                let record = self.record(file)?;
                let alone = record.authors.len() == 1 && record.commits > 1;
                alone.then(|| (0.8, format!("only {} has ever changed it", record.last_author)))
            }
            Measure::LastAgent => fact.work.map(|work| {
                let verb = if work.how == How::Read { "read" } else { "worked on" };
                (0.5, format!("{} {verb} it last", self.agent(work.last)))
            }),
            Measure::Touched => match fact.work? {
                Work { how: How::Blind, by, .. } => {
                    Some((1.0, format!("{} edited it without reading it first", self.agent(by))))
                }
                Work { how: How::Edited, by, .. } => {
                    Some((0.5, format!("{} edited it in this session", self.agent(by))))
                }
                _ => None,
            },
            Measure::Tested => (fact.tested == Tested::No).then(|| (1.0, "no test uses it".into())),
        }
    }

    /// The files that stand out on both measures at once, strongest first.
    pub fn looks(&self, (a, b): (Measure, Measure), (in_a, in_b): (&Layer, &Layer), limit: usize) -> Vec<Look> {
        let most = |measure| (0..self.files.len()).filter_map(|ix| self.number(measure, ix)).fold(0.0, f64::max);
        let (most_a, most_b) = (most(a), most(b));
        let mut looks: Vec<Look> = (0..self.files.len())
            .filter_map(|file| {
                let (score, mut reason) = self.notable(a, in_a, most_a, file)?;
                let mut total = score;
                if a != b {
                    let (score, more) = self.notable(b, in_b, most_b, file)?;
                    total *= score;
                    reason = format!("{reason}, and {more}");
                }
                let mut letters = reason.chars();
                let reason: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
                Some(Look { file, reason: format!("{reason}."), score: total })
            })
            .collect();
        looks.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.file.cmp(&b.file)));
        looks.truncate(limit);
        looks
    }

    /// Every number about one file, as label and value.
    pub fn about(&self, file: usize) -> Vec<(&'static str, String)> {
        let Some(fact) = self.files.get(file) else { return Vec::new() };
        let record = self.record(file);
        let committed = |value: &dyn Fn(&Record) -> String| match (&self.records, record) {
            (Err(_), _) => "Unknown".into(),
            (_, None) => "Never committed".into(),
            (_, Some(record)) => value(record),
        };
        let touched = fact.work.map_or("No".into(), |work| match work.how {
            How::Read => "Read".into(),
            How::Edited => format!("Edited by {}", self.agent(work.by)),
            How::Blind => format!("Edited by {}, not read first", self.agent(work.by)),
        });
        vec![
            ("Used by", plural(u64::from(fact.used_by), "file")),
            ("Size", bytes(fact.bytes)),
            ("Last commit", committed(&|record| format!("{} ago", ago(self.now - record.last)))),
            ("Lines changed ever", committed(&|record| record.churn.to_string())),
            ("Authors", committed(&|record| record.authors.len().to_string())),
            ("Last author", committed(&|record| record.last_author.clone())),
            (
                "Tested",
                match fact.tested {
                    Tested::ByTest => "A test uses it",
                    Tested::No => "No test uses it",
                    Tested::IsTest => "Is a test",
                }
                .into(),
            ),
            (
                "Not committed",
                self.uncommitted.as_ref().map_or("Unknown".into(), |_| plural(u64::from(self.lines(file)), "line")),
            ),
            ("Touched in this session", touched),
            ("Last agent", fact.work.map_or("None".into(), |work| self.agent(work.last).to_owned())),
        ]
    }
}

/// Builds a layer from the step of each file, leaving out steps with no file.
fn sorted(of: impl Iterator<Item = u8>, names: &[(&str, Tone, u8)]) -> Layer {
    let of: Vec<u8> = of.collect();
    let mut place = vec![0; names.len()];
    let mut steps = Vec::new();
    for (ix, (label, tone, level)) in names.iter().enumerate() {
        let count = of.iter().filter(|step| **step as usize == ix).count();
        place[ix] = steps.len() as u8;
        if count > 0 {
            steps.push(Step { label: (*label).to_owned(), count, tone: *tone, level: *level });
        }
    }
    Layer { steps, of: of.into_iter().map(|step| place[step as usize]).collect() }
}

/// Upper ends of at most five steps. Zero stands alone, and the top steps are small, because what
/// stands out is a few files and never a fifth of the project.
fn bounds(mut values: Vec<f64>) -> Vec<f64> {
    values.sort_by(f64::total_cmp);
    let mut distinct = values.clone();
    distinct.dedup();
    if distinct.len() <= 5 {
        return if distinct.is_empty() { vec![0.0] } else { distinct };
    }
    let zeros = values.partition_point(|value| *value <= 0.0);
    let (rest, shares) = (&values[zeros..], [0.4, 0.65, 0.85, 0.95]);
    let shares = if zeros > 0 { &shares[1..] } else { &shares[..] };
    let mut bounds = if zeros > 0 { vec![0.0] } else { Vec::new() };
    let top = rest[rest.len() - 1];
    for share in shares {
        let bound = round(rest[(rest.len() as f64 * share) as usize]);
        if bound < top && bounds.last().is_none_or(|last| bound > *last) {
            bounds.push(bound);
        }
    }
    bounds.push(top);
    bounds
}

/// Down to two digits, so a legend is easy to read.
fn round(value: f64) -> f64 {
    let size = 10f64.powf((value.max(1.0).log10().floor() - 1.0).max(0.0));
    (value / size).floor() * size
}

fn bytes(value: f64) -> String {
    match value {
        value if value < 1000.0 => format!("{value:.0} B"),
        value if value < 1_000_000.0 => format!("{:.1} KB", value / 1000.0),
        value => format!("{:.1} MB", value / 1_000_000.0),
    }
}

pub fn plural(count: u64, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

/// "3 days", "5 months".
fn ago(ms: Millis) -> String {
    let days = (ms / DAY).max(0.0);
    match days {
        days if days < 1.0 => plural((days * 24.0) as u64, "hour"),
        days if days < 60.0 => plural(days as u64, "day"),
        days if days < 730.0 => plural((days / 30.4) as u64, "month"),
        days => plural((days / 365.25) as u64, "year"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::history;
    use super::*;

    fn touch(session: &str, path: &str, kind: ToolKind, at: Millis) -> Touch {
        Touch { session: session.into(), call: format!("{path}{at}"), path: path.into(), kind, at, ended: Some(at) }
    }

    fn demo() -> Facts {
        let now = 1_000_000_000_000.0;
        let seed = crate::demo::seed(now);
        let records = history::demo(&seed.files, now).records(usize::MAX);
        let uncommitted = [("src/auth/passkey-routes.ts".to_owned(), 77), ("src/auth/session.ts".to_owned(), 4)];
        let atlas = Atlas::from_wire(seed.files, seed.nodes, seed.edges);
        let sessions: Vec<Id> = vec!["a".into(), "b".into()];
        let touches = [
            touch("a", "src/auth/session.ts", ToolKind::Read, 1.0),
            touch("a", "src/auth/session.ts", ToolKind::Edit, 2.0),
            touch("a", "src/auth/tokens.ts", ToolKind::Read, 3.0),
            touch("b", "src/auth/tokens.ts", ToolKind::Edit, 4.0),
            touch("b", "src/auth/tokens.ts", ToolKind::Edit, 5.0),
            touch("a", "src/auth/tokens.ts", ToolKind::Read, 6.0),
        ];
        let files = files(&atlas, &touches, &sessions, |path| atlas.find(path));
        Facts {
            files,
            agents: vec!["Ann".into(), "Bo".into()],
            records: Ok(Arc::new(records)),
            uncommitted: Ok(uncommitted.into()),
            now,
        }
    }

    fn find(facts: &Facts, path: &str) -> usize {
        facts.files.iter().position(|file| file.path == path).expect("a demo file")
    }

    #[test]
    fn an_edit_counts_as_unread_until_the_same_agent_has_seen_the_file() {
        let facts = demo();
        let work = |path| facts.files[find(&facts, path)].work.expect("touched");
        assert_eq!(work("src/auth/session.ts"), Work { how: How::Edited, by: 0, last: 0 });
        // Ann's reading does not help Bo, and Bo's second edit does not undo the first.
        assert_eq!(work("src/auth/tokens.ts"), Work { how: How::Blind, by: 1, last: 0 });
    }

    #[test]
    fn every_measure_counts_every_file_once() {
        let facts = demo();
        for measure in Measure::ALL {
            let layer = facts.layer(measure).expect("the demo has all data");
            assert_eq!(layer.of.len(), facts.files.len());
            assert_eq!(layer.steps.iter().map(|step| step.count).sum::<usize>(), facts.files.len(), "{measure:?}");
            assert!(layer.steps.iter().all(|step| step.count > 0 && !step.label.is_empty()), "{measure:?}");
            for (ix, step) in layer.steps.iter().enumerate() {
                assert_eq!(layer.of.iter().filter(|of| **of as usize == ix).count(), step.count);
            }
        }
    }

    #[test]
    fn steps_set_zero_and_the_few_largest_apart() {
        let values: Vec<f64> = (0..200).map(|ix| if ix < 50 { 0.0 } else { f64::from(ix) }).collect();
        let bounds = bounds(values.clone());
        assert_eq!((bounds.len(), bounds[0], bounds[4]), (5, 0.0, 199.0));
        assert!(values.iter().filter(|value| **value > bounds[3]).count() < 20);
        assert_eq!(super::bounds(vec![3.0, 1.0, 3.0]), [1.0, 3.0]);
        assert_eq!(super::bounds(Vec::new()), [0.0]);
    }

    #[test]
    fn looks_need_both_measures_and_say_why() {
        let facts = demo();
        let pair = (Measure::Uncommitted, Measure::Touched);
        let layers = (facts.layer(pair.0).expect("known"), facts.layer(pair.1).expect("known"));
        let looks = facts.looks(pair, (&layers.0, &layers.1), 8);
        assert_eq!(looks.len(), 1);
        assert_eq!(looks[0].reason, "4 changed lines are not committed, and Ann edited it in this session.");
        let pair = (Measure::Churn, Measure::Tested);
        let layers = (facts.layer(pair.0).expect("known"), facts.layer(pair.1).expect("known"));
        let looks = facts.looks(pair, (&layers.0, &layers.1), 8);
        assert!(!looks.is_empty() && looks.iter().all(|look| facts.files[look.file].tested == Tested::No));
        assert!(looks.windows(2).all(|pair| pair[0].score >= pair[1].score));
    }

    #[test]
    fn a_measure_without_data_says_why() {
        let mut facts = demo();
        facts.records = Err("No git here.".into());
        facts.files.iter_mut().for_each(|file| file.work = None);
        assert_eq!(facts.layer(Measure::Churn), Err("No git here.".into()));
        assert!(facts.layer(Measure::Touched).is_err_and(|reason| reason.starts_with("No agent")));
        assert!(facts.layer(Measure::UsedBy).is_ok());
        assert!(facts.about(0).iter().any(|(_, value)| value == "Unknown"));
    }

    #[test]
    fn agents_get_short_names() {
        let seed = crate::demo::seed(0.0);
        let mut store = Store::default();
        let ids: Vec<Id> = seed.sessions.iter().take(5).map(|info| info.id.clone()).collect();
        store.set_sessions(seed.sessions);
        assert_eq!(agent_names(&store, &ids), ["Orchestrator", "Server", "Client", "Scout", "Reviewer"]);
        assert_eq!(agent_names(&store, &[ids[1].clone(), ids[1].clone()]), ["Server", "Server 2"]);
    }
}
