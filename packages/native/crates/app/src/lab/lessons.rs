//! Shared lessons: errors one agent solved, offered to the next one that meets them.

mod card;

use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;
use std::time::Duration;

use banyan_client::lab::lessons::{self as logic, Book, Lesson, Report, Trail};
use banyan_client::{Change, Id, Millis};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, IconName, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, ListAlignment, ListState, SharedString, Subscription, Task,
    WeakEntity, Window, div, list, px,
};
use rustc_hash::FxHashMap;

use super::{Badge, Feature, Lab, Nudge, Running, Tone};
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::words;

const ID: &str = "lessons";
const DAY: Millis = 86_400_000.0;
/// Streaming text arrives many times a second and teaches nothing until a tool ends.
const SETTLE: Duration = Duration::from_millis(400);
/// Older sessions read per click, so one click does not ask the service for everything.
const PAGE: usize = 20;
const MEASURE: f32 = 920.;

pub const FEATURE: Feature = Feature {
    id: ID,
    name: "Shared lessons",
    about: "When an agent hits an error that another agent already solved, offers it the fix. Keeps what your agents learned.",
    icon: "lightbulb",
    key: "alt-l",
    start,
};

fn start(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut App) -> Running {
    let view = cx.new(|cx| Lessons::new(state, lab, window, cx));
    Running::new(view, |view, _| Some(Badge { count: view.report.matches.len(), tone: Tone::Info }))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Solved,
    Open,
    Told,
    Pinned,
}

