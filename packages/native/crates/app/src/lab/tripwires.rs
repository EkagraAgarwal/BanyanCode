//! Tripwires: lines the agents should not cross, tried on history before they are set.

mod view;

use std::sync::Arc;
use std::time::{Duration, Instant};

use banyan_client::lab::tripwires::{self as wires, Condition, Crossing, Saved, Slot, Starter, Tape, Wire};
use banyan_client::{Change, Id, Millis};
use gpui_kit::component::WindowExt;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClipboardItem, Context, Entity, FocusHandle, SharedString, Subscription, Task, WeakEntity, Window,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Badge, Feature, Lab, Nudge, Running, Tone};
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};

const ID: &str = "tripwires";
/// Events come in bursts, so a look at them waits this long and takes them together.
const GATHER: Duration = Duration::from_millis(250);
const TYPING: Duration = Duration::from_millis(140);
const TICK: Duration = Duration::from_secs(5);
const MOST_LOGGED: usize = 200;

pub const FEATURE: Feature = Feature {
    id: ID,
    name: "Tripwires",
    about: "Draw lines the agents should not cross and hear the moment one is crossed. Try each line on past work first.",
    icon: "siren",
    key: "alt-t",
    start,
};

fn start(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut App) -> Running {
    let view = cx.new(|cx| Tripwires::new(state, lab, window, cx));
    super::focus_with(ID, view.read(cx).focus.clone(), cx);
    Running::new(view, |view, _| {
        let new = view.log.iter().filter(|entry| !entry.seen);
        let tone = if new.clone().any(|entry| entry.stopped) { Tone::Bad } else { Tone::Warn };
        Some(Badge { count: new.count(), tone })
    })
}

/// One crossing the user was told about.
struct Entry {
    crossing: Crossing,
    /// The wire as it read then.
    label: SharedString,
    message: Option<SharedString>,
    seen: bool,
    stopped: bool,
    /// What the user did about it.
    outcome: Option<SharedString>,
}

/// The wire in the editor.
struct Draft {
    wire: Wire,
    new: bool,
    /// What is wrong with the open slot.
    problem: Option<&'static str>,
    tried: Option<Vec<Crossing>>,
}

/// What one look at the agents found, worked out off the UI thread.
struct Found {
    tape: Tape,
    news: Vec<Crossing>,
    past: FxHashMap<u64, Vec<Crossing>>,
    starters: Vec<Starter>,
    presets: Vec<Starter>,
}

