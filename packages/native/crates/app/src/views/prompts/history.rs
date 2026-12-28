//! Past prompts: find one, read it whole, and use it again.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::prompts::history::{
    self as past, Entry, Excerpt, Files, Group as Prompt, Hit, How, Match, Record, Scope,
};
use banyan_client::{Change, Id};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Entity, FontWeight, HighlightStyle, Hsla, ListAlignment, ListState,
    SharedString, StyledText, Subscription, Task, Window, div, list, px,
};

use super::{Desk, DeskEvent, kit};
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "history",
    name: "History",
    about: "Every prompt you sent, with how it went. Search them and use one again.",
    group: super::Group::Next,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

/// Sessions fetched on one press, and messages for each.
const BATCH: usize = 4;
const PAGE: u32 = 100;
/// A burst of events makes one update of the list.
const SETTLE: Duration = Duration::from_millis(300);
/// Characters shown of a closed and of an opened prompt.
const PREVIEW: usize = 180;
const WHOLE: usize = 20_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Where {
    Session,
    Project,
    All,
}

/// What was fetched for a session that is not open. Kept here, since the store follows open ones only.
struct Fetched {
    entries: Vec<Entry>,
    older: Option<String>,
}

struct Shown {
    prompt: Prompt,
    excerpt: Excerpt,
}

