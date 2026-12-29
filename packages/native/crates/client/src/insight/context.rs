//! What fills an agent's context window, and which of it was worth carrying.

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use crate::insight::case::{Case, Record, price};
use crate::insight::window::{ByKind, Item, Kind, Window};
use crate::model::*;

/// Columns on the chart. Longer runs share them.
const COLUMNS: usize = 160;
/// Steps that show how fast the window grows.
const LATELY: usize = 8;
/// Items kept for the list of the biggest ones.
const HEAVY: usize = 100;

type Place = (usize, usize);

/// What became of something the agent read.
#[derive(Clone, Debug, PartialEq)]
pub enum Fate {
    /// Edited, named or quoted later, at this step.
    Edited(usize),
    Named(usize),
    /// A name that first appeared in it was used at this step.
    Quoted(usize, String),
    /// The very same was read again, so this copy is a double.
    Doubled(usize),
    /// Nothing the agent wrote later points back at it.
    Unused,
    /// It has not been sent often enough to tell.
    New,
    /// For outputs that leave no trace to look for.
    Unknown,
}

impl Fate {
    pub fn is_waste(&self) -> bool {
        matches!(self, Self::Unused | Self::Doubled(_))
    }
}

/// Something sitting in the window now.
#[derive(Clone, Debug, PartialEq)]
pub struct Carried {
    pub item: Item,
    pub fate: Fate,
    /// Steps that sent it again after the first.
    pub repeats: usize,
}

/// One or more steps next to each other. The numbers are of the fullest one.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub step: usize,
    pub sent: ByKind,
    pub compacted: bool,
}

