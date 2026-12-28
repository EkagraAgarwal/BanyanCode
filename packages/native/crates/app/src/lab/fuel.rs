//! Fuel gauge: how long the usage limits last at this pace, budgets per session, and prompts that wait for a reset.

mod clock;
mod parts;
mod tank;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::{Duration, Instant};

use banyan_client::lab::fuel::{self as logic, *};
use banyan_client::{Change, GoLimits, Id, Meter, Millis, ModelRef};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Subscription, Task, WeakEntity, Window};
use serde::{Deserialize, Serialize};

use super::{Badge, Feature, Lab, Nudge, Running, Tone};
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use tank::Glass;

const ID: &str = "fuel";
/// How often the meter is read again while something uses it.
const READ_EVERY: Millis = MINUTE;
const TICK: Duration = Duration::from_secs(5);
/// A start that did not come back in this time has failed, and the user decides what is next.
const START_WITHIN: Millis = 45_000.0;
/// Opened later than this after a reset, the app asks before it starts what was parked.
const LATE: Millis = 10.0 * MINUTE;

pub const FEATURE: Feature = Feature {
    id: ID,
    name: "Fuel gauge",
    about: "See if your agents run out before the usage limit resets. Set budgets and park prompts for the reset.",
    icon: "fuel",
    key: "alt-f",
    start,
};

fn start(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut App) -> Running {
    let view = cx.new(|cx| Fuel::new(state, lab, window, cx));
    let ready = view.downgrade();
    // The lab is still being updated here, so the first look waits until it is done.
    cx.defer(move |cx| {
        ready.update(cx, Fuel::begin).ok();
    });
    Running::new(view, |view, _| view.badge())
}

/// What outlives the app.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Memory {
    history: History,
    leashes: BTreeMap<Id, Leash>,
    parked: Vec<Parked>,
    budget: Option<Budget>,
}

struct Gauge {
    forecast: Forecast,
    /// The same without the what-if, for the badge.
    alarming: bool,
    past: Vec<(Millis, f64)>,
    read_from: Millis,
    /// Blocks that lie still, and when the rest began to fall.
    settled: usize,
    since: Instant,
}

impl Gauge {
    fn used(&self) -> usize {
        (self.forecast.percent.round() as usize).min(100)
    }

    fn glass(&self, motion: bool) -> Glass {
        let then = self.forecast.at(0.0, (self.forecast.resets_at - now()).max(0.0), self.forecast.rate.likely);
        Glass {
            used: self.used(),
            doomed: (then.round() as usize).saturating_sub(self.used()),
            alarming: self.forecast.alarming(),
            settled: self.settled,
            falling: motion.then(|| self.since.elapsed().as_secs_f32()),
        }
    }
}

/// A leash with what is used of it, worked out on a tick.
#[derive(Clone)]
struct Pulled {
    id: Id,
    used: f64,
    live: bool,
}

