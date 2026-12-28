//! Back and forward through where the user has been, and a list of recent places.

use std::path::{Path, PathBuf};
use std::time::Duration;

use banyan_client::api::ApiError;
use banyan_client::trail::{MERGE, Recents, Trail, Visit, day};
use banyan_client::{Change, Id, Message, MessageBody, Millis, Part, Place, RunState, Store};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, DispatchPhase, Entity, FontWeight, KeyBinding, MouseButton, MouseDownEvent,
    NavigationDirection, NoAction, ScrollEvent, SharedString, Subscription, Task, Window, actions, canvas, div,
};
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use rustc_hash::FxHashSet;

use super::picker::{Picker, Row, Source, ranges};
use super::{Feature, Reach};
use crate::settings::{self, Settings};
use crate::state::{Signal, now};
use crate::theme::Palette;
use crate::views::sessions::utc_offset;
use crate::words;

actions!(banyan_find, [GoBack, GoForward, OpenRecent]);

pub const FEATURE: Feature = Feature {
    id: "trail",
    label: "Back and forward",
    line: if cfg!(target_os = "macos") {
        "Cmd+[ and Cmd+] move through where you have been, like in a browser. Cmd+E lists recent places."
    } else {
        "Alt+Left and Alt+Right move through where you have been, like in a browser. Ctrl+E lists recent places."
    },
    action: || Box::new(GoBack),
    keys,
    make: |reach, _, cx| cx.new(|cx| Trails::new(reach, cx)).into(),
    listen: |root, view| {
        let Ok(view) = view.clone().downcast::<Trails>() else { return root };
        let (back, forward) = (view.clone(), view.clone());
        root.on_action(move |_: &GoBack, _, cx| back.update(cx, |this, cx| this.step(true, cx)))
            .on_action(move |_: &GoForward, _, cx| forward.update(cx, |this, cx| this.step(false, cx)))
            .on_action(move |_: &OpenRecent, window, cx| open_recent(&view, window, cx))
    },
};

fn keys(cx: &mut App) {
    let mac = cfg!(target_os = "macos");
    let (back, forward, recent) = if mac { ("cmd-[", "cmd-]", "cmd-e") } else { ("alt-left", "alt-right", "ctrl-e") };
    // Text fields indent with cmd-[ on a Mac, so these are bound for them too.
    for context in [None, Some("Input")] {
        cx.bind_keys([KeyBinding::new(back, GoBack, context), KeyBinding::new(forward, GoForward, context)]);
    }
    cx.bind_keys([KeyBinding::new(recent, OpenRecent, None)]);
    if !mac {
        // Shells use the same keys to move through a line.
        cx.bind_keys([back, forward, recent].map(|key| KeyBinding::new(key, NoAction, Some("Terminal"))));
    }
}

/// Long enough for a wheel turn or a drag on the time bar to end.
const SCROLLED: Duration = Duration::from_millis(400);
const SOUGHT: Duration = Duration::from_millis(700);
const SAVE_AFTER: Duration = Duration::from_millis(800);
/// Sessions from earlier runs looked up each time the list opens.
const LOOKUPS: usize = 24;
const QUOTE: usize = 90;

