//! Will the agents run out before their usage resets, and what to do about it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::*;
use crate::store::Store;

const SECOND: Millis = 1_000.0;
pub const MINUTE: Millis = 60.0 * SECOND;
pub const HOUR: Millis = 60.0 * MINUTE;
pub const DAY: Millis = 24.0 * HOUR;

/// How far back an agent's pace looks. Long enough for a few steps, short enough to follow a change.
const PACE: Millis = 10.0 * MINUTE;
/// How far back the meter's own movement counts.
const RECENT: Millis = 20.0 * MINUTE;
/// The only provider whose steps the Go meters count.
const GO: &str = "opencode-go";
/// Starting many agents in the same second would hit the provider's rate limit.
pub const STAGGER: Millis = 20.0 * SECOND;

/// One allowance that fills up and starts again at a fixed time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tank {
    Rolling,
    Weekly,
    Monthly,
    /// Dollars and an end time the user typed.
    Own,
}

impl Tank {
    pub const METERS: [Self; 3] = [Self::Rolling, Self::Weekly, Self::Monthly];

    pub fn name(self) -> &'static str {
        match self {
            Self::Rolling => "5-hour limit",
            Self::Weekly => "Weekly limit",
            Self::Monthly => "Monthly limit",
            Self::Own => "Your budget",
        }
    }

    /// The name inside a sentence.
    pub fn called(self) -> &'static str {
        match self {
            Self::Rolling => "the 5-hour limit",
            Self::Weekly => "the weekly limit",
            Self::Monthly => "the monthly limit",
            Self::Own => "your budget",
        }
    }

    pub fn span(self) -> Millis {
        match self {
            Self::Rolling => 5.0 * HOUR,
            Self::Weekly => 7.0 * DAY,
            Self::Monthly => 30.0 * DAY,
            Self::Own => DAY,
        }
    }

    /// What the Go plan holds, as published. The server sends percentages only, so this turns
    /// dollars into percent until the meter itself has moved enough to measure it.
    fn plan(self) -> f64 {
        match self {
            Self::Rolling => 12.0,
            Self::Weekly => 30.0,
            Self::Monthly | Self::Own => 60.0,
        }
    }

    pub fn of(self, limits: &GoLimits) -> Option<&Meter> {
        match self {
            Self::Rolling => Some(&limits.rolling),
            Self::Weekly => Some(&limits.weekly),
            Self::Monthly => Some(&limits.monthly),
            Self::Own => None,
        }
    }
}

/// A finished model step and what it cost.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub session: Id,
    pub started: Millis,
    pub at: Millis,
    pub dollars: f64,
    /// Whether the Go meters count it.
    pub metered: bool,
}

/// What a step cost. Subscriptions report zero, so the tokens are priced from the catalog instead.
fn dollars(store: &Store, step: &Assistant) -> f64 {
    if let Some(cost) = step.cost.filter(|cost| *cost > 0.0) {
        return cost;
    }
    let (Some(tokens), Some(price)) = (step.tokens, store.model(&step.model).and_then(|model| model.cost.first()))
    else {
        return 0.0;
    };
    let output = (tokens.output + tokens.reasoning) * price.output;
    let cache = tokens.cache.read * price.cache.read + tokens.cache.write * price.cache.write;
    (tokens.input * price.input + output + cache) / 1_000_000.0
}

/// Every finished step in the loaded transcripts, oldest first.
pub fn steps(store: &Store) -> Vec<Step> {
    let mut steps: Vec<_> = store
        .transcripts
        .iter()
        .flat_map(|(session, known)| known.messages.iter().map(move |message| (session, message)))
        .filter_map(|(session, message)| {
            let MessageBody::Assistant(step) = &message.body else { return None };
            Some(Step {
                session: session.clone(),
                started: message.time.created,
                at: message.time.completed?,
                dollars: dollars(store, step),
                metered: step.model.provider == GO,
            })
        })
        .collect();
    steps.sort_by(|a, b| a.at.total_cmp(&b.at));
    steps
}

/// A running agent and what it uses.
#[derive(Clone, Debug, PartialEq)]
pub struct Burner {
    pub id: Id,
    pub title: String,
    pub lead: Option<String>,
    pub model: String,
    pub metered: bool,
    /// Dollars per minute over the last ten minutes.
    pub pace: f64,
    pub total: f64,
    pub edits: usize,
    pub checks: usize,
}

const CHECKS: [&str; 9] = ["test", "check", "lint", "tsc", "clippy", "build", "vitest", "jest", "pytest"];

fn passed(tool: &ToolPart) -> bool {
    let ToolState::Completed { input, metadata, .. } = &tool.state else { return false };
    let command = input.get("command").and_then(Value::as_str).unwrap_or_default();
    let words = || command.split(|letter: char| !letter.is_alphanumeric());
    let check = match ToolKind::of(&tool.name) {
        ToolKind::Verify => true,
        ToolKind::Shell => words().any(|word| CHECKS.contains(&word)),
        _ => return false,
    };
    let exit = ["exit", "exitCode"].iter().find_map(|key| metadata.get(key)?.as_f64()).unwrap_or_default();
    let status = metadata.get("status").and_then(Value::as_str).unwrap_or_default();
    check && exit == 0.0 && !matches!(status, "failed" | "errored" | "error")
}