impl Column {
    pub fn total(&self) -> f64 {
        self.sent.iter().sum()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scan {
    pub id: Id,
    pub agent: String,
    pub title: String,
    pub model: Option<ModelRef>,
    /// Tokens its model takes, when the catalogue knows.
    pub limit: Option<f64>,
    pub window: Window,
    pub columns: Vec<Column>,
    /// Tokens the next step will send, about.
    pub next: f64,
    /// What sending them costs before anything is written.
    pub next_cost: Option<f64>,
    /// Tokens the window grows by per step lately.
    pub growth: f64,
    /// Biggest first.
    pub heavy: Vec<Carried>,
    /// Things read, sent on and not used: how many, their tokens, and what carrying them cost.
    pub waste: (usize, f64, f64),
    /// Some step had a price, so amounts mean something.
    pub priced: bool,
}

impl Scan {
    pub fn of(record: &Record, models: &[ModelInfo]) -> Self {
        let window = Window::of(record, models);
        let fates = fates(record, &window);
        let mut heavy: Vec<Carried> = window
            .now()
            .map(|(ix, item)| Carried {
                item: item.clone(),
                fate: fates[ix].clone(),
                repeats: item.repeats(window.steps.len()),
            })
            .collect();
        heavy.sort_by(|a, b| b.item.size.total_cmp(&a.item.size));
        let waste = heavy
            .iter()
            .filter(|carried| carried.fate.is_waste())
            .fold((0, 0.0, 0.0), |sum, carried| (sum.0 + 1, sum.1 + carried.item.size, sum.2 + carried.item.carried));
        heavy.truncate(HEAVY);
        let model = window.steps.last().map(|step| step.model.clone()).or(record.info.model.clone());
        let known = model
            .as_ref()
            .and_then(|model| models.iter().find(|known| known.id == model.id && known.provider == model.provider));
        let rates = model.as_ref().and_then(|model| price(models, model));
        let next_cost = rates.map(|rates| {
            let again = if rates.cache.read > 0.0 { rates.cache.read } else { rates.input };
            let cost = |(_, item): (usize, &Item)| item.size * if item.since.is_some() { again } else { rates.input };
            window.now().map(cost).sum::<f64>() / 1_000_000.0
        });
        Self {
            id: record.info.id.clone(),
            agent: record.agent().to_owned(),
            title: record.title().to_owned(),
            limit: known.map(|known| known.limit.context).filter(|limit| *limit > 0.0),
            model,
            columns: columns(&window),
            next: window.next(),
            next_cost: next_cost.filter(|_| !window.steps.is_empty()),
            growth: growth(&window),
            heavy,
            waste,
            priced: window.steps.iter().any(|step| step.worth().is_some_and(|worth| worth > 0.0)),
            window,
        }
    }

    /// Steps left before the window is full, at the recent growth.
    pub fn room(&self) -> Option<usize> {
        let left = self.limit? - self.next;
        (self.growth >= 1.0).then(|| (left / self.growth).max(0.0) as usize)
    }
}

/// Every agent of a session, in the order they started.
pub fn scan(case: &Case, models: &[ModelInfo]) -> Vec<Scan> {
    case.records.iter().map(|record| Scan::of(record, models)).collect()
}

fn columns(window: &Window) -> Vec<Column> {
    let per = window.steps.len().div_ceil(COLUMNS).max(1);
    let mut steps = window.steps.iter().enumerate().peekable();
    let mut columns = Vec::new();
    while steps.peek().is_some() {
        let group: Vec<_> = steps.by_ref().take(per).collect();
        let fullest = group.iter().copied().reduce(|a, b| if b.1.total() > a.1.total() { b } else { a });
        columns.extend(fullest.map(|(step, full)| Column {
            step,
            sent: full.sent,
            compacted: group.iter().any(|(_, step)| step.compacted),
        }));
    }
    columns
}

fn growth(window: &Window) -> f64 {
    let mut totals: Vec<f64> =
        window.steps.iter().rev().filter(|step| step.reported()).take(LATELY + 1).map(|step| step.total()).collect();
    totals.reverse();
    let mut grown: Vec<f64> = totals.windows(2).map(|pair| pair[1] - pair[0]).filter(|by| *by > 0.0).collect();
    grown.sort_by(f64::total_cmp);
    grown.get(grown.len() / 2).copied().unwrap_or_default()
}

/// First and last place where the agent wrote a word.
type Words<'a> = FxHashMap<&'a str, (Place, Place)>;

/// What became of each item of the window, in the same order.
fn fates(record: &Record, window: &Window) -> Vec<Fate> {
    let names: FxHashSet<&str> = window
        .items
        .iter()
        .filter(|item| item.kind == Kind::Read)
        .filter_map(|item| Some(name(item.path.as_deref()?)))
        .collect();
    let mut words = Words::default();
    let mut edits: FxHashMap<&str, Vec<Place>> = FxHashMap::default();
    for item in window.items.iter().filter(|item| item.kind == Kind::Edit) {
        edits.entry(item.path.as_deref().unwrap_or_default()).or_default().push(item.place);
    }
    let mut reads: FxHashMap<String, Place> = FxHashMap::default();
    // Steps by the message they are.
    let mut steps = vec![0; record.messages.len()];
    let mut step = 0;
    for (ix, message) in record.messages.iter().enumerate() {
        steps[ix] = step;
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        step += 1;
        for (part_ix, part) in assistant.content.iter().enumerate() {
            let place = (ix, part_ix);
            match part {
                Part::Text { text } | Part::Reasoning { text, .. } => note(&mut words, text, place, &names),
                Part::Tool(tool) => {
                    if let Some(input) = tool.state.input() {
                        strings(input, &mut |text| note(&mut words, text, place, &names));
                        if ToolKind::of(&tool.name) == ToolKind::Read {
                            reads.insert(input.to_string(), place);
                        }
                    }
                }
                Part::Unknown => {}
            }
        }
    }
    let call = |place: Place| match &record.messages.get(place.0)?.body {
        MessageBody::Assistant(assistant) => match assistant.content.get(place.1)? {
            Part::Tool(tool) => Some(tool),
            _ => None,
        },
        _ => None,
    };
    let at = |place: Place| steps.get(place.0).copied().unwrap_or_default();
    let fate = |item: &Item| {
        if !matches!(item.kind, Kind::Read | Kind::Search) {
            return Fate::Unknown;
        }
        let Some(tool) = call(item.place) else { return Fate::Unknown };
        // Calls made side by side were written before any of them had an answer.
        let ready = tool.time.completed.unwrap_or(tool.time.created);
        let after = |place: &Place| {
            place.0 > item.place.0
                || *place > item.place && call(*place).is_none_or(|later| later.time.created >= ready)
        };
        if let Some(path) = item.path.as_deref() {
            if let Some(edit) = edits.get(path).and_then(|edits| edits.iter().copied().find(after)) {
                return Fate::Edited(at(edit));
            }
            let again = tool.state.input().and_then(|input| reads.get(&input.to_string())).copied().filter(after);
            if let Some(again) = again {
                return Fate::Doubled(at(again));
            }
            if let Some((_, last)) = words.get(name(path)).filter(|(_, last)| after(last)) {
                return Fate::Named(at(*last));
            }
        }
        let output = tool.state.text();
        let mut quoted = None;
        split(&output, &mut |word, whole| {
            if quoted.is_some() {
                return;
            }
            let Some((first, last)) = words.get(word) else { return };
            // A file found by a search counts whenever it is named after. A name counts only when
            // the agent had not used it before, or it did not learn it here.
            let place = if whole && item.kind == Kind::Search { last } else { first };
            if after(place) {
                quoted = Some(Fate::Quoted(at(*place), word.to_owned()));
            }
        });
        if let Some(quoted) = quoted {
            return quoted;
        }
        if item.repeats(window.steps.len()) < 2 { Fate::New } else { Fate::Unused }
    };
    window.items.iter().map(fate).collect()
}

fn name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn note<'a>(words: &mut Words<'a>, text: &'a str, place: Place, names: &FxHashSet<&str>) {
    let mut add = |word: &'a str| {
        words.entry(word).and_modify(|(_, last)| *last = place).or_insert((place, place));
    };
    split(text, &mut |word, _| add(word));
    // Names like Makefile look like any other word.
    let runs = text.split(|c: char| !c.is_alphanumeric() && !"_-.".contains(c));
    runs.map(|word| word.trim_end_matches('.')).filter(|word| names.contains(word)).for_each(add);
}

/// Calls `found` with every word that is unlikely to be there by chance: file names (true) and
/// names from code such as `createSession` or `session_id` (false).
fn split<'a>(text: &'a str, found: &mut impl FnMut(&'a str, bool)) {
    for run in text.split(|c: char| !c.is_alphanumeric() && !"_-.".contains(c)) {
        let run = run.trim_matches(['.', '-']);
        let ending = run.rsplit_once('.').map_or("", |(_, ending)| ending);
        if (1..=5).contains(&ending.len()) && ending.chars().any(char::is_alphabetic) && run.len() < 120 {
            found(run, true);
        }
        run.split(['.', '-']).filter(|word| is_name(word)).for_each(|word| found(word, false));
    }
}

fn is_name(word: &str) -> bool {
    let humped = || word.chars().zip(word.chars().skip(1)).any(|(a, b)| a.is_lowercase() && b.is_uppercase());
    (6..80).contains(&word.len()) && (word.trim_matches('_').contains('_') || humped())
}

fn strings<'a>(value: &'a Value, found: &mut impl FnMut(&'a str)) {
    match value {
        Value::String(text) => found(text),
        Value::Array(values) => values.iter().for_each(|value| strings(value, found)),
        Value::Object(fields) => fields.values().for_each(|value| strings(value, found)),
        _ => {}
    }
}