struct Fuel {
    state: Entity<AppState>,
    lab: WeakEntity<Lab>,
    memory: Memory,
    /// Until the file is read, nothing is written over it.
    loaded: bool,
    gauges: BTreeMap<Tank, Gauge>,
    burners: Vec<Burner>,
    pulled: Vec<Pulled>,
    picked: Option<Tank>,
    /// Agents left out in the what-if.
    off: BTreeSet<Id>,
    /// The session whose budget is being typed.
    leashing: Option<Id>,
    unit: Unit,
    amount: Entity<InputState>,
    dollars: Entity<InputState>,
    until: Entity<InputState>,
    /// Whether the fields for an own budget show.
    budgeting: bool,
    prompt: Entity<TextareaState>,
    folder: Option<String>,
    model: Option<ModelRef>,
    /// The last limits put into the history, to tell a new reading from an unrelated signal.
    noted: Option<GoLimits>,
    read_at: Option<Millis>,
    asked_at: Option<Millis>,
    reading: bool,
    failed: Option<SharedString>,
    starting: Option<(u64, Millis)>,
    last_start: Option<Millis>,
    /// Parked prompts that wait for the user, with the reason.
    stuck: BTreeMap<u64, SharedString>,
    started: Vec<(SharedString, Id, Millis)>,
    told: HashSet<String>,
    open: bool,
    _tick: Option<Task<()>>,
    _save: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Fuel {
    fn new(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let amount = cx.new(|cx| InputState::new(window, cx).default_value("1"));
        let dollars = cx.new(|cx| InputState::new(window, cx).placeholder("Dollars, like 20"));
        let until = cx.new(|cx| InputState::new(window, cx).placeholder("Until, like 3:00 PM"));
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(2, 6).placeholder("What should an agent start on after the reset?")
        });
        let mut subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Store(Change::Sessions | Change::Session(_)) => {
                    let live = this.live(cx);
                    let known: BTreeSet<_> = this.burners.iter().map(|burner| burner.id.clone()).collect();
                    if live != known {
                        this.refresh(cx);
                        this.wake(cx);
                    }
                }
                Signal::Store(Change::Catalog) | Signal::Connection => {
                    this.record(cx);
                    this.refresh(cx);
                    this.wake(cx);
                }
                _ => {}
            }),
            cx.subscribe_in(&amount, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.leash(cx);
                }
            }),
        ];
        subscriptions.extend([&dollars, &until].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.set_budget(cx);
                }
            })
        }));
        Self {
            state,
            lab,
            memory: Memory::default(),
            loaded: false,
            gauges: BTreeMap::new(),
            burners: Vec::new(),
            pulled: Vec::new(),
            picked: None,
            off: BTreeSet::new(),
            leashing: None,
            unit: Unit::Dollars,
            amount,
            dollars,
            until,
            budgeting: false,
            prompt,
            folder: None,
            model: None,
            noted: None,
            read_at: None,
            asked_at: None,
            reading: false,
            failed: None,
            starting: None,
            last_start: None,
            stuck: BTreeMap::new(),
            started: Vec::new(),
            told: HashSet::new(),
            open: false,
            _tick: None,
            _save: None,
            _subscriptions: subscriptions,
        }
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        if let Some(lab) = self.lab.upgrade() {
            self._subscriptions.push(cx.observe(&lab, |this, lab, cx| {
                let open = lab.read(cx).open == Some(ID);
                if open != this.open {
                    this.open = open;
                    if open {
                        this.pour();
                        this.look(cx);
                    }
                }
            }));
        }
        // The demo starts over every time, so it has nothing to remember.
        let file = super::file(ID).filter(|_| self.state.read(cx).demo.is_none());
        let Some(file) = file else {
            self.record(cx);
            return self.look(cx);
        };
        cx.spawn(async move |this, cx| {
            let text = cx.background_executor().spawn(async move { std::fs::read_to_string(file).ok() }).await;
            this.update(cx, |this, cx| {
                this.memory = text.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
                this.loaded = true;
                let late: Vec<_> = this.memory.parked.iter().filter(|parked| parked.after + LATE < now()).collect();
                let reason: SharedString =
                    "BanyanCode was closed at the reset. Start it now if you still want it.".into();
                this.stuck = late.into_iter().map(|parked| (parked.id, reason.clone())).collect();
                this.record(cx);
                this.look(cx);
            })
            .ok();
        })
        .detach();
    }

    fn live(&self, cx: &App) -> BTreeSet<Id> {
        let sessions = self.state.read(cx).store.sessions.values();
        sessions.filter(|session| session.run.is_live()).map(|session| session.info.id.clone()).collect()
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        self.read(false, cx);
        self.refresh(cx);
        self.wake(cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(file) = super::file(ID).filter(|_| self.loaded) else { return };
        let memory = self.memory.clone();
        // Replacing the task drops a write that has not begun, so the last state wins.
        self._save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let write = move || {
                let text = serde_json::to_string(&memory).unwrap_or_default();
                file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&file, text))
            };
            if let Err(error) = cx.background_executor().spawn(async move { write() }).await {
                let said = format!("The fuel gauge could not save its budgets: {error}");
                this.update(cx, |this, cx| this.state.update(cx, |state, cx| state.notice(said, cx))).ok();
            }
        }));
    }

    fn record(&mut self, cx: &mut Context<Self>) {
        let Some(limits) = self.limits(cx).filter(|limits| self.noted.as_ref() != Some(limits)) else { return };
        let at = now();
        self.read_at = Some(at);
        self.noted = Some(limits.clone());
        if self.state.read(cx).demo.is_none() {
            self.memory.history.record(&limits, at);
            self.save(cx);
        }
    }

    fn limits(&self, cx: &App) -> Option<GoLimits> {
        self.state.read(cx).store.limits.as_ref()?.go.clone()
    }

    /// Reads the meters again, at most once a minute unless the user asks.
    fn read(&mut self, asked: bool, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let recent = self.asked_at.is_some_and(|at| now() - at < READ_EVERY);
        let Some(api) = state.api.as_ref().filter(|_| !self.reading && (asked || !recent)) else { return };
        let request = api.limits(&state.directory);
        (self.reading, self.asked_at) = (true, Some(now()));
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |this, cx| {
                this.reading = false;
                match answer {
                    Ok(limits) => {
                        this.failed = None;
                        this.read_at = Some(now());
                        // The signal comes back to this view, which records the reading then.
                        this.noted = None;
                        this.state.update(cx, |state, cx| {
                            state.store.limits = limits;
                            cx.emit(Signal::Store(Change::Catalog));
                        });
                    }
                    Err(error) => this.failed = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Ticks while an agent runs or a prompt waits, and not otherwise.
    fn wake(&mut self, cx: &mut Context<Self>) {
        if self._tick.is_some() || !self.busy() {
            return;
        }
        self._tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let go_on = this.update(cx, |this, cx| {
                    this.read(false, cx);
                    this.refresh(cx);
                    this.launch(cx);
                    if !this.busy() {
                        this._tick = None;
                    }
                    this._tick.is_some()
                });
                if !go_on.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    fn busy(&self) -> bool {
        !self.burners.is_empty() || !self.memory.parked.is_empty()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let at = now();
        let limits = self.limits(cx);
        let state = self.state.read(cx);
        let steps = steps(&state.store);
        self.burners = burners(&state.store, &steps, at);
        self.off.retain(|id| self.burners.iter().any(|burner| burner.id == *id));
        let none = BTreeSet::new();
        let mut seen: BTreeMap<Tank, (Forecast, bool, Vec<(Millis, f64)>, Millis)> = BTreeMap::new();
        for tank in Tank::METERS {
            let Some(meter) = limits.as_ref().and_then(|limits| tank.of(limits)) else { continue };
            // A meter without a reset time is one this plan does not have.
            if meter.resets_at <= 0.0 {
                continue;
            }
            let samples = self.memory.history.current(tank);
            let metered = |off: &BTreeSet<Id>| {
                let rate = rate(tank, samples, &steps, &self.burners, off, at);
                let on = self.burners.iter().filter(|burner| burner.metered && !off.contains(&burner.id));
                forecast(tank, meter, rate, on.count(), at)
            };
            let (line, read_from) = past(tank, meter, samples, &steps, at);
            seen.insert(tank, (metered(&self.off), metered(&none).alarming(), line, read_from));
        }
        if let Some(budget) = &self.memory.budget {
            let meter = budget.meter(&state.store);
            let guess = |off: &BTreeSet<Id>| {
                let on = self.burners.iter().filter(|burner| !off.contains(&burner.id)).count();
                forecast(Tank::Own, &meter, budget.rate(&self.burners, off), on, at)
            };
            let line = budget.past(&state.store, &steps, at);
            seen.insert(Tank::Own, (guess(&self.off), guess(&none).alarming(), line, budget.mark.at));
        }
        self.pulled = self
            .memory
            .leashes
            .iter()
            .map(|(id, leash)| Pulled {
                id: id.clone(),
                used: leash.used(&state.store, &steps, id, at),
                live: logic::family(&state.store, id)
                    .iter()
                    .any(|id| state.store.session(id).is_some_and(|session| session.run.is_live())),
            })
            .collect();
        let before = self.badge();
        self.gauges.retain(|tank, _| seen.contains_key(tank));
        for (tank, (forecast, alarming, past, read_from)) in seen {
            let known = self.gauges.get(&tank).map(|gauge| (gauge.used(), gauge.settled, gauge.since));
            let mut gauge = Gauge { forecast, alarming, past, read_from, settled: 0, since: Instant::now() };
            if let Some((used, settled, since)) = known {
                let more = gauge.used() > used;
                (gauge.settled, gauge.since) = if more { (used, Instant::now()) } else { (settled, since) };
            }
            self.gauges.insert(tank, gauge);
        }
        self.pull(cx);
        if self.open || before != self.badge() {
            cx.notify();
        }
    }

    /// Lets the blocks fall again, as the panel opens.
    fn pour(&mut self) {
        for gauge in self.gauges.values_mut() {
            (gauge.settled, gauge.since) = (0, Instant::now());
        }
    }

    fn badge(&self) -> Option<Badge> {
        let meters = self.gauges.values().filter(|gauge| gauge.alarming).count();
        let spent = self.pulled.iter().filter(|pulled| pulled.live && self.left(pulled) <= 0.0).count();
        let tone = if spent > 0 { Tone::Bad } else { Tone::Warn };
        (meters + spent > 0).then_some(Badge { count: meters + spent, tone })
    }

    fn left(&self, pulled: &Pulled) -> f64 {
        self.memory.leashes.get(&pulled.id).map_or(f64::MAX, |leash| leash.left(pulled.used))
    }

    /// Offers a word to agents near the end of their budget, and stops those the user said to stop.
    fn pull(&mut self, cx: &mut Context<Self>) {
        for pulled in self.pulled.clone() {
            let Some(leash) = self.memory.leashes.get(&pulled.id).cloned() else { continue };
            let title = self.title(&pulled.id, cx);
            let key = |part: &str| format!("fuel:{}:{}:{}:{part}", pulled.id, leash.mark.at, leash.limit);
            let (near, spent) = (key("near"), key("spent"));
            let share = pulled.used / leash.limit;
            if !pulled.live {
                self.withdraw(&[near, spent], cx);
                continue;
            }
            let limit = leash.unit.say(leash.limit);
            if share >= 1.0 && leash.stops && !leash.stopped {
                if let Some(leash) = self.memory.leashes.get_mut(&pulled.id) {
                    leash.stopped = true;
                }
                self.save(cx);
                self.withdraw(&[near, spent], cx);
                self.stop(&pulled.id, cx);
                let said = format!("Stopped \"{title}\". It used its budget of {limit}.");
                self.state.update(cx, |state, cx| state.notice(said, cx));
            } else if share >= 1.0 && !leash.stops {
                self.withdraw(&[near], cx);
                let text = format!("\"{title}\" used its budget of {limit}. Stop it in the fuel gauge, or raise it.");
                self.offer(spent, Tone::Bad, text, &pulled.id, SPENT.into(), cx);
            } else if (0.8..1.0).contains(&share) {
                let text = format!("\"{title}\" used 80% of its budget of {limit}.");
                let steer = landing(leash.unit, leash.left(pulled.used));
                self.offer(near, Tone::Warn, text, &pulled.id, steer, cx);
            }
        }
    }

    fn offer(&mut self, key: String, tone: Tone, text: String, id: &Id, steer: String, cx: &mut Context<Self>) {
        // Said once: the amount left keeps changing, and the line must hold still while it is read.
        if !self.told.insert(key.clone()) {
            return;
        }
        let nudge = Nudge { key, feature: ID, tone, text: text.into(), session: id.clone(), steer: Some(steer.into()) };
        self.lab.update(cx, |lab, cx| lab.offer(nudge, cx)).ok();
    }

    fn withdraw(&mut self, keys: &[String], cx: &mut Context<Self>) {
        let said: Vec<_> = keys.iter().filter(|key| self.told.contains(*key)).collect();
        if !said.is_empty() {
            self.lab.update(cx, |lab, cx| said.iter().for_each(|key| lab.withdraw(key, cx))).ok();
        }
    }

    fn title(&self, id: &Id, cx: &App) -> String {
        let session = self.state.read(cx).store.session(id);
        session.and_then(|session| session.info.title.clone()).unwrap_or_else(|| "Untitled session".into())
    }

    /// Stops a session and what it started.
    fn stop(&mut self, id: &Id, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            for id in logic::family(&state.store, id) {
                if state.store.session(&id).is_some_and(|session| session.run.is_live()) {
                    state.lab_stop(&id, cx);
                }
            }
        });
    }

    fn drop_leash(&mut self, id: &Id, cx: &mut Context<Self>) {
        if let Some(leash) = self.memory.leashes.remove(id) {
            let key = |part: &str| format!("fuel:{id}:{}:{}:{part}", leash.mark.at, leash.limit);
            self.withdraw(&[key("near"), key("spent")], cx);
        }
        self.save(cx);
        self.refresh(cx);
    }

    fn leash(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.leashing.clone() else { return };
        let Some(limit) = amount(&self.amount.read(cx).value()) else {
            return self.say("Type an amount above zero, like 1.50.", cx);
        };
        self.drop_leash(&id, cx);
        let mark = Mark::new(&self.state.read(cx).store, now());
        self.memory.leashes.insert(id, Leash { unit: self.unit, limit, stops: false, mark, stopped: false });
        self.leashing = None;
        self.save(cx);
        self.refresh(cx);
        cx.notify();
    }

    fn set_budget(&mut self, cx: &mut Context<Self>) {
        let at = now();
        let Some(dollars) = amount(&self.dollars.read(cx).value()) else {
            return self.say("Type how many dollars you want to spend, like 20.", cx);
        };
        let Some(minutes) = time_of_day(&self.until.read(cx).value()) else {
            return self.say("Type a time like 3:00 PM or 15:00.", cx);
        };
        let until = next_at(minutes, at, clock::offset(at));
        let mark = Mark::new(&self.state.read(cx).store, at);
        self.memory.budget = Some(Budget { dollars, until, mark });
        (self.budgeting, self.picked) = (false, Some(Tank::Own));
        self.save(cx);
        self.refresh(cx);
        cx.notify();
    }

    fn say(&mut self, text: &'static str, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.notice(text, cx));
    }

    /// The gauge the headline, the chart and the parking are about.
    fn shown(&self) -> Option<Tank> {
        if let Some(tank) = self.picked.filter(|tank| self.gauges.contains_key(tank)) {
            return Some(tank);
        }
        let all: Vec<_> = self.gauges.values().map(|gauge| gauge.forecast).collect();
        worst(&all).map(|forecast| forecast.tank)
    }

    /// The meter a parked prompt waits for: the one shown while it has a reset ahead of it.
    fn awaited(&self) -> Option<Forecast> {
        let shown = self.shown().and_then(|tank| self.gauges.get(&tank));
        shown.map(|gauge| gauge.forecast).filter(|forecast| forecast.resets_at > now())
    }

    fn park(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.prompt.read(cx).value().trim().to_owned();
        let Some(forecast) = self.awaited() else { return };
        if text.is_empty() {
            return self.say("Write the prompt first.", cx);
        }
        let id = self.memory.parked.iter().map(|parked| parked.id).max().unwrap_or_default() + 1;
        self.memory.parked.push(Parked {
            id,
            text,
            directory: self.folder.clone().unwrap_or_else(|| self.state.read(cx).directory.clone()),
            model: self.model.clone(),
            tank: forecast.tank,
            after: forecast.resets_at,
            percent: forecast.percent,
        });
        self.prompt.update(cx, |prompt, cx| prompt.set_value("", window, cx));
        self.save(cx);
        self.wake(cx);
        cx.notify();
    }

    fn unpark(&mut self, id: u64, cx: &mut Context<Self>) {
        self.memory.parked.retain(|parked| parked.id != id);
        self.stuck.remove(&id);
        self.save(cx);
        cx.notify();
    }

    fn step_of(&self, parked: &Parked, cx: &App) -> Launch {
        let limits = self.limits(cx);
        let meter: Option<&Meter> = limits.as_ref().and_then(|limits| parked.tank.of(limits));
        launch(parked, meter.zip(self.read_at), self.last_start, now())
    }

    /// Starts the next parked prompt when its meter has reset, one at a time.
    fn launch(&mut self, cx: &mut Context<Self>) {
        let at = now();
        if let Some((id, since)) = self.starting {
            if at - since > START_WITHIN {
                self.starting = None;
                self.stuck.insert(id, "It did not start. Check the connection and try again.".into());
                cx.notify();
            }
            return;
        }
        let mut raised = false;
        for ix in 0..self.memory.parked.len() {
            let parked = &self.memory.parked[ix];
            if self.stuck.contains_key(&parked.id) {
                continue;
            }
            let step = self.step_of(parked, cx);
            match step {
                Launch::Go => return self.launch_now(self.memory.parked[ix].id, cx),
                // Use just before the reset may be higher than when it was parked.
                Launch::Wait => {
                    let percent = self.gauges.get(&parked.tank).map(|gauge| gauge.forecast.percent);
                    if let Some(percent) = percent.filter(|percent| *percent > parked.percent) {
                        self.memory.parked[ix].percent = percent;
                        raised = true;
                    }
                }
                _ => {}
            }
        }
        if raised {
            self.save(cx);
        }
    }

    fn launch_now(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(parked) = self.memory.parked.iter().find(|parked| parked.id == id).cloned() else { return };
        self.stuck.remove(&id);
        (self.starting, self.last_start) = (Some((id, now())), Some(now()));
        let this = cx.weak_entity();
        let title: SharedString = parked.text.lines().next().unwrap_or_default().to_owned().into();
        self.state.update(cx, |state, cx| {
            state.lab_start(parked.directory, parked.model, parked.text, cx, move |_, session, cx| {
                this.update(cx, |this, cx| {
                    this.starting = None;
                    this.started.push((title, session, now()));
                    this.unpark(id, cx);
                })
                .ok();
            });
        });
        cx.notify();
    }

    fn moving(&self, cx: &App) -> bool {
        Settings::get(cx).effects.motion && self.gauges.values().any(|gauge| gauge.glass(true).moving())
    }
}

fn amount(text: &str) -> Option<f64> {
    let number: f64 = text.trim().trim_start_matches('$').replace(',', ".").parse().ok()?;
    (number.is_finite() && number > 0.0).then_some(number)
}