/// The running agents, fastest spender first.
pub fn burners(store: &Store, steps: &[Step], now: Millis) -> Vec<Burner> {
    let mut burners: Vec<_> = store
        .sessions
        .values()
        .filter(|session| session.run.is_live())
        .map(|session| {
            let info = &session.info;
            let recent =
                || steps.iter().filter(|step| step.session == info.id && step.at > now - PACE && step.at <= now);
            let since = recent().map(|step| step.started).fold(now, f64::min).max(now - PACE);
            let minutes = ((now - since) / MINUTE).max(1.0);
            let (mut edits, mut checks) = (0, 0);
            for message in store.transcript(&info.id).iter().flat_map(|known| &known.messages) {
                let MessageBody::Assistant(step) = &message.body else { continue };
                for part in &step.content {
                    let Part::Tool(tool) = part else { continue };
                    let done = matches!(tool.state, ToolState::Completed { .. });
                    edits += usize::from(done && ToolKind::of(&tool.name) == ToolKind::Edit);
                    checks += usize::from(passed(tool));
                }
            }
            let total: f64 = steps.iter().filter(|step| step.session == info.id).map(|step| step.dollars).sum();
            let title = |info: &SessionInfo| info.title.clone().unwrap_or_else(|| "Untitled session".into());
            Burner {
                id: info.id.clone(),
                title: title(info),
                lead: info.parent.as_ref().and_then(|lead| store.session(lead)).map(|lead| title(&lead.info)),
                model: info.model.as_ref().map(|model| model.id.clone()).unwrap_or_default(),
                metered: info.model.as_ref().is_some_and(|model| model.provider == GO),
                pace: recent().map(|step| step.dollars).sum::<f64>() / minutes,
                total: total.max(info.cost),
                edits,
                checks,
            }
        })
        .collect();
    burners.sort_by(|a, b| b.pace.total_cmp(&a.pace).then_with(|| a.id.cmp(&b.id)));
    burners
}

/// The meter as it was read once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub at: Millis,
    pub percent: f64,
    pub resets_at: Millis,
}

/// What the meters read over time, kept between runs of the app.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct History(pub BTreeMap<Tank, Vec<Sample>>);

impl History {
    /// Adds a reading. Points in the middle of a flat stretch are dropped, since a line needs two.
    pub fn record(&mut self, limits: &GoLimits, now: Millis) {
        for tank in Tank::METERS {
            let Some(meter) = tank.of(limits).filter(|meter| meter.resets_at > 0.0) else { continue };
            let known = self.0.entry(tank).or_default();
            known.retain(|sample| sample.at > now - tank.span() && sample.at <= now);
            let next = Sample { at: now, percent: meter.percent, resets_at: meter.resets_at };
            if let [.., before, last] = known.as_mut_slice()
                && before.percent == next.percent
                && last.percent == next.percent
            {
                *last = next;
                continue;
            }
            known.push(next);
        }
    }

    /// Readings since the last reset. A reset shows as a meter that went down.
    pub fn current(&self, tank: Tank) -> &[Sample] {
        let Some(known) = self.0.get(&tank) else { return &[] };
        let start = known.windows(2).rposition(|pair| pair[1].percent < pair[0].percent - 0.5).map_or(0, |ix| ix + 1);
        &known[start..]
    }
}

/// How fast a meter fills, in percent per minute.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rate {
    pub low: f64,
    pub likely: f64,
    pub high: f64,
}

impl Rate {
    fn scaled(self, by: f64) -> Self {
        Self { low: self.low * by, likely: self.likely * by, high: self.high * by }
    }
}

/// Percent of the meter one dollar takes: measured from its own movement when it moved, else the plan's.
fn per_dollar(tank: Tank, samples: &[Sample], steps: &[Step]) -> f64 {
    let plan = 100.0 / tank.plan();
    let (Some(first), Some(last)) = (samples.first(), samples.last()) else { return plan };
    let spent: f64 = steps
        .iter()
        .filter(|step| step.metered && step.at > first.at && step.at <= last.at)
        .map(|step| step.dollars)
        .sum();
    let moved = last.percent - first.percent;
    // Percentages may arrive rounded, so a small move says little.
    if moved < 2.0 || spent <= 0.0 {
        return plan;
    }
    // Steps of sessions that are not loaded are missing here, which would overstate a dollar.
    (moved / spent).clamp(plan / 4.0, plan * 4.0)
}