impl Filter {
    const ALL: [(Self, &'static str); 5] = [
        (Self::All, "All"),
        (Self::Solved, "Solved"),
        (Self::Open, "Open"),
        (Self::Told, "Told"),
        (Self::Pinned, "Pinned"),
    ];

    fn takes(self, lesson: &Lesson) -> bool {
        match self {
            Self::All => true,
            Self::Solved => lesson.solved(),
            Self::Open => !lesson.solved(),
            Self::Told => lesson.told(),
            Self::Pinned => lesson.pinned,
        }
    }
}

struct Editing {
    key: String,
    input: Entity<InputState>,
    _subscription: Subscription,
}

pub struct Lessons {
    state: Entity<AppState>,
    lab: WeakEntity<Lab>,
    trails: FxHashMap<Id, Trail>,
    /// Sessions whose transcript changed since the last look.
    stale: HashSet<Id>,
    report: Rc<Report>,
    /// The lessons that pass the filter and the search, by their place in the report.
    shown: Rc<Vec<usize>>,
    book: Book,
    /// Saving before the file was read would lose what is in it.
    loaded: bool,
    filter: Filter,
    search: Entity<InputState>,
    editing: Option<Editing>,
    /// The lesson whose line was copied last.
    copied: Option<String>,
    offered: BTreeSet<String>,
    list: ListState,
    look: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Lessons {
    fn new(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search errors, fixes and agents"));
        super::focus_with(ID, search.read(cx).focus_handle(cx), cx);
        let subscriptions = vec![
            cx.subscribe(&state, |this, state, signal, cx| match signal {
                Signal::Store(
                    Change::Session(id)
                    | Change::Transcript(id)
                    | Change::Inbox(id)
                    | Change::Message { session: id, .. },
                ) => {
                    this.stale.insert(id.clone());
                    this.settle(cx);
                }
                Signal::Store(Change::Sessions) | Signal::Playhead => {
                    this.stale.extend(state.read(cx).store.transcripts.keys().cloned());
                    this.settle(cx);
                }
                _ => {}
            }),
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.arrange(cx);
                }
            }),
        ];
        let stale = state.read(cx).store.transcripts.keys().cloned().collect();
        let mut this = Self {
            state,
            lab,
            trails: FxHashMap::default(),
            stale,
            report: Rc::default(),
            shown: Rc::default(),
            book: Book::default(),
            loaded: false,
            filter: Filter::default(),
            search,
            editing: None,
            copied: None,
            offered: BTreeSet::new(),
            list: ListState::new(1, ListAlignment::Top, px(600.)),
            look: None,
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this.settle(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let read = cx.background_executor().spawn(async {
            let path = super::file(ID)?;
            match std::fs::read_to_string(path) {
                Ok(text) => Some(serde_json::from_str::<Book>(&text).ok()),
                Err(_) => Some(Some(Book::default())),
            }
        });
        cx.spawn(async move |this, cx| {
            let read = read.await.flatten();
            this.update(cx, |this, cx| {
                match read {
                    Some(book) => {
                        this.book = book;
                        this.loaded = true;
                    }
                    None => this.state.update(cx, |state, cx| {
                        state.notice("Your pinned lessons could not be read. New ones will not be saved.", cx);
                    }),
                }
                this.settle(cx);
            })
            .ok();
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        let Some(path) = super::file(ID).filter(|_| self.loaded) else { return };
        let text = serde_json::to_string_pretty(&self.book).unwrap_or_default();
        let write = cx.background_executor().spawn(async move { std::fs::write(path, text) });
        let state = self.state.downgrade();
        cx.spawn(async move |_, cx| {
            if let Err(error) = write.await {
                state.update(cx, |state, cx| state.notice(format!("The lesson was not saved: {error}"), cx)).ok();
            }
        })
        .detach();
    }

    /// Looks again once the current burst of events is over.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.look.is_some() {
            return;
        }
        self.look = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update(cx, |this, cx| {
                this.look = None;
                this.refresh(cx);
            })
            .ok();
        }));
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let moment = state.moment();
        for id in self.stale.drain() {
            self.trails.insert(id.clone(), logic::trail(&state.store, &id, moment));
        }
        self.trails.retain(|id, _| state.store.sessions.contains_key(id));
        let mut report = logic::report(&state.store, &self.trails, &self.book, moment - DAY);
        // The past cannot be told anything.
        if !state.is_live() {
            report.matches.clear();
        }
        if report != *self.report {
            self.report = Rc::new(report);
            self.arrange(cx);
        }
        self.offer(cx);
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_string();
        let lessons = self.report.lessons.iter().enumerate();
        let shown: Vec<usize> = lessons
            .filter(|(_, lesson)| self.filter.takes(lesson) && lesson.matches(&query))
            .map(|(ix, _)| ix)
            .collect();
        // One more row for the notes under the last card.
        let rows = shown.len() + 1;
        if rows == self.list.item_count() {
            self.list.remeasure();
        } else {
            self.list.reset(rows);
        }
        self.shown = Rc::new(shown);
        cx.notify();
    }

    /// Puts the best match of every stuck agent above the stage and takes back the ones that are over.
    fn offer(&mut self, cx: &mut Context<Self>) {
        let mut seen = HashSet::new();
        let nudges: Vec<Nudge> = self
            .report
            .matches
            .iter()
            .filter(|found| seen.insert(found.session.clone()))
            .filter_map(|found| {
                let lesson = self.report.lessons.iter().find(|lesson| lesson.key == found.lesson)?;
                Some(Nudge {
                    key: format!("{ID}:{}:{}", found.session, found.lesson),
                    feature: ID,
                    tone: Tone::Info,
                    text: format!(
                        "\"{}\" hit an error that \"{}\" solved {}.",
                        found.title,
                        found.solver,
                        ago(found.solved, now())
                    )
                    .into(),
                    session: found.session.clone(),
                    steer: Some(lesson.steer().into()),
                })
            })
            .collect();
        let keys: BTreeSet<String> = nudges.iter().map(|nudge| nudge.key.clone()).collect();
        let over: Vec<String> = self.offered.difference(&keys).cloned().collect();
        self.offered = keys;
        self.lab
            .update(cx, |lab, cx| {
                for key in over {
                    lab.withdraw(&key, cx);
                }
                for nudge in nudges {
                    lab.offer(nudge, cx);
                }
            })
            .ok();
    }

    fn lesson(&self, key: &str) -> Option<&Lesson> {
        self.report.lessons.iter().find(|lesson| lesson.key == key)
    }

    fn tell(&mut self, key: &str, session: &Id, cx: &mut Context<Self>) {
        let Some(text) = self.lesson(key).map(Lesson::steer) else { return };
        self.state.update(cx, |state, cx| state.steer(session, text, cx));
    }

    fn copy(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(rule) = self.lesson(key).map(Lesson::rule) else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(rule));
        self.copied = Some(key.to_owned());
        cx.notify();
    }

    fn pin(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(lesson) = self.lesson(key).cloned() else { return };
        if lesson.pinned {
            self.book.kept.remove(key);
        } else {
            self.book.keep(&lesson);
        }
        self.save(cx);
    }

    fn throw(&mut self, key: &str, cx: &mut Context<Self>) {
        self.book.throw(key);
        self.save(cx);
    }

    fn bring_back(&mut self, cx: &mut Context<Self>) {
        self.book.thrown.clear();
        self.save(cx);
    }

    fn edit(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(worked) = self.lesson(key).map(Lesson::worked) else { return };
        let input =
            cx.new(|cx| InputState::new(window, cx).default_value(worked).placeholder("What works, in your own words"));
        let subscription = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.keep_edit(cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.editing = Some(Editing { key: key.to_owned(), input, _subscription: subscription });
        self.list.remeasure();
        cx.notify();
    }

    fn keep_edit(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else { return };
        let text = editing.input.read(cx).value().to_string();
        if let Some(lesson) = self.lesson(&editing.key).cloned() {
            self.book.advise(&lesson, &text);
        }
        self.list.remeasure();
        self.save(cx);
        cx.notify();
    }

    fn drop_edit(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.list.remeasure();
        cx.notify();
    }

    /// Sessions the service has whose steps were never fetched, newest first.
    fn unread(&self, cx: &App) -> Vec<Id> {
        let state = self.state.read(cx);
        if state.api.is_none() {
            return Vec::new();
        }
        let roots = state.store.roots().into_iter().map(|session| session.info.id.clone());
        roots.filter(|id| state.store.transcript(id).is_none_or(|known| !known.loaded)).collect()
    }

    fn read_more(&mut self, cx: &mut Context<Self>) {
        let unread = self.unread(cx);
        self.state.update(cx, |state, cx| {
            for id in unread.into_iter().take(PAGE) {
                state.watch(id, cx);
            }
        });
    }

    fn header(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.state.read(cx).is_live();
        let filters = Filter::ALL.into_iter().filter_map(|(filter, label)| {
            let count = self.report.lessons.iter().filter(|lesson| filter.takes(lesson)).count();
            let on = self.filter == filter;
            // An empty filter is only noise, unless it is the one in use.
            (count > 0 || on || filter == Filter::All).then(|| {
                Button::new(SharedString::from(format!("lessons-filter-{label}")))
                    .ghost()
                    .small()
                    .label(format!("{label} {count}"))
                    .selected(on)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.filter = filter;
                        this.arrange(cx);
                    }))
            })
        });
        v_flex().flex_none().w_full().items_center().px_5().pt_4().pb_3().border_b_1().border_color(p.line).child(
            v_flex()
                .w_full()
                .max_w(px(MEASURE))
                .gap_3()
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().text_lg().font_semibold().child("Shared lessons"))
                        .child(div().text_sm().text_color(p.muted).child(headline(&self.report)))
                        .when(!live, |title| {
                            title.child(
                                div()
                                    .text_sm()
                                    .text_color(p.amber)
                                    .child("You are looking at the past, so nobody can be told anything now."),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_3()
                        .child(
                            div().w(px(260.)).child(
                                Input::new(&self.search)
                                    .small()
                                    .prefix(Icon::new(IconName::Search).small())
                                    .cleanable(true),
                            ),
                        )
                        .child(h_flex().gap_1().children(filters)),
                ),
        )
    }

    /// What the cards leave out, so nobody has to guess.
    fn notes(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let alone = self.report.alone;
        let unread = self.unread(cx).len();
        let line = |text: String| div().flex_1().min_w_0().text_sm().text_color(p.faint).child(text);
        let mut notes = v_flex().w_full().max_w(px(MEASURE)).gap_2().pt_1().pb_4();
        if alone > 0 {
            notes = notes.child(line(match alone {
                1 => "1 more error was met by one agent and is not solved yet.".into(),
                count => format!("{count} more errors were met by one agent each and are not solved yet."),
            }));
        }
        if self.report.thrown > 0 {
            let count = self.report.thrown;
            notes = notes.child(
                h_flex().gap_2().child(line(format!("{count} thrown away."))).child(
                    Button::new("lessons-bring-back")
                        .ghost()
                        .xsmall()
                        .label("Bring back")
                        .on_click(cx.listener(|this, _, _, cx| this.bring_back(cx))),
                ),
            );
        }
        if unread > 0 {
            let next = unread.min(PAGE);
            notes = notes.child(
                h_flex()
                    .gap_2()
                    .child(line(format!("{unread} older sessions are not read yet. They may hold more lessons.")))
                    .child(
                        Button::new("lessons-read-more")
                            .outline()
                            .xsmall()
                            .label(format!("Read {next} more"))
                            .on_click(cx.listener(|this, _, _, cx| this.read_more(cx))),
                    ),
            );
        }
        notes.into_any_element()
    }

    fn empty(&self, p: Palette) -> impl IntoElement {
        let (title, text) = if self.report.lessons.is_empty() {
            (
                "No lessons yet",
                "When an agent gets past an error, the way out is kept here. The next agent that meets the same error can be told at once.",
            )
        } else {
            ("Nothing matches", "Try another word or show all lessons.")
        };
        v_flex()
            .w_full()
            .items_center()
            .py(px(72.))
            .gap_2()
            .child(Icon::empty().path("icons/lightbulb.svg").size(px(28.)).text_color(p.faint))
            .child(div().text_sm().font_semibold().child(title))
            .child(div().max_w(px(380.)).text_center().text_sm().text_color(p.muted).child(text))
    }
}