struct View {
    desk: Entity<Desk>,
    state: Entity<AppState>,
    query: Entity<InputState>,
    files: Files,
    place: Where,
    matching: Match,
    handed: Vec<Record>,
    pins: Vec<Record>,
    fetched: HashMap<Id, Fetched>,
    shown: Arc<Vec<Shown>>,
    /// What the list on screen answers, so a new search starts at the top.
    asked: Option<(Where, Match, SharedString)>,
    open: HashSet<String>,
    list: ListState,
    /// The store changed since the list was made.
    stale: bool,
    work: Option<Task<()>>,
    fetching: Option<Task<()>>,
    problem: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search your prompts"));
        let subscriptions = vec![
            cx.subscribe(&query, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refresh(Duration::ZERO, cx);
                }
            }),
            cx.subscribe(&desk, |this, _, event, cx| match event {
                DeskEvent::Handed(text) => this.handed(text, cx),
                DeskEvent::Session => this.refresh(Duration::ZERO, cx),
                DeskEvent::Draft => {}
            }),
            cx.subscribe(&state, |this, _, signal, cx| {
                let changed = matches!(
                    signal,
                    Signal::Active
                        | Signal::Focus
                        | Signal::Connection
                        | Signal::Playhead
                        | Signal::Store(Change::Sessions | Change::Session(_) | Change::Transcript(_))
                );
                // Worked out when it is next drawn, so a closed desk costs nothing.
                if changed && !std::mem::replace(&mut this.stale, true) {
                    cx.notify();
                }
            }),
        ];
        let folders = desk.read(cx).folders(cx);
        let folder = if state.read(cx).demo.is_some() { folders.project } else { folders.shared };
        let mut this = Self {
            desk,
            state,
            query,
            files: Files::new(&folder),
            place: Where::Project,
            matching: Match::Close,
            handed: Vec::new(),
            pins: Vec::new(),
            fetched: HashMap::new(),
            shown: Arc::default(),
            asked: None,
            open: HashSet::new(),
            list: ListState::new(0, ListAlignment::Top, px(300.)),
            stale: false,
            work: None,
            fetching: None,
            problem: None,
            _subscriptions: subscriptions,
        };
        this.read_files(cx);
        this.refresh(Duration::ZERO, cx);
        this
    }

    fn read_files(&self, cx: &mut Context<Self>) {
        let files = self.files.clone();
        let read = cx.background_executor().spawn(async move { (files.records(), files.pinned()) });
        cx.spawn(async move |this, cx| {
            let (handed, pins) = read.await;
            this.update(cx, |this, cx| {
                match (handed, pins) {
                    (Ok(mut handed), Ok(pins)) => {
                        handed.append(&mut this.handed);
                        (this.handed, this.pins) = (handed, pins);
                    }
                    (Err(error), _) | (_, Err(error)) => {
                        this.problem = Some(format!("The kept prompts could not be read: {error}").into());
                    }
                }
                this.refresh(Duration::ZERO, cx);
            })
            .ok();
        })
        .detach();
    }

    fn handed(&mut self, text: &SharedString, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let session = state.shown().cloned();
        let info = session.as_ref().and_then(|id| state.store.session(id)).map(|known| &known.info);
        let record = Record {
            at: now(),
            text: text.to_string(),
            directory: state.directory.clone(),
            title: info.and_then(|info| info.title.clone()).unwrap_or_default(),
            session: session.map(|id| id.to_string()),
        };
        self.handed.push(record.clone());
        let files = self.files.clone();
        let write = cx.background_executor().spawn(async move { files.append(&record) });
        self.report(write, "The prompt was not kept in the history", cx);
        self.refresh(Duration::ZERO, cx);
    }

    fn report(&self, write: Task<std::io::Result<()>>, what: &'static str, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let Err(error) = write.await else { return };
            this.update(cx, |this, cx| {
                this.problem = Some(format!("{what}: {error}").into());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn scope(&self, cx: &Context<Self>) -> Scope {
        let state = self.state.read(cx);
        match self.place {
            Where::All => Scope::All,
            Where::Session => Scope::Session(state.active.clone()),
            Where::Project => Scope::Project {
                id: state
                    .active
                    .as_ref()
                    .and_then(|id| state.store.session(id))
                    .map(|known| known.info.project.clone())
                    .unwrap_or_default(),
                directory: state.directory.clone(),
            },
        }
    }

    /// Makes the list again from everything known, after `wait`.
    fn refresh(&mut self, wait: Duration, cx: &mut Context<Self>) {
        self.stale = false;
        self.work = Some(cx.spawn(async move |this, cx| {
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            let Ok(made) = this.update(cx, |this, cx| this.make(cx)) else { return };
            let (asked, shown) = made.await;
            this.update(cx, |this, cx| this.show(asked, shown, cx)).ok();
        }));
    }

    fn make(&self, cx: &Context<Self>) -> Task<((Where, Match, SharedString), Vec<Shown>)> {
        let state = self.state.read(cx);
        let store = &state.store;
        let mut entries = Vec::new();
        let mut known: HashSet<Id> = HashSet::new();
        for (id, transcript) in &store.transcripts {
            entries.extend(past::entries(store, id, &transcript.messages, state.playhead));
        }
        known.extend(entries.iter().filter_map(|entry| entry.message.clone()));
        let fetched = self.fetched.values().flat_map(|fetched| &fetched.entries);
        entries.extend(
            fetched
                .filter(|entry| state.playhead.is_none_or(|at| entry.at <= at))
                .filter(|entry| entry.message.as_ref().is_none_or(|id| !known.contains(id)))
                .cloned(),
        );
        entries.extend(self.handed.iter().map(|record| record.entry(store)));
        let pins: Vec<Entry> = self.pins.iter().map(|record| record.entry(store)).collect();
        let scope = self.scope(cx);
        let (place, matching, query) = (self.place, self.matching, self.query.read(cx).value());
        cx.background_executor().spawn(async move {
            let mut prompts = past::fold(entries, pins);
            prompts.retain(|prompt| prompt.entries.iter().any(|entry| scope.holds(entry)));
            let shown = past::search(&prompts, &query, matching)
                .into_iter()
                .map(|Hit { group, at }| {
                    let prompt = prompts[group].clone();
                    Shown { excerpt: past::excerpt(&prompt.text, at.as_ref(), PREVIEW), prompt }
                })
                .collect();
            ((place, matching, query), shown)
        })
    }

    fn show(&mut self, asked: (Where, Match, SharedString), shown: Vec<Shown>, cx: &mut Context<Self>) {
        let keys = |shown: &[Shown]| shown.iter().map(|shown| shown.prompt.key()).collect::<Vec<_>>();
        let asked = Some(asked);
        if self.asked == asked && keys(&self.shown) == keys(&shown) {
            self.list.remeasure();
        } else {
            let top = (self.asked == asked).then(|| self.list.logical_scroll_top());
            self.list.reset(shown.len());
            if let Some(top) = top {
                self.list.scroll_to(top);
            }
        }
        self.asked = asked;
        self.shown = Arc::new(shown);
        cx.notify();
    }

    /// Sessions whose prompts are not all here yet, most recent first: whole ones, then older pages.
    fn waiting(&self, cx: &Context<Self>) -> Vec<(Id, Option<String>)> {
        let state = self.state.read(cx);
        if state.api.is_none() {
            return Vec::new();
        }
        let scope = self.scope(cx);
        let mut whole = Vec::new();
        let mut older = Vec::new();
        for session in state.store.roots() {
            let info = &session.info;
            let inside = match &scope {
                Scope::All => true,
                Scope::Session(id) => id.as_ref() == Some(&info.id),
                Scope::Project { .. } => scope.holds(&Entry {
                    text: "".into(),
                    at: 0.,
                    message: None,
                    session: Some(info.id.clone()),
                    root: Some(info.id.clone()),
                    title: String::new(),
                    project: info.project.clone(),
                    directory: info.location.directory.clone(),
                    how: How::Unknown,
                    files: None,
                    attachments: 0,
                }),
            };
            if !inside {
                continue;
            }
            let open = state.store.transcript(&info.id).filter(|known| known.loaded);
            let cursor = match (self.fetched.get(&info.id), open) {
                (Some(fetched), _) => &fetched.older,
                (None, Some(open)) => &open.older,
                (None, None) => {
                    whole.push((info.id.clone(), None));
                    continue;
                }
            };
            if cursor.is_some() {
                older.push((info.id.clone(), cursor.clone()));
            }
        }
        whole.append(&mut older);
        whole
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.state.read(cx).api.clone() else { return };
        let batch: Vec<_> = self.waiting(cx).into_iter().take(BATCH).collect();
        if batch.is_empty() {
            return;
        }
        self.problem = None;
        self.fetching = Some(cx.spawn(async move |this, cx| {
            for (id, cursor) in batch {
                let answer = api.messages(&id, PAGE, cursor).await;
                let going = this.update(cx, |this, cx| match answer {
                    Ok(page) => {
                        let found = past::entries(&this.state.read(cx).store, &id, &page.items, None);
                        let kept =
                            this.fetched.entry(id).or_insert_with(|| Fetched { entries: Vec::new(), older: None });
                        kept.entries.extend(found);
                        kept.older = page.older;
                        this.refresh(Duration::ZERO, cx);
                        true
                    }
                    Err(error) => {
                        this.problem = Some(format!("More prompts could not be loaded: {error}").into());
                        false
                    }
                });
                if !going.unwrap_or(false) {
                    break;
                }
            }
            this.update(cx, |this, cx| {
                this.fetching = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn reuse(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| {
            let fresh = desk.text(cx).trim().is_empty();
            desk.add(text, window, cx);
            desk.say(if fresh { "It is in the draft." } else { "Added at the end of the draft." }, cx);
        });
    }

    fn pin(&mut self, ix: usize, cx: &mut Context<Self>) {
        let shown = self.shown.clone();
        let Some(Shown { prompt, .. }) = shown.get(ix) else { return };
        let Some(latest) = prompt.latest() else { return };
        let key = prompt.key();
        if prompt.pinned {
            self.pins.retain(|pin| past::key(&pin.text) != key);
        } else {
            self.pins.push(Record {
                at: latest.at,
                text: prompt.text.to_string(),
                directory: latest.directory.clone(),
                session: latest.session.as_ref().map(ToString::to_string),
                title: latest.title.clone(),
            });
        }
        let (files, pins) = (self.files.clone(), self.pins.clone());
        let write = cx.background_executor().spawn(async move { files.save_pinned(&pins) });
        self.report(write, "The pins were not saved", cx);
        self.refresh(Duration::ZERO, cx);
    }

    fn go_to(&self, session: &Id, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.open(session.clone(), cx));
    }

    fn place(&mut self, place: Where, cx: &mut Context<Self>) {
        self.place = place;
        self.refresh(Duration::ZERO, cx);
        cx.notify();
    }

    fn row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let shown = self.shown.clone();
        let Some(Shown { prompt, excerpt }) = shown.get(ix) else { return div().into_any_element() };
        let Some(latest) = prompt.latest() else { return div().into_any_element() };
        let p = Palette::of(cx);
        let key = prompt.key();
        let open = self.open.contains(&key);
        let text = prompt.text.clone();
        let head = h_flex()
            .id(("history-prompt", ix))
            .w_full()
            .min_w_0()
            .items_start()
            .gap_2()
            .px_2()
            .py(px(6.))
            .rounded(px(8.))
            .cursor_pointer()
            .tab_index(0)
            .hover(|row| row.bg(p.lifted))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.open.remove(&key) {
                    this.open.insert(key.clone());
                }
                this.list.remeasure_items(ix..ix + 1);
                cx.notify();
            }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        div().text_sm().line_clamp(if open { 1 } else { 2 }).text_ellipsis().child(marked(excerpt, p)),
                    )
                    .child(facts(prompt, latest, p)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .child(
                        Button::new(("history-use", ix))
                            .ghost()
                            .xsmall()
                            .icon(IconName::ArrowDown)
                            .tooltip("Use again: put it in the draft")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.reuse(&text, window, cx);
                            })),
                    )
                    .child(
                        Button::new(("history-pin", ix))
                            .ghost()
                            .xsmall()
                            .icon(if prompt.pinned { IconName::StarFill } else { IconName::Star })
                            .selected(prompt.pinned)
                            .tooltip(if prompt.pinned { "Take the pin off" } else { "Pin: keep it at the top" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.pin(ix, cx);
                            })),
                    ),
            );
        div()
            .w_full()
            .pb_1()
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if open { p.line_strong } else { p.line })
                    .bg(p.raised)
                    .child(head)
                    .when(open, |card| card.child(self.whole(ix, prompt, latest, p, cx))),
            )
            .into_any_element()
    }

    /// An opened prompt: all of it, what to do with it, and every time it was sent.
    fn whole(&self, ix: usize, prompt: &Prompt, latest: &Entry, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let full: SharedString = match prompt.text.char_indices().nth(WHOLE) {
            Some((end, _)) => {
                format!("{}\n\nToo long to show whole. Use again takes all of it.", &prompt.text[..end]).into()
            }
            None => prompt.text.to_string().into(),
        };
        let listed = |entry: &Entry, cx: &Context<Self>| {
            entry.session.clone().filter(|id| self.state.read(cx).store.session(id).is_some())
        };
        let (again, copy) = (prompt.text.clone(), prompt.text.clone());
        let sends = prompt.entries.iter().enumerate().take(20).map(|(send, entry)| {
            let session = listed(entry, cx);
            kit::row(("history-send", ix * 1000 + send), false, p)
                .when(session.is_none(), |row| row.cursor_default())
                .child(kit::small(past::ago(entry.at, now()), p).flex_none())
                .child(div().flex_1().min_w_0().truncate().child(title(entry)))
                .child(kit::tag(entry.how.label(), color(entry.how, p), p))
                .when_some(session, |row, id| row.on_click(cx.listener(move |this, _, _, cx| this.go_to(&id, cx))))
        });
        let sends: Vec<_> = sends.collect();
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .px_2()
            .pb_2()
            .child(kit::quote(full, p, cx).id(("history-text", ix)).max_h(px(260.)).overflow_y_scroll())
            .child(
                kit::bar()
                    .child(
                        Button::new(("history-again", ix))
                            .primary()
                            .small()
                            .label("Use again")
                            .on_click(cx.listener(move |this, _, window, cx| this.reuse(&again, window, cx))),
                    )
                    .children(listed(latest, cx).map(|id| {
                        Button::new(("history-open", ix))
                            .small()
                            .label("Open session")
                            .on_click(cx.listener(move |this, _, _, cx| this.go_to(&id, cx)))
                    }))
                    .child(Button::new(("history-copy", ix)).ghost().small().label("Copy").on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()));
                            this.desk.update(cx, |desk, cx| desk.say("Copied.", cx));
                        },
                    ))),
            )
            .when(sends.len() > 1, |all| {
                all.child(
                    v_flex().w_full().min_w_0().child(kit::small("Every time you sent it", p).pb_1()).children(sends),
                )
            })
            .into_any_element()
    }

    /// What was searched, in plain words, and the way to search more.
    fn reach(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let waiting = self.waiting(cx).len();
        let demo = self.state.read(cx).demo.is_some();
        let text = match (&self.problem, waiting) {
            (Some(problem), _) => problem.clone(),
            (None, _) if demo => "This is the demo. Only its own sessions are searched.".into(),
            (None, 0) => "Every session in the list is searched.".into(),
            (None, 1) => "Only sessions opened since the app started are searched. 1 has more to load.".into(),
            (None, more) => {
                format!("Only sessions opened since the app started are searched. {more} have more to load.").into()
            }
        };
        let failed = self.problem.is_some();
        h_flex()
            .flex_none()
            .gap_2()
            .child(kit::small(text, p).flex_1().min_w_0().when(failed, |text| text.text_color(p.coral)))
            .when(waiting > 0, |bar| {
                bar.child(
                    Button::new("history-more")
                        .xsmall()
                        .label("Load more")
                        .loading(self.fetching.is_some())
                        .disabled(self.fetching.is_some())
                        .tooltip("Fetch the most recent sessions that are not loaded, four at a time")
                        .on_click(cx.listener(|this, _, _, cx| this.fetch(cx))),
                )
            })
            .into_any_element()
    }
}