struct Trails {
    reach: Reach,
    trail: Trail,
    recents: Recents,
    /// Sessions the store has held, so one that disappears was deleted and is not just unknown.
    known: FxHashSet<Id>,
    /// None until the saved places were read, and when they cannot be kept.
    file: Option<PathBuf>,
    loaded: bool,
    unsaved: bool,
    look: Option<Task<()>>,
    seek: Option<Task<()>>,
    save: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Trails {
    fn new(reach: Reach, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&reach.state, |this: &mut Self, _, signal, cx| match signal {
                Signal::Active | Signal::Focus | Signal::Stage => this.moved(cx),
                Signal::Playhead => this.sought(cx),
                Signal::Store(Change::Sessions) => this.drop_deleted(cx),
                _ => {}
            }),
            // Anything that jumps to a message repaints the chat. So does streaming, so one look at a time.
            cx.observe(&reach.chat, |this, _, cx| {
                if this.look.is_none() {
                    this.look_after(SCROLLED, cx);
                }
            }),
            cx.on_app_quit(|this, cx| {
                this.note(cx);
                this.flush();
                async {}
            }),
            cx.on_release(|this, _| this.flush()),
        ];
        let demo = reach.state.read(cx).demo.is_some();
        // The demo's places lead nowhere in real use, and the other way round.
        let name = if demo { "native-trail-demo.json" } else { "native-trail.json" };
        let path = settings::path().and_then(|path| Some(path.parent()?.join(name)));
        cx.spawn(async move |this, cx| {
            let (file, recents) = cx.background_executor().spawn(async move { load(path) }).await;
            this.update(cx, |this, cx| {
                this.file = file;
                this.trail = Trail::resume(&recents);
                this.recents = recents;
                this.loaded = true;
                this.drop_deleted(cx);
                this.moved(cx);
            })
            .ok();
        })
        .detach();
        Self {
            reach,
            trail: Trail::default(),
            recents: Recents::default(),
            known: FxHashSet::default(),
            file: None,
            loaded: false,
            unsaved: false,
            look: None,
            seek: None,
            save: None,
            _subscriptions: subscriptions,
        }
    }

    /// Takes the user one step back or forward.
    fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        self.leave(cx);
        let here = self.reach.here(cx);
        let place = if back { self.trail.back(here, now()) } else { self.trail.forward(here, now()) };
        if let Some(place) = place {
            self.open(place, cx);
        }
    }

    fn open(&self, mut place: Place, cx: &mut Context<Self>) {
        let state = self.reach.state.read(cx);
        // Opening a session shows its newest message, but the open one stays where it was scrolled to.
        if place.message.is_none()
            && place.session.as_ref() == state.shown()
            && matches!(self.reading(cx), Some(Some(_)))
            && let Some(id) = &place.session
        {
            place.message = newest(&state.store, id, place.at);
        }
        self.reach.go(place, cx);
    }

    /// Where the chat stands, or None while it is hidden.
    fn reading(&self, cx: &App) -> Option<Option<Id>> {
        Settings::get(cx).show_chat.then(|| self.reach.chat.read(cx).reading(cx))
    }

    /// Writes down how far the user read before something else opens.
    fn leave(&mut self, cx: &mut Context<Self>) {
        if let Some(reading) = self.reading(cx) {
            self.trail.read(reading, now(), &self.reach.state.read(cx).store);
        }
        self.note(cx);
    }

    fn moved(&mut self, cx: &mut Context<Self>) {
        if !self.loaded {
            return;
        }
        self.seek = None;
        self.leave(cx);
        let mut here = self.reach.here(cx);
        // The chat turns to another session only when it next draws.
        if self.trail.current().is_none_or(|current| current.session != here.session) {
            here.message = None;
        }
        self.trail.visit(here, now());
        self.look_after(Duration::from_millis(MERGE as u64 + 100), cx);
    }

    /// The time bar moves many times in one drag. Only where it stops is a place.
    fn sought(&mut self, cx: &mut Context<Self>) {
        self.seek = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SOUGHT).await;
            this.update(cx, |this, cx| this.moved(cx)).ok();
        }));
    }

    fn look_after(&mut self, pause: Duration, cx: &mut Context<Self>) {
        self.look = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            this.update(cx, |this, cx| {
                this.look = None;
                this.leave(cx);
            })
            .ok();
        }));
    }

    /// Puts the current step on the list of recent places, once the user has stayed there.
    fn note(&mut self, cx: &mut Context<Self>) {
        let at = now();
        if !self.loaded || !self.trail.settled(at) {
            return;
        }
        let Some(place) = self.trail.current().cloned() else { return };
        let store = &self.reach.state.read(cx).store;
        let Some(visit) = visit(place, at, store) else { return };
        if self.recents.note(visit, store) {
            self.save_soon(cx);
        }
    }

    fn drop_deleted(&mut self, cx: &mut Context<Self>) {
        let store = &self.reach.state.read(cx).store;
        // The demo has every session from the start.
        let all = self.reach.state.read(cx).demo.is_some();
        let gone: Vec<Id> = if all {
            let places = self.recents.visits.iter().filter_map(|visit| visit.place.session.clone());
            places.filter(|id| store.session(id).is_none()).collect()
        } else {
            self.known.iter().filter(|id| store.session(id).is_none()).cloned().collect()
        };
        self.known = store.sessions.keys().cloned().collect();
        for id in gone {
            self.forget(&id, cx);
        }
    }

    fn forget(&mut self, id: &Id, cx: &mut Context<Self>) {
        self.trail.forget(id);
        if self.recents.forget(id) {
            self.save_soon(cx);
        }
    }

    fn save_soon(&mut self, cx: &mut Context<Self>) {
        if self.file.is_none() {
            return;
        }
        self.unsaved = true;
        self.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            this.update(cx, |this, cx| {
                let Some(file) = this.file.clone() else { return };
                this.unsaved = false;
                let recents = this.recents.clone();
                cx.background_executor().spawn(async move { write(&file, &recents) }).detach();
            })
            .ok();
        }));
    }

    /// Saves what the delay still holds back, when there is no time left to wait.
    fn flush(&mut self) {
        if let Some(file) = &self.file
            && std::mem::take(&mut self.unsaved)
        {
            write(file, &self.recents);
        }
    }
}