/// Blends how the meter moved with what the running agents spend. `off` holds agents ruled out in a what-if.
pub fn rate(
    tank: Tank,
    samples: &[Sample],
    steps: &[Step],
    burners: &[Burner],
    off: &BTreeSet<Id>,
    now: Millis,
) -> Rate {
    let counted = |burner: &&Burner| burner.metered;
    let all: f64 = burners.iter().filter(counted).map(|burner| burner.pace).sum();
    let kept: f64 =
        burners.iter().filter(counted).filter(|burner| !off.contains(&burner.id)).map(|burner| burner.pace).sum();
    let agents = all * per_dollar(tank, samples, steps);
    let recent: Vec<_> = samples.iter().filter(|sample| sample.at >= now - RECENT).collect();
    let measured = match (recent.first(), recent.last()) {
        (Some(first), Some(last)) if now - first.at >= 3.0 * MINUTE => {
            Some(((last.percent - first.percent).max(0.0) * MINUTE / (now - first.at), (now - first.at) / RECENT))
        }
        _ => None,
    };
    // With nothing running here, a meter that still moves is used from somewhere else.
    let Some((measured, evidence)) = measured else {
        return around(agents, 0.35).scaled(if all > 0.0 { kept / all } else { 1.0 });
    };
    if all <= 0.0 {
        return around(measured, 0.35);
    }
    let weight = evidence.clamp(0.0, 1.0) * 0.7;
    let likely = measured * weight + agents * (1.0 - weight);
    let near = around(likely, 0.35 - 0.2 * evidence.clamp(0.0, 1.0));
    // When the two disagree, neither is certain.
    let gap = (measured - agents).abs() * 0.25;
    let rate = Rate { low: (near.low - gap).max(0.0), likely, high: near.high + gap };
    rate.scaled(kept / all)
}

fn around(likely: f64, spread: f64) -> Rate {
    Rate { low: likely * (1.0 - spread), likely, high: likely * (1.0 + spread) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    /// Full already.
    Empty,
    /// The reset time has passed and no newer reading is in.
    Due,
    /// Nothing uses it.
    Still,
    /// Full before the reset, between `early` and `late`.
    RunsOut { early: Millis, likely: Millis, late: Millis },
    /// Too close to call.
    Tight,
    /// Lasts longer than a day of this pace, which is as far as a pace says anything.
    Lasts,
    /// This much is left over, with room for so many more agents like the running ones.
    Spare { unused: f64, room: usize },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Forecast {
    pub tank: Tank,
    pub percent: f64,
    pub resets_at: Millis,
    pub rate: Rate,
    pub verdict: Verdict,
}

impl Forecast {
    /// Percent used at a later moment for one of the three paces, up to full.
    pub fn at(&self, now: Millis, then: Millis, pace: f64) -> f64 {
        (self.percent + pace * ((then - now).max(0.0) / MINUTE)).clamp(0.0, 100.0)
    }

    pub fn alarming(&self) -> bool {
        matches!(self.verdict, Verdict::Empty | Verdict::RunsOut { .. })
    }

    /// Lower is more urgent.
    fn order(&self) -> (u8, Millis) {
        match self.verdict {
            Verdict::Empty => (0, self.resets_at),
            Verdict::RunsOut { likely, .. } => (1, likely),
            Verdict::Tight => (2, self.resets_at),
            Verdict::Spare { .. } => (3, self.resets_at),
            Verdict::Due => (4, self.resets_at),
            Verdict::Lasts => (5, self.resets_at),
            Verdict::Still => (6, self.resets_at),
        }
    }
}

/// `agents` is how many running agents use this meter.
pub fn forecast(tank: Tank, meter: &Meter, rate: Rate, agents: usize, now: Millis) -> Forecast {
    let percent = meter.percent.clamp(0.0, 100.0);
    let left = 100.0 - percent;
    let minutes = (meter.resets_at - now) / MINUTE;
    let full = |pace: f64| if pace > 0.0 { now + left / pace * MINUTE } else { f64::INFINITY };
    let likely = full(rate.likely);
    let verdict = if minutes <= 0.0 {
        Verdict::Due
    } else if meter.limited || left <= 0.0 {
        Verdict::Empty
    } else if rate.likely <= 0.0 {
        Verdict::Still
    } else if likely > now + DAY && meter.resets_at > now + DAY {
        Verdict::Lasts
    } else if likely < meter.resets_at {
        // A little over is within the error of the estimate.
        if full(rate.low) > meter.resets_at && percent + rate.likely * minutes < 108.0 {
            Verdict::Tight
        } else {
            Verdict::RunsOut { early: full(rate.high), likely, late: full(rate.low) }
        }
    } else {
        let unused = left - rate.likely * minutes;
        if percent + rate.high * minutes > 100.0 && unused < 8.0 {
            Verdict::Tight
        } else {
            let each = rate.likely * minutes / agents.max(1) as f64;
            Verdict::Spare { unused, room: if each > 0.0 { (unused / each).floor().min(99.0) as usize } else { 0 } }
        }
    };
    Forecast { tank, percent, resets_at: meter.resets_at, rate, verdict }
}

/// The meter to talk about first.
pub fn worst(forecasts: &[Forecast]) -> Option<&Forecast> {
    forecasts.iter().min_by(|a, b| {
        let (a, b) = (a.order(), b.order());
        a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1))
    })
}

/// The fewest agents to stop so the meter lasts until its reset. None when it lasts anyway or nothing helps.
pub fn relief<'a>(
    forecast: &Forecast,
    burners: &'a [Burner],
    off: &BTreeSet<Id>,
    now: Millis,
) -> Option<Vec<&'a Burner>> {
    let Verdict::RunsOut { .. } = forecast.verdict else { return None };
    let on: Vec<_> = burners
        .iter()
        .filter(|burner| burner.pace > 0.0 && !off.contains(&burner.id))
        .filter(|burner| burner.metered || forecast.tank == Tank::Own)
        .collect();
    let all: f64 = on.iter().map(|burner| burner.pace).sum();
    let budget = (100.0 - forecast.percent) / ((forecast.resets_at - now) / MINUTE);
    let mut kept = all;
    for (ix, burner) in on.iter().enumerate() {
        kept -= burner.pace;
        if ix + 1 < on.len() && forecast.rate.likely * kept / all <= budget {
            return Some(on[..=ix].to_vec());
        }
    }
    None
}

