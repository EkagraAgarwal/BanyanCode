//! Where the money and the tokens of a session went.

use crate::insight::case::{Case, price};
use crate::insight::window::{ByKind, Kind, Step, Window, bill, prompt};
use crate::model::*;

pub const MINUTE: Millis = 60_000.0;
/// The burn rate looks this far back.
pub const RECENT: Millis = 5.0 * MINUTE;
/// Without a finished step for this long, and none under way, the session is idle.
const QUIET: Millis = 2.0 * MINUTE;
/// A step that has been under way for this long was cut off without the server saying so.
const LOST: Millis = 30.0 * MINUTE;
/// Points on the cost chart, and agents with a band of their own.
const POINTS: usize = 96;
pub const BANDS: usize = 7;
/// Costs closer than this are the same.
const CENT_PART: f64 = 0.000_5;

/// Which prices the amounts are in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Basis {
    /// What the server charged.
    #[default]
    Charged,
    /// The server charged nothing, as on a subscription, so these are catalogue prices.
    Listed,
    /// No charge and no price. Only tokens can be compared.
    Unknown,
}

/// One agent or one model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Slice {
    pub cost: f64,
    pub tokens: Tokens,
    pub steps: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentSlice {
    pub record: usize,
    pub sum: Slice,
    /// The server's total for this agent minus its steps.
    pub gap: f64,
    /// Its dearest step.
    pub peak: Option<Moment>,
    pub running: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelSlice {
    pub model: ModelRef,
    pub sum: Slice,
}

/// One step of one agent.
#[derive(Clone, Debug, PartialEq)]
pub struct Moment {
    pub record: usize,
    pub message: Id,
    pub at: Millis,
    pub cost: f64,
    pub sent: f64,
    pub wrote: f64,
}

/// What tokens were for. The split inside a step is an estimate.
#[derive(Clone, Debug, PartialEq)]
pub struct Purpose {
    pub kind: Kind,
    /// Dollars for writing it, and for sending it with every step after.
    pub wrote: f64,
    pub sent: f64,
    pub wrote_tokens: f64,
    pub sent_tokens: f64,
    /// The step that spent most on it.
    pub peak: Option<Moment>,
}

impl Purpose {
    pub fn cost(&self) -> f64 {
        self.wrote + self.sent
    }

    pub fn tokens(&self) -> f64 {
        self.wrote_tokens + self.sent_tokens
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Savings {
    /// What the sent tokens cost with the cache, and what they would have cost without one.
    pub paid: f64,
    pub full: f64,
    /// Share of sent tokens that came from the cache, 0 to 1, over all steps.
    pub hits: f64,
    /// Steps left out because their model has no price or no cache price.
    pub unpriced: usize,
}

/// The money spent up to each of `at`, one band per agent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Curve {
    pub at: Vec<Millis>,
    pub bands: Vec<Band>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Band {
    /// None for all agents past the first few.
    pub record: Option<usize>,
    pub spent: Vec<f64>,
}

impl Curve {
    pub fn total(&self, point: usize) -> f64 {
        self.bands.iter().filter_map(|band| band.spent.get(point)).sum()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pace {
    /// Dollars per minute over the last few minutes, zero while idle.
    pub recent: f64,
    /// Dollars per minute over all the time some agent was working.
    pub whole: f64,
    pub worked: Millis,
    pub idle: bool,
}

/// The same tokens on another model.
#[derive(Clone, Debug, PartialEq)]
pub struct Swap {
    pub model: ModelRef,
    pub name: String,
    pub cost: f64,
    /// Used in this session.
    pub used: bool,
    /// The biggest step would not have fit in its context window.
    pub small: bool,
    /// It has no price for cached tokens, so they count at full price.
    pub no_cache: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outlook {
    Over {
        by: f64,
    },
    /// Nothing is being spent right now.
    Holding {
        left: f64,
    },
    /// `recent` when the last few minutes set the pace, and not the whole run.
    Lasts {
        left: f64,
        minutes: f64,
        recent: bool,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ledger {
    pub basis: Basis,
    /// Sum over all steps, in the prices of `basis`.
    pub steps_cost: f64,
    /// The server's totals of all agents. They are of now, also when looking back.
    pub session_cost: f64,
    pub tokens: Tokens,
    pub steps: usize,
    /// Steps under way, whose price is not known yet.
    pub open: usize,
    /// Finished steps the server charged nothing for, and their catalogue price.
    pub free: usize,
    pub free_listed: f64,
    /// Summaries of older steps. The app is not told what they cost.
    pub summaries: usize,
    /// Agents that cost something but have no steps here.
    pub unseen: usize,
    /// Dearest first.
    pub agents: Vec<AgentSlice>,
    pub models: Vec<ModelSlice>,
    pub purposes: Vec<Purpose>,
    pub dearest: Vec<Moment>,
    pub savings: Option<Savings>,
    pub curve: Curve,
    pub pace: Pace,
    /// Cheapest first.
    pub swaps: Vec<Swap>,
    /// Some reported totals are far above what the visible text explains.
    pub loose: bool,
}

struct Entry {
    record: usize,
    step: Step,
    cost: f64,
}

impl Entry {
    fn moment(&self) -> Moment {
        let tokens = self.step.tokens.unwrap_or_default();
        Moment {
            record: self.record,
            message: self.step.message.clone(),
            at: self.step.at,
            cost: self.cost,
            sent: prompt(&tokens),
            wrote: tokens.output + tokens.reasoning,
        }
    }
}

impl Ledger {
    pub fn of(case: &Case, moment: Millis, models: &[ModelInfo]) -> Self {
        let windows: Vec<Window> = case.records.iter().map(|record| Window::of(record, models)).collect();
        let loose = windows.iter().any(|window| window.loose);
        let steps = || windows.iter().flat_map(|window| &window.steps);
        let charged: f64 = steps().filter_map(|step| step.cost).sum();
        let listed: f64 = steps().filter_map(|step| step.listed).sum();
        let session_cost: f64 = case.records.iter().map(|record| record.info.cost).sum();
        let basis = match () {
            () if charged > 0.0 || session_cost > 0.0 => Basis::Charged,
            () if listed > 0.0 => Basis::Listed,
            () => Basis::Unknown,
        };
        let cost = |step: &Step| match basis {
            Basis::Charged => step.cost,
            Basis::Listed => step.listed,
            Basis::Unknown => None,
        };
        let entries: Vec<Entry> = windows
            .into_iter()
            .enumerate()
            .flat_map(|(record, window)| window.steps.into_iter().map(move |step| (record, step)))
            .map(|(record, step)| Entry { record, cost: cost(&step).unwrap_or_default(), step })
            .collect();

        let mut ledger = Self {
            basis,
            steps_cost: entries.iter().map(|entry| entry.cost).sum(),
            session_cost,
            steps: entries.len(),
            open: entries.iter().filter(|entry| is_open(entry, moment)).count(),
            loose,
            ..Default::default()
        };
        for entry in &entries {
            let tokens = entry.step.tokens.unwrap_or_default();
            add(&mut ledger.tokens, &tokens);
            if entry.step.cost == Some(0.0) && tokens.total() > 0.0 {
                ledger.free += 1;
                ledger.free_listed += entry.step.listed.unwrap_or_default();
            }
        }
        for record in &case.records {
            let summary = |message: &&Message| matches!(message.body, MessageBody::Compaction { .. });
            ledger.summaries += record.messages.iter().filter(summary).count();
            ledger.unseen += usize::from(record.info.cost > CENT_PART && record.assistants().next().is_none());
        }
        ledger.agents = agents(case, &entries, basis, moment);
        ledger.models = by_model(&entries);
        ledger.purposes = purposes(&entries, basis);
        ledger.dearest = dearest(&entries);
        ledger.savings = savings(&entries, models);
        ledger.curve = curve(case, &entries, moment);
        ledger.pace = pace(&entries, moment);
        ledger.swaps = swaps(&entries, models);
        ledger
    }

    /// What the server's totals hold that no step here explains. Only fair to ask about now.
    pub fn gap(&self) -> Option<f64> {
        let gap = self.session_cost - self.steps_cost;
        (self.basis == Basis::Charged && gap.abs() > CENT_PART.max(self.session_cost * 0.001)).then_some(gap)
    }

    /// How long `budget` lasts once `spent` is gone.
    pub fn outlook(&self, budget: f64, spent: f64) -> Outlook {
        let left = budget - spent;
        if left <= 0.0 {
            return Outlook::Over { by: -left };
        }
        // Long steps report their price late. Until then the pace of the whole run is the better guess.
        let recent = self.pace.recent > 0.0;
        let pace = if recent { self.pace.recent } else { self.pace.whole };
        if self.pace.idle || pace <= 0.0 {
            return Outlook::Holding { left };
        }
        Outlook::Lasts { left, minutes: left / pace, recent }
    }
}

fn add(sum: &mut Tokens, tokens: &Tokens) {
    sum.input += tokens.input;
    sum.output += tokens.output;
    sum.reasoning += tokens.reasoning;
    sum.cache.read += tokens.cache.read;
    sum.cache.write += tokens.cache.write;
}

impl Slice {
    fn take(&mut self, entry: &Entry) {
        self.cost += entry.cost;
        self.steps += 1;
        add(&mut self.tokens, &entry.step.tokens.unwrap_or_default());
    }
}

fn dearer<'a>(a: &'a Entry, b: &'a Entry) -> &'a Entry {
    let rank = |entry: &Entry| (entry.cost, entry.step.tokens.map_or(0.0, |tokens| tokens.total()));
    if rank(b) > rank(a) { b } else { a }
}

fn agents(case: &Case, entries: &[Entry], basis: Basis, moment: Millis) -> Vec<AgentSlice> {
    let mut agents: Vec<AgentSlice> = case
        .records
        .iter()
        .enumerate()
        .map(|(ix, record)| {
            let own = || entries.iter().filter(|entry| entry.record == ix);
            let mut sum = Slice::default();
            own().for_each(|entry| sum.take(entry));
            let gap = if basis == Basis::Charged { record.info.cost - sum.cost } else { 0.0 };
            AgentSlice {
                record: ix,
                gap: if gap.abs() > CENT_PART { gap } else { 0.0 },
                peak: own().reduce(dearer).map(Entry::moment),
                running: own().next_back().is_some_and(|entry| is_open(entry, moment)),
                sum,
            }
        })
        .collect();
    let rank = |agent: &AgentSlice| (agent.sum.cost + agent.gap.max(0.0), agent.sum.tokens.total());
    agents.sort_by(|a, b| rank(b).partial_cmp(&rank(a)).unwrap_or(std::cmp::Ordering::Equal));
    agents
}

fn by_model(entries: &[Entry]) -> Vec<ModelSlice> {
    let mut models: Vec<ModelSlice> = Vec::new();
    for entry in entries {
        let model = &entry.step.model;
        let known =
            models.iter().position(|slice| slice.model.id == model.id && slice.model.provider == model.provider);
        let ix = known.unwrap_or_else(|| {
            // Levels of one model share a price, so they share a row.
            let model = ModelRef { variant: None, ..model.clone() };
            models.push(ModelSlice { model, sum: Slice::default() });
            models.len() - 1
        });
        models[ix].sum.take(entry);
    }
    models
        .sort_by(|a, b| b.sum.cost.total_cmp(&a.sum.cost).then(b.sum.tokens.total().total_cmp(&a.sum.tokens.total())));
    models
}

fn purposes(entries: &[Entry], basis: Basis) -> Vec<Purpose> {
    let sum = |kind: Kind, of: fn(&Step) -> &ByKind, scale: fn(&Entry) -> f64| -> f64 {
        entries.iter().map(|entry| of(&entry.step)[kind as usize] * scale(entry)).sum()
    };
    let mut purposes: Vec<Purpose> = Kind::ALL
        .into_iter()
        .map(|kind| {
            let part = |entry: &Entry| {
                let share = entry.step.sent_share[kind as usize] + entry.step.wrote_share[kind as usize];
                let tokens = entry.step.sent[kind as usize] + entry.step.wrote[kind as usize];
                if basis == Basis::Unknown { tokens } else { share * entry.cost }
            };
            let peak = entries.iter().max_by(|a, b| part(a).total_cmp(&part(b))).filter(|entry| part(entry) > 0.0);
            Purpose {
                kind,
                wrote: sum(kind, |step| &step.wrote_share, |entry| entry.cost),
                sent: sum(kind, |step| &step.sent_share, |entry| entry.cost),
                wrote_tokens: sum(kind, |step| &step.wrote, billed),
                sent_tokens: sum(kind, |step| &step.sent, billed),
                peak: peak.map(|entry| Moment { cost: part(entry), ..entry.moment() }),
            }
        })
        .filter(|purpose| purpose.tokens() >= 1.0)
        .collect();
    purposes.sort_by(|a, b| b.cost().total_cmp(&a.cost()).then(b.tokens().total_cmp(&a.tokens())));
    purposes
}

/// Steps without a reported total have no place in a sum of tokens.
fn billed(entry: &Entry) -> f64 {
    if entry.step.tokens.is_some() { 1.0 } else { 0.0 }
}

fn dearest(entries: &[Entry]) -> Vec<Moment> {
    let mut steps: Vec<Moment> = entries.iter().map(Entry::moment).filter(|step| step.cost > 0.0).collect();
    steps.sort_by(|a, b| b.cost.total_cmp(&a.cost));
    steps.truncate(5);
    steps
}

fn savings(entries: &[Entry], models: &[ModelInfo]) -> Option<Savings> {
    let mut savings = Savings::default();
    let (mut sent, mut read) = (0.0, 0.0);
    for entry in entries {
        let Some(tokens) = entry.step.tokens.filter(|tokens| prompt(tokens) > 0.0) else { continue };
        sent += prompt(&tokens);
        read += tokens.cache.read;
        let rates = price(models, &entry.step.model).filter(|rates| rates.input > 0.0 && rates.cache.read > 0.0);
        let Some(rates) = rates else {
            savings.unpriced += 1;
            continue;
        };
        let write = if rates.cache.write > 0.0 { rates.cache.write } else { rates.input };
        savings.full += prompt(&tokens) * rates.input / 1_000_000.0;
        savings.paid +=
            (tokens.input * rates.input + tokens.cache.read * rates.cache.read + tokens.cache.write * write)
                / 1_000_000.0;
    }
    savings.hits = if sent > 0.0 { read / sent } else { 0.0 };
    (savings.full > 0.0).then_some(savings)
}

/// Dollars `entry` had cost by `at`, with its price spread evenly over the time it took.
fn spent(entry: &Entry, at: Millis) -> f64 {
    let Some(end) = entry.step.end else { return 0.0 };
    let took = (end - entry.step.at).max(1.0);
    entry.cost * ((at - entry.step.at) / took).clamp(0.0, 1.0)
}

fn curve(case: &Case, entries: &[Entry], moment: Millis) -> Curve {
    let running = entries.iter().any(|entry| is_open(entry, moment));
    let end = |to: Millis| if running { moment } else { to.min(moment) };
    let Some((from, to)) = case.span().map(|(from, to)| (from, end(to))).filter(|(from, to)| to > from) else {
        return Curve::default();
    };
    let at: Vec<Millis> = (0..POINTS).map(|ix| from + (to - from) * ix as f64 / (POINTS - 1) as f64).collect();
    let mut busy: Vec<(usize, f64)> = (0..case.records.len())
        .map(|ix| (ix, entries.iter().filter(|entry| entry.record == ix).map(|entry| entry.cost).sum()))
        .filter(|(_, cost)| *cost > 0.0)
        .collect();
    // The dearest agents get their own band, drawn in the order they started.
    busy.sort_by(|a, b| b.1.total_cmp(&a.1));
    let crowd = busy.split_off(busy.len().min(if busy.len() > BANDS { BANDS - 1 } else { BANDS }));
    busy.sort_by_key(|(ix, _)| *ix);
    let band = |record: Option<usize>, of: &[usize]| {
        let own: Vec<&Entry> = entries.iter().filter(|entry| of.contains(&entry.record)).collect();
        Band { record, spent: at.iter().map(|at| own.iter().map(|entry| spent(entry, *at)).sum()).collect() }
    };
    let mut bands: Vec<Band> = busy.iter().map(|(ix, _)| band(Some(*ix), &[*ix])).collect();
    if !crowd.is_empty() {
        bands.push(band(None, &crowd.iter().map(|(ix, _)| *ix).collect::<Vec<_>>()));
    }
    Curve { at, bands }
}

fn is_open(entry: &Entry, moment: Millis) -> bool {
    entry.step.end.is_none() && moment - entry.step.at < LOST
}

fn pace(entries: &[Entry], moment: Millis) -> Pace {
    let mut spans: Vec<(Millis, Millis)> =
        entries.iter().filter_map(|entry| Some((entry.step.at, entry.step.end?.min(moment)))).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut worked, mut until) = (0.0, f64::MIN);
    for (from, to) in &spans {
        worked += (to - from.max(until)).max(0.0);
        until = until.max(*to);
    }
    let cost: f64 = entries.iter().map(|entry| spent(entry, moment)).sum();
    let open = entries.iter().any(|entry| is_open(entry, moment));
    let idle = !open && moment - until > QUIET;
    let first = spans.first().map_or(moment, |span| span.0);
    let window = (moment - first).clamp(MINUTE, RECENT);
    let lately: f64 = entries.iter().map(|entry| spent(entry, moment) - spent(entry, moment - window)).sum();
    Pace {
        recent: if idle { 0.0 } else { lately * MINUTE / window },
        whole: if worked > 0.0 { cost * MINUTE / worked } else { 0.0 },
        worked,
        idle,
    }
}

fn swaps(entries: &[Entry], models: &[ModelInfo]) -> Vec<Swap> {
    let mut sum = Tokens::default();
    let mut biggest = 0.0_f64;
    for tokens in entries.iter().filter_map(|entry| entry.step.tokens) {
        add(&mut sum, &tokens);
        biggest = biggest.max(prompt(&tokens));
    }
    if sum.total() <= 0.0 {
        return Vec::new();
    }
    let used = |model: &ModelInfo| {
        entries.iter().any(|entry| entry.step.model.id == model.id && entry.step.model.provider == model.provider)
    };
    let mut swaps: Vec<Swap> = models
        .iter()
        .filter(|model| model.enabled || used(model))
        .filter_map(|model| {
            let reference = ModelRef { id: model.id.clone(), provider: model.provider.clone(), variant: None };
            let mut rates = price(std::slice::from_ref(model), &reference)?;
            let no_cache = rates.cache.read <= 0.0 && sum.cache.read > 0.0;
            if no_cache {
                rates.cache.read = rates.input;
            }
            if rates.cache.write <= 0.0 {
                rates.cache.write = rates.input;
            }
            Some(Swap {
                name: if model.name.is_empty() { model.id.clone() } else { model.name.clone() },
                cost: bill(&sum, &rates),
                used: used(model),
                small: model.limit.context > 0.0 && biggest > model.limit.context,
                no_cache,
                model: reference,
            })
        })
        .collect();
    swaps.sort_by(|a, b| a.cost.total_cmp(&b.cost).then_with(|| a.name.cmp(&b.name)));
    swaps
}