impl Render for Trails {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        // Draws nothing. The listeners sit on the window, because the lists under the pointer keep wheel turns.
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let trails = view.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    let MouseButton::Navigate(direction) = event.button else { return };
                    if phase != DispatchPhase::Capture || window.has_active_dialog(cx) {
                        return;
                    }
                    cx.stop_propagation();
                    trails.update(cx, |this, cx| this.step(direction == NavigationDirection::Back, cx)).ok();
                });
                window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    view.update(cx, |this, cx| {
                        this.trail.take_over();
                        this.look_after(SCROLLED, cx);
                    })
                    .ok();
                });
            },
        )
        .absolute()
        .size_0()
    }
}

fn visit(place: Place, when: Millis, store: &Store) -> Option<Visit> {
    let id = place.session.as_ref()?;
    let quote = place.message.as_ref().and_then(|message| store.transcript(id)?.get(message)).map(quote);
    let mut visit = Visit { when, quote: quote.unwrap_or_default(), place, ..Visit::default() };
    name(&mut visit, store).then_some(visit)
}

/// Takes the words for a visit from the store. False when its session is not loaded.
fn name(visit: &mut Visit, store: &Store) -> bool {
    let Some(session) = visit.place.session.as_ref().and_then(|id| store.session(id)) else { return false };
    let Some(root) = store.root_of(&session.info.id) else { return false };
    let lead = session.info.parent.is_none();
    visit.agent = (!lead).then(|| session.info.agent.clone().unwrap_or_else(|| "agent".into()));
    // The lead of a subagent may not be loaded, and then the saved title is the better one.
    if root.info.parent.is_none() {
        visit.title = root.info.title.clone().unwrap_or_default();
    }
    true
}