/// The preview, with the place that matched picked out.
fn marked(excerpt: &Excerpt, p: Palette) -> StyledText {
    let mark = |at: Range<usize>| {
        (
            at,
            HighlightStyle {
                background_color: Some(p.added),
                font_weight: Some(FontWeight::MEDIUM),
                ..Default::default()
            },
        )
    };
    StyledText::new(excerpt.text.clone()).with_highlights(excerpt.found.clone().filter(|at| !at.is_empty()).map(mark))
}

fn title(entry: &Entry) -> SharedString {
    if !entry.title.is_empty() {
        return entry.title.clone().into();
    }
    if entry.session.is_some() { "Untitled session" } else { "New session" }.into()
}

fn color(how: How, p: Palette) -> Hsla {
    match how {
        How::Finished => p.leaf,
        How::Failed => p.coral,
        How::Running => p.lime,
        How::Handed => p.sky,
        How::Stopped | How::Unknown => p.muted,
    }
}

fn facts(prompt: &Prompt, latest: &Entry, p: Palette) -> impl IntoElement {
    let plural = |number: usize, one: &str, many: &str| match number {
        1 => format!("1 {one}"),
        _ => format!("{number} {many}"),
    };
    let files = match latest.files {
        Some(0) => Some("No files edited".to_owned()),
        Some(files) => Some(plural(files, "file edited", "files edited")),
        None => None,
    };
    let times = prompt.entries.len();
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .gap_x_2()
        .gap_y(px(2.))
        .child(kit::small(latest.how.label(), p).text_color(color(latest.how, p)))
        .child(kit::small(past::ago(latest.at, now()), p))
        .child(kit::small(title(latest), p).min_w_0().max_w(px(220.)).truncate())
        .children(files.map(|files| kit::small(files, p)))
        .when(latest.attachments > 0, |row| {
            row.child(kit::small(plural(latest.attachments, "attachment", "attachments"), p))
        })
        .when(times > 1, |row| row.child(kit::tag(format!("Sent {times} times"), p.text, p)))
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.stale {
            self.refresh(SETTLE, cx);
        }
        let p = Palette::of(cx);
        let searching = !self.query.read(cx).value().trim().is_empty();
        let place = |id, label, place, cx: &mut Context<Self>| {
            Button::new(id)
                .ghost()
                .xsmall()
                .label(label)
                .selected(self.place == place)
                .on_click(cx.listener(move |this, _, _, cx| this.place(place, cx)))
        };
        let places = [
            place("history-session", "This session", Where::Session, cx),
            place("history-project", "This project", Where::Project, cx),
            place("history-all", "All", Where::All, cx),
        ];
        let exact = self.matching == Match::Exact;
        let body = if self.shown.is_empty() {
            let text = match self.place {
                _ if self.asked.is_none() => "Reading your prompts.",
                _ if searching && exact => "Nothing has exactly those words. Turn off Exact words to search loosely.",
                _ if searching => "Nothing matches. Try fewer words or a wider place to search.",
                Where::Session if self.state.read(cx).active.is_none() => {
                    "No session is open. Look in this project or in all of them."
                }
                Where::Session => "You have not sent a prompt in this session yet.",
                Where::Project => "No prompts from this project are loaded yet.",
                Where::All => "No prompts are loaded yet. Open a session, or load more.",
            };
            kit::empty(text, p).into_any_element()
        } else {
            list(self.list.clone(), cx.processor(|this, ix, _, cx| this.row(ix, cx)))
                .flex_1()
                .min_h_0()
                .w_full()
                .into_any_element()
        };
        kit::fixed()
            .child(Input::new(&self.query).small().cleanable(true).prefix(IconName::Search).flex_none())
            .child(
                kit::bar().gap_1().children(places).child(div().flex_1()).child(
                    Button::new("history-exact")
                        .ghost()
                        .xsmall()
                        .label("Exact words")
                        .selected(exact)
                        .tooltip("Find the search as it is written. Otherwise small typing slips are fine.")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.matching = if exact { Match::Close } else { Match::Exact };
                            this.refresh(Duration::ZERO, cx);
                            cx.notify();
                        })),
                ),
            )
            .child(body)
            .child(self.reach(p, cx))
    }
}