/// Past use of a meter: the estimate from step costs first, then what was read. The time is where readings start.
pub fn past(
    tank: Tank,
    meter: &Meter,
    samples: &[Sample],
    steps: &[Step],
    now: Millis,
) -> (Vec<(Millis, f64)>, Millis) {
    let start = (meter.resets_at - tank.span()).min(now);
    let first = samples.first().map_or((now, meter.percent), |sample| (sample.at, sample.percent));
    let worth = per_dollar(tank, samples, steps);
    let mut level = first.1;
    let mut line = vec![first];
    for step in steps.iter().rev().filter(|step| step.metered && step.at > start && step.at <= first.0) {
        line.push((step.at, level));
        level = (level - step.dollars * worth).max(0.0);
        line.push((step.at, level));
    }
    line.push((line.last().map_or(first.0, |point| point.0).min(first.0), level));
    line.reverse();
    line.extend(samples.iter().skip(1).map(|sample| (sample.at, sample.percent)));
    if samples.last().is_none_or(|sample| sample.at < now) {
        line.push((now, meter.percent));
    }
    (line, first.0)
}

/// What every known session had cost at a moment, so spending can be counted from there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mark {
    pub at: Millis,
    costs: BTreeMap<Id, f64>,
}

impl Mark {
    pub fn new(store: &Store, now: Millis) -> Self {
        let sessions = store.sessions.values();
        Self { at: now, costs: sessions.map(|session| (session.info.id.clone(), session.info.cost)).collect() }
    }

    /// Dollars since then. A session listed later but older than the mark does not count.
    fn spent<'a>(&self, sessions: impl Iterator<Item = &'a SessionInfo>) -> f64 {
        sessions
            .filter_map(|info| match self.costs.get(&info.id) {
                Some(before) => Some((info.cost - before).max(0.0)),
                None if info.time.created >= self.at => Some(info.cost),
                None => None,
            })
            .sum()
    }
}

/// Dollars the user wants to spend by a time, for providers that report no limits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Budget {
    pub dollars: f64,
    pub until: Millis,
    pub mark: Mark,
}

impl Budget {
    pub fn spent(&self, store: &Store) -> f64 {
        self.mark.spent(store.sessions.values().map(|session| &session.info))
    }

    pub fn meter(&self, store: &Store) -> Meter {
        Meter { percent: 100.0 * self.spent(store) / self.dollars, limited: false, resets_at: self.until }
    }

    /// Every provider counts here, and a dollar is a dollar.
    pub fn rate(&self, burners: &[Burner], off: &BTreeSet<Id>) -> Rate {
        let pace: f64 = burners.iter().filter(|burner| !off.contains(&burner.id)).map(|burner| burner.pace).sum();
        around(100.0 * pace / self.dollars, 0.3)
    }