impl Render for Lessons {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let view = cx.entity();
        let rows = list(self.list.clone(), move |ix, _, cx| {
            view.update(cx, |this, cx| {
                let p = Palette::of(cx);
                let row = match this.shown.get(ix).and_then(|&at| this.report.lessons.get(at)).cloned() {
                    Some(lesson) => this.card(&lesson, p, cx),
                    None => v_flex()
                        .w_full()
                        .items_center()
                        .when(this.shown.is_empty(), |notes| notes.child(this.empty(p)))
                        .child(this.notes(p, cx))
                        .into_any_element(),
                };
                div().w_full().flex().justify_center().px_5().pt_3().child(row).into_any_element()
            })
        });
        v_flex()
            .id("lessons")
            .size_full()
            .bg(Palette::sheer(p.bg, cx))
            .text_color(p.text)
            .child(self.header(p, cx))
            .child(rows.flex_1().min_h_0())
    }
}

/// The running total under the title.
fn headline(report: &Report) -> String {
    let lessons = match report.lessons.len() {
        0 => "No lessons yet.".to_owned(),
        1 => "1 lesson.".to_owned(),
        count => format!("{count} lessons."),
    };
    if report.repeats == 0 {
        return format!("{lessons} No agent paid for a known mistake in the last 24 hours.");
    }
    let times = if report.repeats == 1 { "once".to_owned() } else { format!("{} times", report.repeats) };
    format!(
        "{lessons} Agents paid again for a known mistake {times} in the last 24 hours, about {}.",
        price(report.repeat_time, report.repeat_cost)
    )
}

/// "1m 52s and $0.06". Leaves out money the server did not report.
fn price(time: Millis, cost: f64) -> String {
    let time = words::duration(time.max(1_000.0));
    if cost < 0.005 { time } else { format!("{time} and ${cost:.2}") }
}

fn ago(at: Millis, now: Millis) -> String {
    let minutes = ((now - at) / 60_000.0).max(0.0) as u64;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        _ => format!("{}d ago", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_total_says_only_what_was_counted() {
        let mut report = Report { lessons: Vec::new(), ..Default::default() };
        assert_eq!(headline(&report), "No lessons yet. No agent paid for a known mistake in the last 24 hours.");
        report.repeats = 3;
        report.repeat_time = 660_000.0;
        assert!(headline(&report).ends_with("a known mistake 3 times in the last 24 hours, about 11m 00s."));
        assert_eq!(price(112_000.0, 0.061), "1m 52s and $0.06");
        assert_eq!((ago(0.0, 30_000.0), ago(0.0, 7_300_000.0)), ("just now".into(), "2h ago".into()));
    }
}