struct Tripwires {
    state: Entity<AppState>,
    lab: WeakEntity<Lab>,
    wires: Vec<Wire>,
    log: Vec<Entry>,
    told: FxHashSet<String>,
    /// Crossings before this feature started are history and set nothing off.
    opened: Millis,
    tape: Arc<Tape>,
    known: FxHashMap<Id, FxHashMap<String, bool>>,
    dirty: FxHashSet<Id>,
    wanted: bool,
    past: FxHashMap<u64, Vec<Crossing>>,
    starters: Vec<Starter>,
    presets: Vec<Starter>,
    looked: bool,
    draft: Option<Draft>,
    value: Entity<InputState>,
    except: Entity<InputState>,
    message: Entity<InputState>,
    picked: Option<String>,
    /// Wires that were just crossed: when the user first saw it, and which crossing.
    plucked: FxHashMap<u64, (Option<Instant>, Millis)>,
    /// The panel was painted since the last tick, so it is on screen.
    drawn: bool,
    trouble: Option<SharedString>,
    focus: FocusHandle,
    pump: Option<Task<()>>,
    ticking: Option<Task<()>>,
    trying: Option<Task<()>>,
    saving: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Tripwires {
    fn new(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let value = cx.new(|cx| InputState::new(window, cx));
        let except = cx.new(|cx| InputState::new(window, cx).placeholder("nothing"));
        let message = cx.new(|cx| InputState::new(window, cx).placeholder("What should the agent hear?"));
        let mut subscriptions = vec![cx.subscribe(&state, |this, _, signal, cx| this.heard(signal, cx))];
        subscriptions.extend([&value, &except, &message].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.typed(cx),
                InputEvent::PressEnter { .. } => this.set_wire(window, cx),
                _ => {}
            })
        }));
        cx.spawn(async move |this, cx| {
            let read = cx.background_spawn(async { super::file(ID).map(std::fs::read_to_string) }).await;
            this.update(cx, |this, cx| {
                if let Some(Ok(text)) = read {
                    match serde_json::from_str::<Saved>(&text) {
                        Ok(saved) => this.wires = saved.tripwires,
                        Err(_) => {
                            this.trouble =
                                Some("Your saved tripwires could not be read. Setting a new one replaces them.".into());
                        }
                    }
                }
                this.look_at_all(cx);
            })
            .ok();
        })
        .detach();
        Self {
            state,
            lab,
            wires: Vec::new(),
            log: Vec::new(),
            told: FxHashSet::default(),
            opened: now(),
            tape: Arc::default(),
            known: FxHashMap::default(),
            dirty: FxHashSet::default(),
            wanted: false,
            past: FxHashMap::default(),
            starters: Vec::new(),
            presets: Vec::new(),
            looked: false,
            draft: None,
            value,
            except,
            message,
            picked: None,
            plucked: FxHashMap::default(),
            drawn: false,
            trouble: None,
            focus: cx.focus_handle(),
            pump: None,
            ticking: None,
            trying: None,
            saving: None,
            _subscriptions: subscriptions,
        }
    }

    fn heard(&mut self, signal: &Signal, cx: &mut Context<Self>) {
        match signal {
            Signal::Store(Change::Message { session, .. } | Change::Transcript(session) | Change::Session(session)) => {
                self.dirty.insert(session.clone());
                self.look(cx);
            }
            Signal::Store(Change::Sessions) => self.look_at_all(cx),
            Signal::Playhead => cx.notify(),
            _ => {}
        }
    }

    fn look_at_all(&mut self, cx: &mut Context<Self>) {
        self.dirty.extend(self.state.read(cx).store.transcripts.keys().cloned());
        self.look(cx);
    }

    /// Reads what is new and plays every wire over it, at most one look at a time.
    fn look(&mut self, cx: &mut Context<Self>) {
        self.wanted = true;
        self.keep_time(cx);
        if self.pump.is_some() {
            return;
        }
        self.pump = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(GATHER).await;
                let Ok(work) = this.update(cx, |this, cx| {
                    if !std::mem::take(&mut this.wanted) {
                        this.pump = None;
                        return None;
                    }
                    Some(this.gather(cx))
                }) else {
                    return;
                };
                let Some(work) = work else { return };
                let found = cx.background_spawn(async move { work() }).await;
                if this.update(cx, |this, cx| this.found(found, cx)).is_err() {
                    return;
                }
            }
        }));
    }

    fn gather(&mut self, cx: &App) -> impl FnOnce() -> Found + Send + use<> {
        let store = &self.state.read(cx).store;
        let updates: Vec<_> = std::mem::take(&mut self.dirty)
            .iter()
            .filter_map(|id| wires::read(store, id, self.known.entry(id.clone()).or_default()))
            .collect();
        let alive: FxHashSet<Id> = store.sessions.keys().cloned().collect();
        self.known.retain(|id, _| alive.contains(id));
        let (tape, set, told, opened) = (self.tape.clone(), self.wires.clone(), self.told.clone(), self.opened);
        let at = now();
        move || {
            let mut tape = Arc::unwrap_or_clone(tape);
            tape.keep(&alive);
            updates.into_iter().for_each(|update| tape.take(update));
            Found {
                news: wires::news(&set, &tape, at, opened, &told),
                past: set.iter().map(|wire| (wire.id, wires::replay(wire, &tape, at))).collect(),
                starters: wires::starters(&tape, &set, at),
                presets: wires::presets(&set, &tape, at),
                tape,
            }
        }
    }

    fn found(&mut self, found: Found, cx: &mut Context<Self>) {
        let first = !std::mem::replace(&mut self.looked, true);
        self.tape = Arc::new(found.tape);
        let changed = first
            || !found.news.is_empty()
            || self.past != found.past
            || self.starters != found.starters
            || self.presets != found.presets;
        (self.past, self.starters, self.presets) = (found.past, found.starters, found.presets);
        for crossing in found.news {
            self.crossed(crossing, cx);
        }
        if first && self.draft.is_some() {
            self.try_draft(cx);
        }
        if changed {
            cx.notify();
        }
    }

    fn crossed(&mut self, crossing: Crossing, cx: &mut Context<Self>) {
        // The wire may have been removed or paused while the look was on its way.
        let Some(wire) = self.wires.iter().find(|wire| wire.id == crossing.wire && wire.on).cloned() else { return };
        if !self.told.insert(crossing.key.clone()) {
            return;
        }
        let state = self.state.read(cx);
        let live = state.store.session(&crossing.session).is_some_and(|session| session.run.is_live());
        let name = title(state, &crossing.session);
        let stopped = wire.stop && live;
        if stopped {
            self.state.update(cx, |state, cx| state.lab_stop(&crossing.session, cx));
        }
        let message = wire.message.clone().filter(|text| !text.trim().is_empty()).map(SharedString::from);
        let nudge = Nudge {
            key: nudge_key(&crossing),
            feature: ID,
            tone: if stopped { Tone::Bad } else { Tone::Warn },
            text: if stopped {
                format!("{name} was stopped by a tripwire. {}", crossing.what).into()
            } else {
                format!("{name} crossed a tripwire. {}", crossing.what).into()
            },
            session: crossing.session.clone(),
            steer: message.clone(),
        };
        let older = self.log.iter().find(|entry| {
            entry.crossing.wire == crossing.wire
                && entry.crossing.session == crossing.session
                && entry.outcome.is_none()
        });
        let older = older.map(|entry| nudge_key(&entry.crossing));
        self.lab
            .update(cx, |lab, cx| {
                if let Some(older) = older {
                    lab.withdraw(&older, cx);
                }
                lab.offer(nudge, cx);
            })
            .ok();
        self.plucked.insert(wire.id, (None, crossing.at));
        self.log.insert(
            0,
            Entry {
                label: wire.label().into(),
                message,
                seen: false,
                stopped,
                outcome: stopped.then(|| "Stopped by this wire".into()),
                crossing,
            },
        );
        self.log.truncate(MOST_LOGGED);
        cx.notify();
    }

    /// Time alone can cross a wire and moves the strip, but only while an agent runs.
    fn keep_time(&mut self, cx: &mut Context<Self>) {
        if self.ticking.is_some() || !self.any_live(cx) {
            return;
        }
        self.ticking = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let going = this.update(cx, |this, cx| {
                    if !this.any_live(cx) {
                        this.ticking = None;
                        return false;
                    }
                    if this.wires.iter().any(|wire| wire.on && matches!(wire.when, Condition::Minutes { .. })) {
                        this.look(cx);
                    }
                    if std::mem::take(&mut this.drawn) {
                        cx.notify();
                    }
                    true
                });
                if !going.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    fn any_live(&self, cx: &App) -> bool {
        self.state.read(cx).store.sessions.values().any(|session| session.run.is_live())
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.trouble = None;
        let text = wires::export(&self.wires);
        self.saving = Some(cx.spawn(async move |this, cx| {
            let written = cx
                .background_spawn(async move {
                    let path = super::file(ID).ok_or_else(|| std::io::Error::other("no settings folder"))?;
                    if let Some(folder) = path.parent() {
                        std::fs::create_dir_all(folder)?;
                    }
                    std::fs::write(path, text)
                })
                .await;
            if let Err(error) = written {
                this.update(cx, |this, cx| {
                    this.trouble = Some(format!("Your tripwires are not saved: {error}.").into());
                    cx.notify();
                })
                .ok();
            }
        }));
        self.look(cx);
        cx.notify();
    }

    fn edit(&mut self, wire: Wire, new: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = Some(Draft { new, problem: None, tried: None, wire: wire.clone() });
        self.fill(window, cx);
        self.except.update(cx, |input, cx| input.set_value(wire.except, window, cx));
        self.message.update(cx, |input, cx| input.set_value(wire.message.unwrap_or_default(), window, cx));
        if wire.when.slot() == Slot::None {
            self.focus.focus(window, cx);
        } else {
            self.value.update(cx, |input, cx| input.focus(window, cx));
        }
        self.try_draft(cx);
        cx.notify();
    }

    /// Puts the condition's own text into the open slot.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        let hint = match draft.wire.when.slot() {
            Slot::Paths => "migrations/**, !*.md",
            Slot::Words => "git push --force",
            Slot::Hosts => "github.com, docs.rs",
            _ => "",
        };
        let text = draft.wire.when.value();
        self.value.update(cx, |input, cx| {
            input.set_placeholder(hint, window, cx);
            input.set_value(text, window, cx);
        });
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        let (value, except, message) =
            (self.value.read(cx).value(), self.except.read(cx).value(), self.message.read(cx).value());
        let Some(draft) = &mut self.draft else { return };
        let before = draft.wire.clone();
        match draft.wire.when.with(&value) {
            Ok(when) => {
                draft.problem = None;
                draft.wire.when = when;
            }
            Err(problem) => {
                draft.problem = Some(problem);
                draft.tried = None;
            }
        }
        draft.wire.except = except.trim().to_owned();
        if draft.wire.message.is_some() {
            draft.wire.message = Some(message.trim().to_owned());
        }
        if draft.wire != before || (draft.problem.is_none() && draft.tried.is_none()) {
            self.try_draft(cx);
        }
        cx.notify();
    }

    /// Changes one of the draft's menus and plays it again.
    fn turn(&mut self, window: &mut Window, cx: &mut Context<Self>, change: impl FnOnce(&mut Wire)) {
        let Some(draft) = &mut self.draft else { return };
        let before = draft.wire.clone();
        change(&mut draft.wire);
        if !draft.wire.when.same_kind(&before.when) {
            let own = draft.wire.message.as_deref() != Some(before.when.default_message());
            if !own {
                draft.wire.message = Some(draft.wire.when.default_message().to_owned());
            }
            draft.wire.except.clear();
            draft.problem = None;
            draft.tried = None;
            let (message, open) = (draft.wire.message.clone(), draft.wire.when.slot() != Slot::None);
            self.fill(window, cx);
            self.except.update(cx, |input, cx| input.set_value("", window, cx));
            if let Some(message) = message {
                self.message.update(cx, |input, cx| input.set_value(message, window, cx));
            }
            if open {
                // The menu hands focus back as it closes, so the field takes it afterwards.
                let field = self.value.clone();
                window.defer(cx, move |window, cx| field.update(cx, |input, cx| input.focus(window, cx)));
            }
        }
        self.try_draft(cx);
        cx.notify();
    }

    /// Plays the draft over everything loaded, shortly after the last change.
    fn try_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.draft else { return };
        draft.problem = draft.wire.when.with(&draft.wire.when.value()).err();
        if draft.problem.is_some() {
            draft.tried = None;
            self.trying = None;
            return;
        }
        let (wire, tape) = (draft.wire.clone(), self.tape.clone());
        self.trying = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING).await;
            let found = cx.background_spawn(async move { wires::replay(&wire, &tape, now()) }).await;
            this.update(cx, |this, cx| {
                if let Some(draft) = &mut this.draft {
                    draft.tried = Some(found);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn set_wire(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.typed(cx);
        if self.draft.as_ref().is_none_or(|draft| draft.problem.is_some()) {
            return;
        }
        let Some(Draft { wire, .. }) = self.draft.take() else { return };
        self.put(wire, cx);
        self.focus.focus(window, cx);
    }

    fn put(&mut self, mut wire: Wire, cx: &mut Context<Self>) {
        let at = self.wires.iter().position(|known| known.id == wire.id);
        // A wire that watches for something else starts over: what is behind it did not cross this line.
        let same = at.is_some_and(|at| {
            let known = &self.wires[at];
            known.when == wire.when
                && known.session == wire.session
                && known.project == wire.project
                && known.on == wire.on
        });
        if !same {
            wire.since = now();
        }
        match at {
            Some(at) => self.wires[at] = wire,
            None => {
                wire.id = wires::next_id(&self.wires)
                    .max(self.log.iter().map(|entry| entry.crossing.wire + 1).max().unwrap_or(1));
                self.wires.push(wire);
            }
        }
        self.save(cx);
    }

    fn switch(&mut self, id: u64, on: bool, cx: &mut Context<Self>) {
        if let Some(wire) = self.wires.iter_mut().find(|wire| wire.id == id) {
            wire.on = on;
            wire.since = now();
            self.save(cx);
        }
    }

    fn remove(&mut self, id: u64, cx: &mut Context<Self>) {
        self.wires.retain(|wire| wire.id != id);
        self.draft = None;
        self.plucked.remove(&id);
        self.save(cx);
    }

    fn pick(&mut self, key: &str, cx: &mut Context<Self>) {
        self.picked = (self.picked.as_deref() != Some(key)).then(|| key.to_owned());
        if let Some(entry) = self.log.iter_mut().find(|entry| entry.crossing.key == key) {
            entry.seen = true;
        }
        cx.notify();
    }

    /// Notes what the user did about a crossing and takes its line above the stage away.
    fn settle(&mut self, key: &str, outcome: impl Into<SharedString>, cx: &mut Context<Self>) {
        let Some(entry) = self.log.iter_mut().find(|entry| entry.crossing.key == key) else { return };
        entry.outcome = Some(outcome.into());
        entry.seen = true;
        let nudge = nudge_key(&entry.crossing);
        self.lab.update(cx, |lab, cx| lab.withdraw(&nudge, cx)).ok();
        cx.notify();
    }

    fn send(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(entry) = self.log.iter().find(|entry| entry.crossing.key == key) else { return };
        let Some(message) = entry.message.clone() else { return };
        let session = entry.crossing.session.clone();
        self.state.update(cx, |state, cx| state.steer(&session, message.to_string(), cx));
        self.settle(key, "Message sent", cx);
    }

    fn ask_to_stop(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.log.iter().find(|entry| entry.crossing.key == key) else { return };
        let (session, key) = (entry.crossing.session.clone(), key.to_owned());
        let name = title(self.state.read(cx), &session);
        let this = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (this, session, key) = (this.clone(), session.clone(), key.clone());
            dialog
                .title("Stop this agent?")
                .description(format!("\"{name}\" stops where it is. You can send it a message to go on later."))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("Stop agent")
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text("Let it run")
                        .show_cancel(true),
                )
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        this.state.update(cx, |state, cx| state.lab_stop(&session, cx));
                        this.settle(&key, "Stopped by you", cx);
                    });
                    true
                })
        });
    }

    fn loosen(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(crossing) =
            self.log.iter().find(|entry| entry.crossing.key == key).map(|entry| entry.crossing.clone())
        else {
            return;
        };
        let Some(wire) = self.wires.iter_mut().find(|wire| wire.id == crossing.wire) else { return };
        let Some(outcome) = wire.loosen(&crossing) else { return };
        self.settle(key, outcome, cx);
        self.save(cx);
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(wires::export(&self.wires)));
        self.state.update(cx, |state, cx| state.notice("Your tripwires are on the clipboard.", cx));
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        let said = match wires::import(&text, &self.wires, now()) {
            Ok(added) => {
                let said = match added.len() {
                    1 => "Added 1 tripwire. Stopping agents is off for it.".to_owned(),
                    count => format!("Added {count} tripwires. Stopping agents is off for them."),
                };
                self.wires.extend(added);
                self.save(cx);
                said
            }
            Err(problem) => problem.to_owned(),
        };
        self.state.update(cx, |state, cx| state.notice(said, cx));
    }

    fn open_agent(&mut self, session: &Id, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.open(session.clone(), cx));
    }

    fn moves(cx: &App) -> bool {
        Settings::get(cx).effects.motion
    }
}

fn nudge_key(crossing: &Crossing) -> String {
    format!("{ID}:{}", crossing.key)
}

fn title(state: &AppState, id: &str) -> SharedString {
    let title = state.store.session(id).and_then(|session| session.info.title.clone());
    title.filter(|title| !title.trim().is_empty()).unwrap_or_else(|| "Untitled session".to_owned()).into()
}