/// How a message begins, on one line.
fn quote(message: &Message) -> String {
    let text = match &message.body {
        MessageBody::User { text, .. } | MessageBody::Synthetic { text, .. } | MessageBody::System { text, .. } => {
            text.clone()
        }
        MessageBody::Assistant(assistant) => {
            let said = assistant.content.iter().find_map(|part| match part {
                Part::Text { text } if !text.trim().is_empty() => Some(text.clone()),
                _ => None,
            });
            let did = || {
                assistant.content.iter().find_map(|part| match part {
                    Part::Tool(tool) => Some(words::action(tool)),
                    _ => None,
                })
            };
            said.or_else(did).unwrap_or_default()
        }
        MessageBody::Skill { name } => format!("Skill {name}"),
        MessageBody::Shell { command, .. } => format!("Ran {command}"),
        MessageBody::Compaction { .. } => "Shortened the conversation".into(),
        MessageBody::Idle { .. } => "The end of a turn".into(),
        _ => String::new(),
    };
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let line = line.trim_start_matches(['#', '>', '*', '-', ' ']);
    cut(line, QUOTE)
}

fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}...", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

/// The last message the chat has a row for, at the moment being looked at.
fn newest(store: &Store, session: &Id, at: Option<Millis>) -> Option<Id> {
    let shows = |message: &&Message| match &message.body {
        MessageBody::Assistant(assistant) => {
            assistant.content.iter().any(|part| matches!(part, Part::Text { .. } | Part::Tool(_)))
        }
        MessageBody::User { .. } | MessageBody::Idle { .. } => true,
        _ => false,
    };
    let messages = &store.transcript(session)?.messages;
    let past = |message: &&Message| at.is_none_or(|at| message.time.created <= at);
    messages.iter().rev().filter(past).find(shows).map(|message| message.id.clone())
}

/// The file to save to and what it held. A file that cannot be read is never written over.
fn load(path: Option<PathBuf>) -> (Option<PathBuf>, Recents) {
    let Some(path) = path else { return (None, Recents::default()) };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return (Some(path), Recents::default()),
        Err(error) => {
            tracing::warn!(%error, "recent places could not be read and will not be saved");
            return (None, Recents::default());
        }
    };
    match Recents::parse(&text) {
        Ok(recents) => (Some(path), recents),
        Err(error) => {
            tracing::warn!(%error, "recent places were damaged, the old file is kept beside the new one");
            let kept = std::fs::rename(&path, path.with_extension("json.damaged")).is_ok();
            (kept.then_some(path), Recents::default())
        }
    }
}

fn write(path: &Path, recents: &Recents) {
    // Written beside it first, so a crash half way leaves the old list.
    let next = path.with_extension("json.new");
    let saved = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&next, recents.to_json()))
        .and_then(|()| std::fs::rename(&next, path));
    if let Err(error) = saved {
        tracing::warn!(%error, "recent places were not saved");
    }
}