    pub fn past(&self, store: &Store, steps: &[Step], now: Millis) -> Vec<(Millis, f64)> {
        let mut level = 100.0 * self.spent(store) / self.dollars;
        let mut line = vec![(now, level)];
        for step in steps.iter().rev().take_while(|step| step.at > self.mark.at) {
            line.push((step.at, level));
            level = (level - 100.0 * step.dollars / self.dollars).max(0.0);
            line.push((step.at, level));
        }
        line.push((self.mark.at, 0.0));
        line.reverse();
        line
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    #[default]
    Dollars,
    Minutes,
    Steps,
}

impl Unit {
    pub const ALL: [(Self, &'static str); 3] =
        [(Self::Dollars, "dollars"), (Self::Minutes, "minutes"), (Self::Steps, "steps")];

    pub fn say(self, amount: f64) -> String {
        match self {
            Self::Dollars => format!("${:.2}", amount.max(0.0)),
            Self::Minutes => plural(amount.max(0.0).round() as usize, "minute"),
            Self::Steps => plural(amount.max(0.0).round() as usize, "step"),
        }
    }
}

pub fn plural(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

/// How much more a session and its subagents may use, counted from when it was set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Leash {
    pub unit: Unit,
    pub limit: f64,
    pub stops: bool,
    pub mark: Mark,
    /// Set once the app stopped the session, so it does so only once.
    #[serde(default)]
    pub stopped: bool,
}

/// A session and everything it started, itself first.
pub fn family(store: &Store, id: &Id) -> Vec<Id> {
    let mut family = vec![id.clone()];
    let mut ix = 0;
    while ix < family.len() {
        for child in store.children(&family[ix]) {
            if !family.contains(&child.info.id) {
                family.push(child.info.id.clone());
            }
        }
        ix += 1;
    }
    family
}

impl Leash {
    pub fn used(&self, store: &Store, steps: &[Step], id: &Id, now: Millis) -> f64 {
        let family = family(store, id);
        let infos = || family.iter().filter_map(|id| store.session(id));
        match self.unit {
            Unit::Dollars => self.mark.spent(infos().map(|session| &session.info)),
            Unit::Steps => {
                steps.iter().filter(|step| step.at > self.mark.at && family.contains(&step.session)).count() as f64
            }
            Unit::Minutes => {
                let live = infos().any(|session| session.run.is_live());
                let end = infos().filter_map(|session| session.info.time.idle).fold(self.mark.at, f64::max);
                (if live { now } else { end } - self.mark.at).max(0.0) / MINUTE
            }
        }
    }

    pub fn left(&self, used: f64) -> f64 {
        (self.limit - used).max(0.0)
    }
}

/// What to say to an agent near the end of its budget.
pub fn landing(unit: Unit, left: f64) -> String {
    let left = if unit == Unit::Dollars { Unit::Dollars.say(left) } else { unit.say(left.max(1.0)) };
    format!("You have about {left} left. Finish the current step, make it compile and sum up what is left.")
}

pub const SPENT: &str = "Your budget is used up. Stop here, leave the code compiling and sum up what is left.";

/// A prompt that waits for a meter to start again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Parked {
    pub id: u64,
    pub text: String,
    pub directory: String,
    pub model: Option<ModelRef>,
    pub tank: Tank,
    pub after: Millis,
    /// The last reading before the reset, to tell whether the meter really dropped.
    pub percent: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Launch {
    Wait,
    /// The time has come, but the last reading is older than the reset.
    Read,
    /// The meter did not go down.
    Held(f64),
    /// Another one started just now.
    Queue,
    Go,
}

/// `reading` is the latest meter with the time it was read, `last` the time of the previous start.
pub fn launch(parked: &Parked, reading: Option<(&Meter, Millis)>, last: Option<Millis>, now: Millis) -> Launch {
    if now < parked.after {
        return Launch::Wait;
    }
    if parked.tank != Tank::Own {
        let Some((meter, _)) = reading.filter(|(_, read)| *read > parked.after) else { return Launch::Read };
        let moved_on = meter.resets_at > parked.after + MINUTE;
        let dropped = meter.percent < parked.percent || meter.percent < 5.0;
        if meter.limited || !moved_on || !dropped {
            return Launch::Held(meter.percent);
        }
    }
    if last.is_some_and(|last| now - last < STAGGER) { Launch::Queue } else { Launch::Go }
}

/// "15:00", "3pm" or "3:30 PM" as minutes after midnight.
pub fn time_of_day(text: &str) -> Option<u32> {
    let text = text.trim().to_ascii_lowercase().replace('.', "");
    let (digits, shift) = match (text.strip_suffix("pm"), text.strip_suffix("am")) {
        (Some(rest), _) => (rest.trim(), Some(12)),
        (_, Some(rest)) => (rest.trim(), Some(0)),
        _ => (text.as_str(), None),
    };
    let (hour, minute) = digits.split_once(':').unwrap_or((digits, "0"));
    let (hour, minute): (u32, u32) = (hour.parse().ok()?, minute.parse().ok()?);
    let hour = match shift {
        Some(shift) if (1..=12).contains(&hour) => hour % 12 + shift,
        Some(_) => return None,
        None => hour,
    };
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

/// The next time the local clock shows `minutes` after midnight. `offset` is local time minus UTC.
pub fn next_at(minutes: u32, now: Millis, offset: Millis) -> Millis {
    let midnight = ((now + offset) / DAY).floor() * DAY - offset;
    let at = midnight + f64::from(minutes) * MINUTE;
    if at > now { at } else { at + DAY }
}

/// "3:00 PM", with the weekday when it is another day.
pub fn clock(at: Millis, now: Millis, offset: Millis) -> String {
    let (local, today) = (at + offset, ((now + offset) / DAY).floor());
    let minutes = (local.rem_euclid(DAY) / MINUTE).floor() as u32;
    let (hour, half) = (minutes / 60, if minutes < 12 * 60 { "AM" } else { "PM" });
    let time = format!("{}:{:02} {half}", (hour + 11) % 12 + 1, minutes % 60);
    let day = (local / DAY).floor();
    if day == today {
        return time;
    }
    // The first of January 1970 was a Thursday.
    let weekday = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][day.rem_euclid(7.0) as usize];
    if day - today < 7.0 { format!("{weekday} {time}") } else { format!("{} days from now", day - today) }
}

/// "1h 40m", or "3 days" for long stretches.
pub fn stretch(length: Millis) -> String {
    let minutes = (length.max(0.0) / MINUTE).round() as usize;
    match minutes {
        0..60 => plural(minutes, "minute"),
        60..2_880 => format!("{}h {:02}m", minutes / 60, minutes % 60),
        _ => plural(minutes / 1_440, "day"),
    }
}

/// One sentence on how it will go, and one on what to do about it. `idle` when no agent runs.
pub fn verdict(
    forecast: &Forecast,
    burners: &[Burner],
    off: &BTreeSet<Id>,
    now: Millis,
    offset: Millis,
) -> (String, Option<String>) {
    let name = forecast.tank.called();
    let reset = clock(forecast.resets_at, now, offset);
    let own = forecast.tank == Tank::Own;
    let resets = if own { "ends" } else { "resets" };
    match forecast.verdict {
        Verdict::Empty if own => {
            ("Your budget is used up.".into(), Some("Stop the agents or set a new budget.".into()))
        }
        Verdict::Empty => (
            format!("Out of fuel until {reset}. {} is full.", capital(name)),
            Some("Park a prompt below and it starts after the reset.".into()),
        ),
        Verdict::Due if own => {
            (format!("Your budget ended at {reset}."), Some("Set a new one to keep counting.".into()))
        }
        Verdict::Due => (format!("{} should have reset at {reset}. Reading it again.", capital(name)), None),
        Verdict::Still => {
            let left = 100.0 - forecast.percent;
            (format!("Nothing is burning. {left:.0}% of {name} is left until {reset}."), None)
        }
        Verdict::RunsOut { likely, .. } => {
            let short = stretch(forecast.resets_at - likely);
            let head =
                format!("Your agents use up {name} around {}, {short} before it {resets}.", clock(likely, now, offset));
            let advice = match relief(forecast, burners, off, now) {
                Some(stop) if stop.len() <= 2 => {
                    let names: Vec<_> = stop.iter().map(|burner| format!("\"{}\"", burner.title)).collect();
                    format!("Without {} it lasts until {reset}.", names.join(" and "))
                }
                Some(stop) => {
                    let on = burners
                        .iter()
                        .filter(|burner| burner.metered || own)
                        .filter(|burner| !off.contains(&burner.id));
                    format!("It lasts until {reset} if the {} fastest of {} agents stop.", stop.len(), on.count())
                }
                None => format!("Even one agent at this pace is too much to last until {reset}."),
            };
            (head, Some(advice))
        }
        Verdict::Tight => (
            format!("{} just about lasts until {reset}. Too close to call.", capital(name)),
            Some("Do not start more agents before then.".into()),
        ),
        Verdict::Lasts => (format!("{} lasts more than a day at this pace.", capital(name)), None),
        Verdict::Spare { unused, room } => (
            format!("At this pace you will leave {unused:.0}% unused when {name} {resets} at {reset}."),
            (room > 0).then(|| format!("Room for about {} like these.", plural(room, "more agent"))),
        ),
    }
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::busy;

    const NOW: Millis = 1_767_225_600_000.0;

    fn played(seconds: f64) -> Store {
        let seed = busy::seed(NOW);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (session, messages) in seed.messages {
            store.set_messages(&session, messages, None);
        }
        store.models = seed.models;
        store.limits = Some(seed.limits);
        let mut at = 0;
        for beat in busy::script(NOW) {
            at += beat.after;
            if at as f64 > seconds * SECOND {
                break;
            }
            store.apply(&beat.event);
        }
        store
    }

    fn meter(percent: f64, hours: f64) -> Meter {
        Meter { percent, limited: false, resets_at: NOW + hours * HOUR }
    }

    fn agent(id: &str, pace: f64) -> Burner {
        Burner {
            id: id.into(),
            title: id.to_owned(),
            lead: None,
            model: "m".into(),
            metered: true,
            pace,
            total: pace,
            edits: 0,
            checks: 0,
        }
    }

    fn steady(rate: f64) -> Rate {
        around(rate, 0.2)
    }

    #[test]
    fn running_agents_are_ranked_by_what_they_spend() {
        let store = played(40.0);
        let steps = steps(&store);
        let burners = burners(&store, &steps, NOW + 40.0 * SECOND);
        assert!(burners.len() >= 6, "{burners:#?}");
        assert!(burners.windows(2).all(|pair| pair[0].pace >= pair[1].pace));
        assert!(burners[0].pace > 0.0 && burners[0].pace < 5.0, "{:?}", burners[0]);
        assert!(burners.iter().any(|burner| burner.metered) && burners.iter().any(|burner| !burner.metered));
        assert!(burners.iter().any(|burner| burner.edits > 0));
        for burner in &burners {
            let cost = store.session(&burner.id).unwrap().info.cost;
            assert!((burner.total - cost).abs() < 0.001, "{} {cost}", burner.total);
        }
    }

    #[test]
    fn the_demo_gets_a_forecast_from_costs_alone() {
        let store = played(40.0);
        let now = NOW + 40.0 * SECOND;
        let steps = steps(&store);
        let burners = burners(&store, &steps, now);
        let limits = store.limits.clone().unwrap().go.unwrap();
        let rate = rate(Tank::Rolling, &[], &steps, &burners, &BTreeSet::new(), now);
        assert!(rate.low > 0.0 && rate.low < rate.likely && rate.likely < rate.high);
        let all: BTreeSet<_> = burners.iter().map(|burner| burner.id.clone()).collect();
        assert_eq!(super::rate(Tank::Rolling, &[], &steps, &burners, &all, now).likely, 0.0);
        let forecast = forecast(Tank::Rolling, &limits.rolling, rate, burners.len(), now);
        assert!(!matches!(forecast.verdict, Verdict::Still | Verdict::Due), "{forecast:?}");
        let (line, since) = past(Tank::Rolling, &limits.rolling, &[], &steps, now);
        assert_eq!(since, now);
        assert!(line.windows(2).all(|pair| pair[0].0 <= pair[1].0 && pair[0].1 <= pair[1].1), "{line:?}");
        assert_eq!(line.last().unwrap().1, 38.0);
    }

    #[test]
    fn steps_without_a_cost_are_priced_from_the_catalog() {
        let store = played(0.0);
        let model = &store.models[0];
        let reference = ModelRef { id: model.id.clone(), provider: model.provider.clone(), variant: None };
        let tokens = Tokens { output: 1_000_000.0, ..Default::default() };
        let step = Assistant { model: reference, tokens: Some(tokens), cost: Some(0.0), ..Default::default() };
        assert_eq!(dollars(&store, &step), model.cost[0].output);
    }

    #[test]
    fn a_reset_starts_a_new_run_of_readings() {
        let mut history = History::default();
        for (minute, percent) in [(0.0, 90.0), (1.0, 95.0), (2.0, 1.0), (3.0, 4.0), (4.0, 4.0), (5.0, 4.0)] {
            let limits = GoLimits { rolling: meter(percent, 1.0), ..Default::default() };
            history.record(&limits, NOW + minute * MINUTE);
        }
        let current: Vec<_> = history.current(Tank::Rolling).iter().map(|sample| sample.percent).collect();
        assert_eq!(current, [1.0, 4.0, 4.0]);
        assert_eq!(history.current(Tank::Rolling)[2].at, NOW + 5.0 * MINUTE);
        assert!(history.current(Tank::Weekly).is_empty());
    }

    #[test]
    fn readings_pull_the_pace_towards_what_the_meter_did() {
        let samples: Vec<_> = (0..=20)
            .map(|minute| Sample {
                at: NOW - (20.0 - f64::from(minute)) * MINUTE,
                percent: 10.0 + f64::from(minute),
                resets_at: NOW + HOUR,
            })
            .collect();
        let burners = [agent("a", 0.24)];
        let alone = rate(Tank::Rolling, &[], &[], &burners, &BTreeSet::new(), NOW);
        let read = rate(Tank::Rolling, &samples, &[], &burners, &BTreeSet::new(), NOW);
        assert!((alone.likely - 2.0).abs() < 1e-9);
        assert!((read.likely - 1.3).abs() < 1e-9, "{read:?}");
        assert!(read.low < 1.3 && read.high > 1.3);
        // Somebody else's use still shows when nothing runs here.
        assert!((rate(Tank::Rolling, &samples, &[], &[], &BTreeSet::new(), NOW).likely - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_dollar_is_measured_once_the_meter_moved() {
        let step = |minute: f64, dollars| Step {
            session: "a".into(),
            started: NOW + (minute - 1.0) * MINUTE,
            at: NOW + minute * MINUTE,
            dollars,
            metered: true,
        };
        let sample = |minute: f64, percent| Sample { at: NOW + minute * MINUTE, percent, resets_at: NOW + HOUR };
        let steps = [step(1.0, 0.5), step(2.0, 0.5)];
        assert_eq!(per_dollar(Tank::Rolling, &[sample(0.0, 10.0), sample(3.0, 15.0)], &steps), 5.0);
        assert_eq!(per_dollar(Tank::Rolling, &[sample(0.0, 10.0), sample(3.0, 11.0)], &steps), 100.0 / 12.0);
    }

    #[test]
    fn verdicts_cover_both_ends() {
        let cases = |percent, hours, rate, agents| {
            forecast(Tank::Rolling, &meter(percent, hours), steady(rate), agents, NOW).verdict
        };
        assert_eq!(cases(38.0, 2.0, 0.0, 0), Verdict::Still);
        assert_eq!(cases(100.0, 2.0, 1.0, 1), Verdict::Empty);
        assert_eq!(cases(50.0, -0.1, 1.0, 1), Verdict::Due);
        assert_eq!(cases(40.0, 1.0, 1.0, 2), Verdict::Tight);
        assert!(matches!(cases(38.0, 1.0, 0.4, 2), Verdict::Spare { unused, room: 3 } if (unused - 38.0).abs() < 1e-9));
        let Verdict::RunsOut { early, likely, late } = cases(40.0, 4.0, 1.0, 2) else { panic!("should run out") };
        assert!(early < likely && likely < late && (likely - NOW - HOUR).abs() < 1.0);
        let long = forecast(Tank::Monthly, &meter(20.0, 400.0), steady(0.01), 1, NOW);
        assert_eq!(long.verdict, Verdict::Lasts);
    }

    #[test]
    fn the_nearest_trouble_comes_first_and_says_who_to_stop() {
        let agents = [agent("Big", 0.6), agent("Mid", 0.3), agent("Small", 0.1)];
        let off = BTreeSet::new();
        let rolling = forecast(Tank::Rolling, &meter(40.0, 2.0), steady(1.0), 3, NOW);
        let weekly = forecast(Tank::Weekly, &meter(10.0, 5.0), steady(0.1), 3, NOW);
        assert_eq!(worst(&[weekly, rolling]).unwrap().tank, Tank::Rolling);
        assert_eq!(relief(&rolling, &agents, &off, NOW).unwrap().len(), 1);
        let (head, advice) = verdict(&rolling, &agents, &off, NOW, 0.0);
        assert_eq!(head, "Your agents use up the 5-hour limit around 1:00 AM, 1h 00m before it resets.");
        assert_eq!(advice.unwrap(), "Without \"Big\" it lasts until 2:00 AM.");
        let spare = forecast(Tank::Rolling, &meter(38.0, 1.0), steady(0.4), 2, NOW);
        let (head, advice) = verdict(&spare, &agents, &off, NOW, 0.0);
        assert_eq!(head, "At this pace you will leave 38% unused when the 5-hour limit resets at 1:00 AM.");
        assert_eq!(advice.unwrap(), "Room for about 3 more agents like these.");
    }

    #[test]
    fn a_leash_counts_subagents_from_when_it_was_set() {
        let mut store = played(0.0);
        let id = Id::from(busy::REFRESH);
        let mark = Mark::new(&store, NOW);
        let leash = |unit| Leash { unit, limit: 1.0, stops: false, mark: mark.clone(), stopped: false };
        assert_eq!(leash(Unit::Dollars).used(&store, &steps(&store), &id, NOW), 0.0);
        for beat in busy::script(NOW) {
            store.apply(&beat.event);
        }
        let now = NOW + 100.0 * SECOND;
        let all = steps(&store);
        let family = family(&store, &id);
        assert!(family.contains(&Id::from(busy::REFRESH_SERVER)));
        let spent: f64 =
            all.iter().filter(|step| step.at > NOW && family.contains(&step.session)).map(|step| step.dollars).sum();
        let used = leash(Unit::Dollars).used(&store, &all, &id, now);
        assert!(used > 0.0 && (used - spent).abs() < 0.001, "{used} {spent}");
        assert!(leash(Unit::Steps).used(&store, &all, &id, now) >= 2.0);
        assert!(leash(Unit::Minutes).used(&store, &all, &id, now) > 1.0);
        assert_eq!(
            landing(Unit::Dollars, 0.2),
            "You have about $0.20 left. Finish the current step, make it compile and sum up what is left."
        );
    }

    #[test]
    fn a_typed_budget_works_without_limits() {
        let store = played(100.0);
        let steps = steps(&store);
        let now = NOW + 100.0 * SECOND;
        let budget = Budget { dollars: 5.0, until: NOW + HOUR, mark: Mark { at: NOW - HOUR, ..Default::default() } };
        assert!(budget.spent(&store) > 0.0);
        let line = budget.past(&store, &steps, now);
        assert_eq!(line[0], (NOW - HOUR, 0.0));
        assert!(line.windows(2).all(|pair| pair[0].0 <= pair[1].0));
        let burners = burners(&store, &steps, now);
        assert!(budget.rate(&burners, &BTreeSet::new()).likely > 0.0);
    }

    #[test]
    fn parked_prompts_start_only_after_a_real_reset_and_one_by_one() {
        let parked = Parked {
            id: 1,
            text: "Go on".into(),
            directory: "/work".into(),
            model: None,
            tank: Tank::Rolling,
            after: NOW,
            percent: 96.0,
        };
        let same = Meter { percent: 96.0, limited: false, resets_at: NOW };
        let fresh = meter(2.0, 5.0);
        let later = NOW + MINUTE;
        assert_eq!(launch(&parked, None, None, NOW - 1.0), Launch::Wait);
        assert_eq!(launch(&parked, Some((&fresh, NOW - 1.0)), None, later), Launch::Read);
        assert_eq!(launch(&parked, Some((&same, later)), None, later), Launch::Held(96.0));
        let limited = Meter { limited: true, ..fresh.clone() };
        assert_eq!(launch(&parked, Some((&limited, later)), None, later), Launch::Held(2.0));
        assert_eq!(launch(&parked, Some((&fresh, later)), None, later), Launch::Go);
        assert_eq!(launch(&parked, Some((&fresh, later)), Some(later - 5.0 * SECOND), later), Launch::Queue);
        assert_eq!(launch(&parked, Some((&fresh, later)), Some(later - STAGGER), later), Launch::Go);
        let own = Parked { tank: Tank::Own, ..parked };
        assert_eq!(launch(&own, None, None, later), Launch::Go);
    }

    #[test]
    fn times_read_and_print_like_people_write_them() {
        assert_eq!(time_of_day("15:00"), Some(900));
        assert_eq!(time_of_day("3pm"), Some(900));
        assert_eq!(time_of_day("3:30 p.m."), Some(930));
        assert_eq!(time_of_day("12am"), Some(0));
        assert_eq!(time_of_day("25"), None);
        assert_eq!(time_of_day("13pm"), None);
        let offset = -5.0 * HOUR;
        let at = next_at(900, NOW, offset);
        assert_eq!(clock(at, NOW, offset), "Thu 3:00 PM");
        assert!(at > NOW && at <= NOW + DAY);
        assert_eq!(clock(NOW + 3.0 * DAY, NOW, 0.0), "Sun 12:00 AM");
        assert_eq!(stretch(100.0 * MINUTE), "1h 40m");
        assert_eq!(stretch(3.2 * DAY), "3 days");
    }

    #[test]
    fn what_the_app_remembers_survives_a_restart() {
        let mut history = History::default();
        history.record(&GoLimits { rolling: meter(5.0, 1.0), ..Default::default() }, NOW);
        let text = serde_json::to_string(&history).unwrap();
        assert_eq!(serde_json::from_str::<History>(&text).unwrap(), history);
        let mark = Mark::new(&played(0.0), NOW);
        assert_eq!(serde_json::from_str::<Mark>(&serde_json::to_string(&mark).unwrap()).unwrap(), mark);
    }
}