fn clock(at: Millis) -> String {
    let minutes = ((at + utc_offset()) / 60_000.0).rem_euclid(1440.0) as u32;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// How long ago, or the time of day when the heading already says which day.
fn age(when: Millis, now: Millis, day: &str) -> String {
    let minutes = ((now - when) / 60_000.0).max(0.0) as u64;
    match (day, minutes) {
        ("Yesterday", _) => clock(when),
        ("Today", 0) => "just now".to_owned(),
        ("Today", 1..60) => format!("{minutes}m ago"),
        ("Today", _) => format!("{}h ago", minutes / 60),
        _ => format!("{} days ago", (minutes / 1440).max(2)),
    }
}

fn open_recent(view: &Entity<Trails>, window: &mut Window, cx: &mut App) {
    view.update(cx, |this, cx| this.leave(cx));
    let picker = Picker::open(Places::new(view.clone()), "", window, cx).downgrade();
    let trails = view.read(cx);
    let state = trails.reach.state.read(cx);
    let Some(api) = &state.api else { return };
    let mut unknown: Vec<Id> = Vec::new();
    for visit in &trails.recents.visits {
        let Some(id) = &visit.place.session else { continue };
        if state.store.session(id).is_none() && !unknown.contains(id) {
            unknown.push(id.clone());
        }
    }
    // Places from an earlier run may be in sessions that were deleted since.
    let requests: Vec<_> = unknown.into_iter().take(LOOKUPS).map(|id| (api.session(&id), id)).collect();
    for (request, id) in requests {
        let (picker, view) = (picker.clone(), view.downgrade());
        window
            .spawn(cx, async move |cx| {
                let answer = request.await;
                cx.update(|window, cx| {
                    let told = view.update(cx, |this, cx| match answer {
                        Ok(info) => {
                            this.reach.state.update(cx, |state, cx| {
                                let change = state.store.put_session(info);
                                cx.emit(Signal::Store(change));
                            });
                            true
                        }
                        Err(ApiError { status: Some(404), .. }) => {
                            this.forget(&id, cx);
                            true
                        }
                        Err(_) => false,
                    });
                    if told.unwrap_or(false) {
                        picker.update(cx, |picker, cx| picker.refresh(window, cx)).ok();
                    }
                })
                .ok();
            })
            .detach();
    }
}

/// The list of recent places.
struct Places {
    view: Entity<Trails>,
    /// What each row shows. None for a heading.
    shown: Vec<Option<Visit>>,
    matcher: Matcher,
}

impl Places {
    fn new(view: Entity<Trails>) -> Self {
        Self { view, shown: Vec::new(), matcher: Matcher::new(Config::DEFAULT) }
    }
}

impl Source for Places {
    fn placeholder(&self) -> SharedString {
        "Search recent places".into()
    }

    fn rows(&mut self, query: &str, _: &mut Window, cx: &mut Context<Picker<Self>>) -> Vec<Row> {
        let p = Palette::of(cx);
        let trails = self.view.read(cx);
        let store = &trails.reach.state.read(cx).store;
        let here = trails.trail.current().filter(|_| trails.trail.settled(now()));
        let pattern = Pattern::new(query, CaseMatching::Ignore, Normalization::Smart, AtomKind::Substring);
        let (at, offset) = (now(), utc_offset());
        let (mut rows, mut last) = (Vec::new(), "");
        self.shown.clear();
        for visit in &trails.recents.visits {
            if Some(&visit.place) == here {
                continue;
            }
            let mut visit = visit.clone();
            name(&mut visit, store);
            let (label, detail) = (visit.name(), visit.about(clock));
            // One text, so words can match in either line.
            let (text, mut buffer, mut picked) = (format!("{label}\n{detail}"), Vec::new(), Vec::new());
            if !query.is_empty()
                && pattern.indices(Utf32Str::new(&text, &mut buffer), &mut self.matcher, &mut picked).is_none()
            {
                continue;
            }
            let split = label.chars().count() as u32;
            let (first, second): (Vec<u32>, Vec<u32>) = picked.into_iter().partition(|&ix| ix < split);
            let second: Vec<u32> = second.into_iter().filter_map(|ix| ix.checked_sub(split + 1)).collect();
            let today = day(visit.when, at, offset);
            if today != last {
                last = today;
                rows.push(Row { header: true, label: today.into(), ..Row::default() });
                self.shown.push(None);
            }
            let run = visit.place.session.as_ref().and_then(|id| store.session(id)).map(|session| session.run);
            rows.push(Row {
                dot: Some(p.run(run.unwrap_or(RunState::Idle))),
                marks: ranges(&label, &first),
                detail_marks: ranges(&detail, &second),
                label: label.into(),
                detail: detail.into(),
                side: age(visit.when, at, today).into(),
                ..Row::default()
            });
            self.shown.push(Some(visit));
        }
        rows
    }

    fn pick(&mut self, ix: usize, _: bool, _: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some(Some(visit)) = self.shown.get(ix) else { return };
        let place = visit.place.clone();
        self.view.update(cx, |this, cx| this.open(place, cx));
    }

    fn has_preview(&self) -> bool {
        true
    }

    fn preview(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        let p = Palette::of(cx);
        let visit = self.shown.get(ix)?.as_ref()?;
        let store = &self.view.read(cx).reach.state.read(cx).store;
        let messages = visit.place.session.as_ref().and_then(|id| store.transcript(id)).map(|known| &known.messages);
        let around = messages.map(|messages| around(messages, &visit.place)).unwrap_or_default();
        let missing = around.is_empty();
        let quote = visit.quote.clone();
        Some(
            v_flex()
                .gap_3()
                .text_sm()
                .child(div().font_weight(FontWeight::MEDIUM).child(visit.name()))
                .when(missing && !quote.is_empty(), |view| view.child(quote))
                .when(missing, |view| {
                    view.child(div().text_color(p.faint).child("The rest shows once the session is open."))
                })
                .children(around.into_iter().enumerate().map(|(at, said)| {
                    let tone = if said.read { p.text } else { p.muted };
                    v_flex()
                        .gap_1()
                        .pl_2()
                        .border_l_2()
                        .border_color(if said.read { p.lime } else { p.line })
                        .child(
                            h_flex()
                                .gap_2()
                                .text_xs()
                                .text_color(p.faint)
                                .child(said.who)
                                .when(said.read, |line| line.child(div().text_color(p.lime).child("You were here"))),
                        )
                        .children(said.lines.into_iter().enumerate().map(|(line, said)| match said {
                            Line::Text(text) => {
                                div().text_color(tone).child(TextView::markdown(
                                    SharedString::from(format!("place-{ix}-{at}-{line}")),
                                    text,
                                ))
                            }
                            Line::Step(text) => div().truncate().text_xs().text_color(p.muted).child(text),
                        }))
                }))
                .into_any_element(),
        )
    }

    fn hint(&self, _: &App) -> SharedString {
        let keys = if cfg!(target_os = "macos") { "Cmd+[ and Cmd+]" } else { "Alt+Left and Alt+Right" };
        format!("Enter opens the place. {keys} go back and forward without this list.").into()
    }

    fn empty(&self, query: &str) -> SharedString {
        if query.is_empty() {
            "Places you stop at show up here once you move on.".into()
        } else {
            "No recent place matches.".into()
        }
    }
}

/// One message in the preview.
struct Said {
    who: String,
    lines: Vec<Line>,
    /// The message the user was reading.
    read: bool,
}

enum Line {
    Text(String),
    /// A tool call, or how many are left out.
    Step(String),
}

/// The message a place stands at with its neighbours, or the end of the chat.
fn around(messages: &[Message], place: &Place) -> Vec<Said> {
    let until = place.at.unwrap_or(f64::INFINITY);
    let told: Vec<(&Id, &str, Vec<Line>)> = messages
        .iter()
        .filter(|message| message.time.created <= until)
        .filter_map(|message| {
            let (who, lines) = said(message)?;
            Some((&message.id, who, lines))
        })
        .collect();
    let end = place.message.is_none();
    let found = if end {
        told.len().checked_sub(1)
    } else {
        told.iter().position(|(id, ..)| Some(*id) == place.message.as_ref())
    };
    let Some(found) = found else { return Vec::new() };
    let shown = found.saturating_sub(1)..(found + 3).min(told.len());
    told.into_iter()
        .enumerate()
        .filter(|(ix, _)| shown.contains(ix))
        .map(|(ix, (_, who, lines))| {
            let read = ix == found;
            Said { who: who.to_owned(), lines: shorten(lines, if read { 10 } else { 3 }, read && end), read }
        })
        .collect()
}

/// Keeps the first lines of a message, or the last ones where the end is what was in front of the user.
fn shorten(lines: Vec<Line>, most: usize, end: bool) -> Vec<Line> {
    const LETTERS: usize = 500;
    let left_out = lines.len().saturating_sub(most);
    let first = if end { left_out } else { 0 };
    let mut kept: Vec<Line> = lines
        .into_iter()
        .skip(first)
        .take(most)
        .map(|line| match line {
            Line::Text(text) => Line::Text(cut(&text, LETTERS)),
            Line::Step(text) => Line::Step(cut(&text, 80)),
        })
        .collect();
    if left_out == 0 {
        return kept;
    }
    let things = if left_out == 1 { "1 more step".to_owned() } else { format!("{left_out} more steps") };
    if end {
        kept.insert(0, Line::Step(format!("After {things}")));
        return kept;
    }
    kept.push(Line::Step(format!("Then {things}")));
    kept
}

fn said(message: &Message) -> Option<(&str, Vec<Line>)> {
    let text = |text: &str| Line::Text(text.trim().to_owned());
    let (who, mut lines) = match &message.body {
        MessageBody::User { text: said, .. } => ("You", vec![text(said)]),
        MessageBody::Synthetic { text: said, .. } => ("Task", vec![text(said)]),
        MessageBody::Assistant(assistant) => {
            let lines = assistant.content.iter().filter_map(|part| match part {
                Part::Text { text: said } => Some(text(said)),
                Part::Tool(tool) => Some(Line::Step(words::action(tool))),
                _ => None,
            });
            (if assistant.agent.is_empty() { "agent" } else { &assistant.agent }, lines.collect())
        }
        MessageBody::Shell { .. } => ("You", vec![Line::Step(quote(message))]),
        _ => return None,
    };
    lines.retain(|line| !matches!(line, Line::Text(text) | Line::Step(text) if text.is_empty()));
    (!lines.is_empty()).then_some((who, lines))
}

#[cfg(test)]
mod tests {
    use banyan_client::demo;

    use super::*;

    fn store() -> (Store, Id) {
        let seed = demo::seed(1.0e12);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (id, messages) in seed.messages {
            store.set_messages(&id, messages, None);
        }
        (store, seed.active)
    }

    #[test]
    fn a_visit_names_the_lead_and_the_subagent() {
        let (store, lead) = store();
        let child = store.children(&lead)[0].info.id.clone();
        let first = store.transcript(&child).unwrap().messages[0].id.clone();
        let place = Place { view: Some("review".into()), ..Place::message(child, first) };
        let visit = visit(place, 5.0, &store).unwrap();
        assert_eq!(visit.name(), "scout in Add passkey sign-in");
        assert!(visit.about(clock).starts_with("Review open · reading \u{201c}Search"), "{}", visit.about(clock));
        assert!(super::visit(Place::session("gone".into()), 5.0, &store).is_none());
    }

    #[test]
    fn the_preview_shows_what_was_read_and_its_neighbours() {
        let (store, lead) = store();
        let messages = &store.transcript(&lead).unwrap().messages;
        let first = around(messages, &Place::message(lead.clone(), messages[0].id.clone()));
        assert_eq!((first[0].who.as_str(), first[0].read), ("You", true));
        assert!(first.len() > 1 && first[1..].iter().all(|said| !said.read));
        let end = around(messages, &Place::session(lead.clone()));
        assert!(end.last().unwrap().read && end.len() == 2);
        assert!(around(messages, &Place::message(lead, "gone".into())).is_empty());
    }

    #[test]
    fn a_damaged_file_is_kept_and_a_good_one_comes_back() {
        let folder = std::env::temp_dir().join(format!("banyan-trail-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("native-trail.json");
        assert_eq!(load(Some(path.clone())), (Some(path.clone()), Recents::default()));
        let (store, lead) = store();
        let mut recents = Recents::default();
        recents.note(visit(Place::session(lead), 5.0, &store).unwrap(), &store);
        write(&path, &recents);
        assert_eq!(load(Some(path.clone())), (Some(path.clone()), recents));
        std::fs::write(&path, "{ not").unwrap();
        assert_eq!(load(Some(path.clone())), (Some(path.clone()), Recents::default()));
        assert_eq!(std::fs::read_to_string(folder.join("native-trail.json.damaged")).unwrap(), "{ not");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn long_text_is_cut_between_letters() {
        assert_eq!(cut("née à", 2), "né...");
        assert_eq!(cut("née", 3), "née");
    }
}
