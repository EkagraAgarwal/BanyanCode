//! One search box over every session: what was asked, said, thought, run, printed and changed.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use banyan_client::insight::case::Case;
use banyan_client::insight::search::{
    self, Found, Hit, Index, Kind, Order, Place, Query, Reading, SessionHits, Snippet, Step, has_filter, toggled,
};
use banyan_client::{Change, Id, Millis, Outcome};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme, ElementExt, Icon, IconName, Sizable, VirtualListScrollHandle, h_flex, v_flex, v_virtual_list,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Div, Entity, FontWeight, Global, HighlightStyle, Hsla, Pixels, ScrollStrategy,
    SharedString, Size, Stateful, StyledText, Subscription, Task, Window, div, px, size,
};
use indexmap::IndexMap;

use super::kit;
use super::study::Archive;
use crate::paint::mix;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::words;

/// Sessions fetched at first, and more with each press of the button.
const SESSIONS: usize = 50;
/// Steps shown under a session before "Show more".
const FEW: usize = 3;
const HEADING: f32 = 34.0;
const HIT: f32 = 46.0;
const MORE: f32 = 28.0;
/// How long the open session's changes gather before it is read again.
const SETTLE: Duration = Duration::from_millis(900);
const RECENT: usize = 8;

const EXAMPLES: &[(&str, &str)] = &[
    ("is:failed", "Steps that went wrong"),
    ("is:edit after:1d", "Changes of the last day"),
    ("tool:shell is:failed", "Commands that exited with an error"),
    ("is:thinking \"instead of\"", "Where an agent weighed two ways"),
    ("is:prompt", "Everything you asked"),
    ("cost:>0.10", "Steps of messages that cost more than 10 cents"),
];

const SYNTAX: &[(&str, &str)] = &[
    ("two words", "Both, best when close together"),
    ("\"two words\"", "Exactly that"),
    ("-word", "Leave out steps with it"),
    ("agent: tool: file: model:", "Part of a name is enough, * stands for anything"),
    ("is:", "failed, running, prompt, answer, thinking, read, edit, search, shell, check, web, agent"),
    ("after: before:", "A day like 2026-12-24, today, or an age like 3d or 2h"),
    ("cost:>0.10", "What the whole message cost. Single steps have no price."),
];

pub fn build(state: Entity<AppState>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Search::new(state, window, cx)).into()
}

/// What outlives the view: it is built again each time its tab is chosen.
#[derive(Clone, Default)]
struct Kept {
    text: String,
    recent: Vec<String>,
    shelf: Shelf,
}

type Shelf = IndexMap<Id, Arc<Index>>;

impl Global for Kept {}

struct Answer {
    indexes: Vec<Arc<Index>>,
    query: Query,
    found: Found,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Session(usize),
    Hit(usize, usize),
    More(usize, usize),
}

struct Search {
    state: Entity<AppState>,
    archive: Entity<Archive>,
    input: Entity<InputState>,
    /// Read sessions, newest first.
    shelf: Shelf,
    /// The open session as it is now. The archive only knows it as it was when fetched.
    open: Option<Arc<Index>>,
    limit: usize,
    order: Order,
    answer: Option<Arc<Answer>>,
    rows: Rc<Vec<Row>>,
    sizes: Rc<Vec<Size<Pixels>>>,
    unfolded: HashSet<Id>,
    /// Of the stage, as it was last drawn.
    width: f32,
    selected: usize,
    /// The agent and time of the chosen step, so it stays chosen while a running session adds more.
    picked: Option<(Id, Millis)>,
    scroll: VirtualListScrollHandle,
    stop: Arc<AtomicBool>,
    asking: Option<Task<()>>,
    /// Enter was pressed before the answer came, and means its first result.
    eager: bool,
    reading: Option<Task<()>>,
    following: Option<Task<()>>,
    /// The moment to reach in a transcript whose older messages still have to load.
    chase: Option<(Id, Millis)>,
    _subscriptions: Vec<Subscription>,
}

impl Search {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let archive = Archive::shared(&state, cx);
        let kept = cx.default_global::<Kept>().clone();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search every session, or paste a path or an error")
                .default_value(kept.text.clone())
        });
        let subscriptions = vec![
            cx.subscribe(&input, |this, _, event, cx| match event {
                InputEvent::Change => {
                    (this.selected, this.picked) = (0, None);
                    this.unfolded.clear();
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    this.ask(cx);
                }
                InputEvent::PressEnter { .. } if this.asking.is_some() => this.eager = true,
                InputEvent::PressEnter { .. } => this.open_selected(cx),
                _ => {}
            }),
            cx.observe(&archive, |this, _, cx| {
                this.read(cx);
                cx.notify();
            }),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active | Signal::Store(Change::Message { .. } | Change::Transcript(_)) => {
                    pursue(&this.state, &mut this.chase, cx);
                    this.follow(cx);
                }
                _ => {}
            }),
        ];
        let field = input.clone();
        window.defer(cx, move |window, cx| field.update(cx, |input, cx| input.focus(window, cx)));
        let mut this = Self {
            state,
            archive: archive.clone(),
            input,
            shelf: kept.shelf,
            open: None,
            limit: SESSIONS,
            order: Order::Best,
            answer: None,
            rows: Rc::default(),
            sizes: Rc::default(),
            unfolded: HashSet::new(),
            width: 640.0,
            selected: 0,
            picked: None,
            scroll: VirtualListScrollHandle::new(),
            stop: Arc::default(),
            asking: None,
            eager: false,
            reading: None,
            following: None,
            chase: None,
            _subscriptions: subscriptions,
        };
        // Loading may change the store at once in the demo, which must not happen while this is built.
        cx.defer(move |cx| archive.update(cx, |archive, cx| archive.load(SESSIONS, cx)));
        this.read(cx);
        this.follow(cx);
        this.ask(cx);
        this
    }

    fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    /// Indexes the sessions the archive has fetched since the last time.
    fn read(&mut self, cx: &mut Context<Self>) {
        if self.reading.is_some() {
            return;
        }
        let known = |id: &Id, case: &Arc<Case>| self.shelf.get(id).is_some_and(|index| Arc::ptr_eq(&index.case, case));
        let fresh: Vec<Arc<Case>> = self
            .archive
            .read(cx)
            .cases
            .iter()
            .filter(|(id, case)| !known(id, case))
            .map(|(_, case)| case.clone())
            .take(16)
            .collect();
        if fresh.is_empty() {
            return;
        }
        self.reading = Some(cx.spawn(async move |this, cx| {
            let indexes = cx
                .background_executor()
                .spawn(async move { fresh.into_iter().map(|case| Arc::new(Index::new(case))).collect::<Vec<_>>() })
                .await;
            this.update(cx, |this, cx| {
                for index in indexes {
                    if let Some(id) = index.root().map(|root| root.info.id.clone()) {
                        this.shelf.insert(id, index);
                    }
                }
                cx.default_global::<Kept>().shelf = this.shelf.clone();
                this.reading = None;
                this.ask(cx);
                this.read(cx);
            })
            .ok();
        }));
    }

    /// Reads the open session again once its changes have settled.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.following.is_some() {
            return;
        }
        self.following = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let Ok(Some((case, old))) = this.update(cx, |this, cx| {
                this.following = None;
                let state = this.state.read(cx);
                let id = state.active.clone()?;
                let old = this.shelf.get(&id).map(|index| index.case.clone());
                Some((Case::from_store(&state.store, &id)?, old))
            }) else {
                return;
            };
            let index = cx
                .background_executor()
                .spawn(async move {
                    let case = match old {
                        Some(old) => search::joined(&old, case),
                        None => case,
                    };
                    Arc::new(Index::new(Arc::new(case)))
                })
                .await;
            this.update(cx, |this, cx| {
                this.open = Some(index);
                this.ask(cx);
            })
            .ok();
        }));
    }

    fn indexes(&self) -> Vec<Arc<Index>> {
        let id = |index: &Arc<Index>| index.root().map(|root| root.info.id.clone());
        let open = self.open.as_ref().and_then(id);
        let others = self.shelf.iter().filter(|(id, _)| open.as_ref() != Some(*id)).map(|(_, index)| index.clone());
        self.open.iter().cloned().chain(others).collect()
    }

    /// Starts a search for what the box holds now. One that still runs is stopped.
    fn ask(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        cx.default_global::<Kept>().text = text.clone();
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::default();
        let (stop, indexes, order) = (self.stop.clone(), self.indexes(), self.order);
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move {
                    let query = Query::parse(&text, now(), utc_offset());
                    let found = search::search(&indexes, &query, order, now(), &stop)?;
                    Some(Answer { indexes, query, found })
                })
                .await;
            let Some(answer) = answer else { return };
            this.update(cx, |this, cx| {
                this.answer = Some(Arc::new(answer));
                this.asking = None;
                this.lay_out(cx);
                if std::mem::take(&mut this.eager) {
                    this.open_selected(cx);
                }
            })
            .ok();
        }));
    }

    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        if let Some(answer) = self.answer.as_ref().filter(|answer| !answer.query.is_empty()) {
            let few = if answer.found.sessions.len() < 3 { FEW * 4 } else { FEW };
            for (ix, session) in answer.found.sessions.iter().enumerate() {
                let open = root_id(answer, session).is_some_and(|id| self.unfolded.contains(&id));
                let shown = if open { session.hits.len() } else { session.hits.len().min(few) };
                rows.push(Row::Session(ix));
                rows.extend((0..shown).map(|hit| Row::Hit(ix, hit)));
                let left = session.total - shown;
                if left > 0 {
                    rows.push(Row::More(ix, left));
                }
            }
        }
        let height = |row: &Row| match row {
            Row::Session(_) => HEADING,
            Row::Hit(..) => HIT,
            Row::More(..) => MORE,
        };
        self.sizes = Rc::new(rows.iter().map(|row| size(px(0.), px(height(row)))).collect());
        self.rows = Rc::new(rows);
        if let Some(picked) = &self.picked
            && let Some(row) = (0..self.rows.len()).find(|&row| self.identity(row).as_ref() == Some(picked))
        {
            self.selected = row;
        }
        if !matches!(self.rows.get(self.selected), Some(Row::Hit(..))) {
            self.selected = self.rows.iter().position(|row| matches!(row, Row::Hit(..))).unwrap_or(0);
        }
        cx.notify();
    }

    fn identity(&self, row: usize) -> Option<(Id, Millis)> {
        let answer = self.answer.as_ref()?;
        let &Row::Hit(session, hit) = self.rows.get(row)? else { return None };
        let session = answer.found.sessions.get(session)?;
        let index = &answer.indexes[session.index];
        let step = session.hits.get(hit)?.step;
        Some((index.session(step)?.info.id.clone(), index.steps[step].at))
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let hits: Vec<usize> = (0..self.rows.len()).filter(|&ix| matches!(self.rows[ix], Row::Hit(..))).collect();
        let Some(at) = hits.iter().position(|&ix| ix == self.selected) else { return };
        self.selected = hits[at.saturating_add_signed(by).min(hits.len() - 1)];
        self.picked = self.identity(self.selected);
        // The heading above the first hit comes back into view with it.
        let shown = if at == 0 && by < 0 { 0 } else { self.selected };
        self.scroll.scroll_to_item(shown, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(&Row::Hit(session, hit)) = self.rows.get(self.selected) {
            self.open_hit(session, hit, cx);
        }
    }

    fn open_hit(&mut self, session: usize, hit: usize, cx: &mut Context<Self>) {
        let Some(answer) = self.answer.clone() else { return };
        let Some(session) = answer.found.sessions.get(session) else { return };
        let Some(hit) = session.hits.get(hit) else { return };
        let index = &answer.indexes[session.index];
        let (Some(root), Some(record)) = (index.root(), index.session(hit.step)) else { return };
        self.remember(cx);
        self.chase = jump(&self.state, &root.info.id, &record.info.id, index.steps[hit.step].ready, cx);
    }

    fn remember(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        if text.is_empty() {
            return;
        }
        let recent = &mut cx.default_global::<Kept>().recent;
        recent.retain(|known| *known != text);
        recent.insert(0, text);
        recent.truncate(RECENT);
    }

    fn fill(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        (self.selected, self.picked) = (0, None);
        self.unfolded.clear();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.ask(cx);
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        self.limit += SESSIONS;
        let limit = self.limit;
        self.archive.update(cx, |archive, cx| archive.load(limit, cx));
        cx.notify();
    }

    /// How much was searched, and what is missing from it.
    fn status(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let archive = self.archive.read(cx);
        let known = self.state.read(cx).store.roots().len();
        let searched = self.answer.as_ref().map_or(0, |answer| answer.indexes.len());
        let mut parts = Vec::new();
        match &self.answer {
            Some(answer) if !answer.query.is_empty() => {
                let found = &answer.found;
                parts.push(format!("{} in {}", count(found.steps, "step"), count(found.sessions.len(), "session")));
                parts.push(format!("{searched} searched"));
            }
            _ => parts.push(format!("{} ready to search", count(searched, "session"))),
        }
        let coming = archive.waiting + archive.cases.len().saturating_sub(self.shelf.len());
        if coming > 0 {
            parts.push(format!("{coming} still loading"));
        }
        if archive.failed > 0 {
            parts.push(format!("{} could not be read", archive.failed));
        }
        let cut = self.shelf.values().filter(|index| index.case.is_partial()).count();
        let more = known.saturating_sub(searched) > 0 && coming == 0;
        h_flex()
            .h(px(24.))
            .gap_2()
            .text_xs()
            .text_color(p.muted)
            .child(div().min_w_0().truncate().child(parts.join(" · ")))
            .when(cut > 0, |bar| {
                bar.child(
                    div()
                        .id("search-cut")
                        .flex_none()
                        .text_color(p.amber)
                        .child(format!("{cut} cut short"))
                        .tooltip(tip("Only the newest 800 messages of an agent are searched.")),
                )
            })
            .when(more, |bar| {
                bar.child(
                    Button::new("search-more")
                        .ghost()
                        .xsmall()
                        .label(format!("Load more of {known}"))
                        .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("search-order")
                    .ghost()
                    .xsmall()
                    .icon(IconName::SortDescending)
                    .label(if self.order == Order::Best { "Best match" } else { "Newest" })
                    .tooltip("Change the order")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.order = if this.order == Order::Best { Order::Newest } else { Order::Best };
                        this.ask(cx);
                    })),
            )
    }

    /// Which agents, tools and files the steps are in. Each one narrows the search.
    fn facets(&self, answer: &Answer, low: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let found = &answer.found;
        let groups =
            [("Agents", "agent", &found.agents), ("Tools", "tool", &found.tools), ("Files", "file", &found.files)];
        if low {
            let few: Vec<_> = groups
                .into_iter()
                .flat_map(|(_, key, names)| names.iter().take(4).map(move |name| (key, name)))
                .map(|(key, (name, steps))| self.facet(key, name, *steps, p, cx))
                .collect();
            return h_flex()
                .id("search-facets")
                .flex_none()
                .gap_1()
                .overflow_x_scroll()
                .children(few)
                .into_any_element();
        }
        let mut rows = v_flex().flex_none().gap_1();
        for (label, key, names) in groups.into_iter().filter(|(_, _, names)| !names.is_empty()) {
            let chips: Vec<_> =
                names.iter().take(10).map(|(name, steps)| self.facet(key, name, *steps, p, cx)).collect();
            rows = rows.child(
                h_flex()
                    .id(SharedString::from(format!("search-facets-{key}")))
                    .h(px(24.))
                    .gap_1()
                    .overflow_x_scroll()
                    .child(div().w(px(48.)).flex_none().text_xs().text_color(p.faint).child(label))
                    .children(chips),
            );
        }
        rows.into_any_element()
    }

    fn facet(
        &self,
        key: &'static str,
        name: &Arc<str>,
        steps: usize,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let on = has_filter(&self.text(cx), key, name);
        let short = if key == "file" { words::file_name(name) } else { name.to_string() };
        let told = format!("{name}: {}", count(steps, "step"));
        let value = name.clone();
        h_flex()
            .id(SharedString::from(format!("facet-{key}-{name}")))
            .role(gpui_kit::Role::Button)
            .aria_label(format!("{key} {told}"))
            .aria_selected(on)
            .tab_index(0)
            .flex_none()
            .max_w(px(180.))
            .h(px(22.))
            .px_2()
            .gap_1()
            .rounded(px(6.))
            .border_1()
            .border_color(if on { p.lime } else { p.line })
            .when(on, |chip| chip.bg(p.lifted))
            .text_xs()
            .cursor_pointer()
            .hover(|chip| chip.bg(p.lifted))
            .focus_visible(|chip| chip.border_color(p.lime))
            .child(div().min_w_0().truncate().child(short))
            .child(div().flex_none().text_color(p.faint).child(kit::count(steps as f64)))
            .tooltip(tip(told))
            .on_click(cx.listener(move |this, _, window, cx| {
                let text = toggled(&this.text(cx), key, &value);
                this.fill(text, window, cx);
            }))
    }

    fn row(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (Some(answer), Some(&row)) = (self.answer.clone(), self.rows.get(ix)) else {
            return div().into_any_element();
        };
        match row {
            Row::Session(session) => self.heading(&answer, session, p, cx),
            Row::Hit(session, hit) => self.hit(&answer, ix, session, hit, p, cx),
            Row::More(session, left) => {
                let id = root_id(&answer, &answer.found.sessions[session]);
                let hits = &answer.found.sessions[session];
                let folded = id.as_ref().is_some_and(|id| !self.unfolded.contains(id));
                let text = if folded {
                    format!("Show {} more", left.min(hits.hits.len().saturating_sub(FEW)).max(1))
                } else {
                    format!("{left} more. Add a word or a filter to reach them.")
                };
                h_flex()
                    .id(("search-unfold", ix))
                    .h_full()
                    .pl(px(24.))
                    .text_xs()
                    .text_color(if folded { p.sky } else { p.faint })
                    .when(folded, |row| {
                        row.role(gpui_kit::Role::Button)
                            .aria_label(text.clone())
                            .tab_index(0)
                            .cursor_pointer()
                            .hover(|row| row.text_color(p.text))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.unfolded.extend(id.clone());
                                this.lay_out(cx);
                            }))
                    })
                    .child(text.clone())
                    .into_any_element()
            }
        }
    }

    fn heading(&self, answer: &Answer, ix: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let session = &answer.found.sessions[ix];
        let Some(root) = answer.indexes[session.index].root() else { return div().into_any_element() };
        let id = root.info.id.clone();
        let open = self.state.read(cx).active.as_ref() == Some(&id);
        let title: SharedString = root.title().to_owned().into();
        let shown = marked(answer.indexes[session.index].title(&answer.query), p);
        let mut detail = count(session.total, "step");
        if session.scattered {
            detail = format!("words in different steps · {detail}");
        }
        let failed = root.info.outcome == Some(Outcome::Failed);
        h_flex()
            .id(SharedString::from(format!("search-session-{id}")))
            .role(gpui_kit::Role::Button)
            .aria_label(format!("Open {title}"))
            .tab_index(0)
            .size_full()
            .px_2()
            .gap_2()
            .items_end()
            .pb_1()
            .cursor_pointer()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .hover(|title| title.text_color(p.sky))
                    .child(shown),
            )
            .when(open, |row| row.child(div().flex_none().text_xs().text_color(p.lime).child("Open")))
            .when(failed, |row| row.child(div().flex_none().text_xs().text_color(p.coral).child("Failed")))
            .child(div().flex_1())
            .child(div().flex_none().text_xs().text_color(p.faint).child(detail))
            .child(
                div()
                    .w(px(58.))
                    .flex_none()
                    .text_right()
                    .text_xs()
                    .text_color(p.faint)
                    .child(ago(root.info.time.updated)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.remember(cx);
                this.state.update(cx, |state, cx| {
                    state.open(id.clone(), cx);
                    state.seek(None, cx);
                });
            }))
            .into_any_element()
    }

    fn hit(
        &self,
        answer: &Answer,
        row: usize,
        session: usize,
        ix: usize,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let index = &answer.indexes[answer.found.sessions[session].index];
        let Some(hit) = answer.found.sessions[session].hits.get(ix) else { return div().into_any_element() };
        let (Some(step), Some(record)) = (index.steps.get(hit.step), index.session(hit.step)) else {
            return div().into_any_element();
        };
        let (label, color) = named(index, hit, step, p);
        let place = index.place(hit.doc);
        let part = match place {
            Some(Place::Diff) => "in the diff",
            Some(Place::Output) => "in the output",
            _ => "",
        };
        // On a narrow stage the step's name needs that room.
        let part = if self.width < 440.0 { "" } else { part };
        let code = matches!(place, Some(Place::Diff | Place::Output | Place::Input));
        let snippet = index.snippet(hit.doc, &answer.query, self.room(code));
        let glimpse = (place == Some(Place::Input)).then(|| index.glimpse(hit.step)).flatten();
        let glimpse = glimpse.map(|line| {
            let color = if line.starts_with('+') { p.leaf } else { p.coral };
            div().min_w_0().truncate().text_color(color).child(line.to_owned())
        });
        let selected = row == self.selected;
        v_flex()
            .id(("search-hit", row))
            .role(gpui_kit::Role::Button)
            .aria_label(format!("{label}, {}", snippet.text))
            .tab_index(0)
            .size_full()
            .justify_center()
            .pl_2()
            .pr_2()
            .rounded(px(6.))
            .border_1()
            .border_color(if selected { p.line_strong } else { gpui_kit::transparent_black() })
            .cursor_pointer()
            .hover(|row| row.bg(p.lifted))
            .focus_visible(|row| row.bg(p.lifted))
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child(kit::dot(color))
                    .child(div().min_w_0().truncate().text_color(p.text).child(label))
                    .when(step.failed, |line| line.child(div().flex_none().text_color(p.coral).child("failed")))
                    .when(step.live, |line| line.child(div().flex_none().text_color(p.lime).child("running")))
                    .when(!part.is_empty(), |line| line.child(div().flex_none().text_color(p.faint).child(part)))
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(120.))
                            .truncate()
                            .text_color(p.faint)
                            .child(record.agent().to_owned()),
                    )
                    .child(div().w(px(58.)).flex_none().text_right().text_color(p.faint).child(ago(step.at))),
            )
            .child(
                h_flex()
                    .pl(px(15.))
                    .w_full()
                    .gap_3()
                    .text_size(px(12.5))
                    .text_color(p.muted)
                    .when(code, |line| line.font_family(cx.theme().mono_font_family.clone()).text_size(px(12.)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .when(glimpse.is_some(), |text| text.flex_none().max_w(px(self.width * 0.6)))
                            .child(marked(snippet, p)),
                    )
                    .children(glimpse),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                (this.selected, this.picked) = (row, this.identity(row));
                this.open_hit(session, ix, cx);
            }))
            .into_any_element()
    }

    /// Characters that fit on a row, so the match is not cut off on a narrow stage.
    fn room(&self, code: bool) -> usize {
        ((self.width - 50.0) / if code { 7.4 } else { 6.8 }).clamp(30.0, 200.0) as usize
    }

    /// What to show before anything is typed.
    fn start(&self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let recent = cx.default_global::<Kept>().recent.clone();
        let line = |key: String, left: SharedString, right: &'static str, cx: &mut Context<Self>| {
            let text = left.to_string();
            kit::row(SharedString::from(format!("search-start-{key}")), left.clone(), p)
                .focus_visible(|row| row.bg(p.lifted))
                .child(
                    div()
                        .when(!right.is_empty(), |cell| cell.w(px(190.)).flex_none())
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(left),
                )
                .child(div().min_w_0().truncate().text_xs().text_color(p.muted).child(right))
                .on_click(cx.listener(move |this, _, window, cx| this.fill(text.clone(), window, cx)))
        };
        let recent_rows: Vec<_> = recent
            .into_iter()
            .enumerate()
            .map(|(ix, text)| line(format!("recent-{ix}"), text.into(), "", cx))
            .collect();
        let example_rows: Vec<_> = EXAMPLES
            .iter()
            .enumerate()
            .map(|(ix, (text, about))| line(format!("example-{ix}"), (*text).into(), about, cx))
            .collect();
        let mono = cx.theme().mono_font_family.clone();
        v_flex()
            .id("search-start")
            .size_full()
            .overflow_y_scroll()
            .gap_4()
            .when(!recent_rows.is_empty(), |page| {
                page.child(v_flex().child(heading("Recent searches", p)).children(recent_rows))
            })
            .child(v_flex().child(heading("Try one", p)).children(example_rows))
            .child(v_flex().child(heading("What you can type", p)).children(SYNTAX.iter().map(|(text, about)| {
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .items_start()
                    .text_xs()
                    .child(div().w(px(190.)).flex_none().font_family(mono.clone()).child(*text))
                    .child(div().flex_1().min_w_0().text_color(p.muted).child(*about))
            })))
    }
}

/// Goes to a moment of an agent in any session. A subagent of a session that was never opened is
/// not in the store yet, so its lead opens first. Keep the answer and hand it to [`pursue`].
pub(super) fn jump(
    state: &Entity<AppState>,
    root: &Id,
    session: &Id,
    at: Option<Millis>,
    cx: &mut App,
) -> Option<(Id, Millis)> {
    state.update(cx, |state, cx| {
        if state.active.as_ref() != Some(root) {
            state.open(root.clone(), cx);
        }
        state.focus_on(Some(session.clone()), cx);
        state.seek(at, cx);
    });
    let mut chase = at.map(|at| (session.clone(), at));
    pursue(state, &mut chase, cx);
    chase
}

/// Loads older messages until the moment that was asked for is among them.
pub(super) fn pursue(entity: &Entity<AppState>, chase: &mut Option<(Id, Millis)>, cx: &mut App) {
    let Some((id, at)) = chase.clone() else { return };
    let state = entity.read(cx);
    if state.playhead != Some(at) || state.shown() != Some(&id) {
        *chase = None;
        return;
    }
    let Some(transcript) = state.store.transcript(&id) else { return };
    let Some(oldest) = transcript.messages.first().map(|message| message.time.created) else { return };
    if transcript.older.is_none() || oldest <= at {
        *chase = None;
        return;
    }
    let state = entity.clone();
    cx.defer(move |cx| state.update(cx, |state, cx| state.load_older(&id, cx)));
}

/// Like the kit's, but it also wraps on the narrowest stage.
pub(super) fn quiet(text: impl Into<SharedString>, p: Palette) -> Div {
    h_flex().size_full().p_4().child(div().w_full().text_center().text_sm().text_color(p.muted).child(text.into()))
}

fn heading(text: &'static str, p: Palette) -> Div {
    div().px_2().pb_1().text_xs().font_weight(FontWeight::MEDIUM).text_color(p.faint).child(text)
}

fn root_id(answer: &Answer, session: &SessionHits) -> Option<Id> {
    answer.indexes.get(session.index)?.root().map(|root| root.info.id.clone())
}

fn named(index: &Index, hit: &Hit, step: &Step, p: Palette) -> (String, Hsla) {
    match step.kind {
        Kind::Title if step.record == 0 => ("Session title".into(), p.muted),
        Kind::Title => ("Task of this agent".into(), p.moss),
        // A subagent's prompt was written by its lead.
        Kind::Prompt if step.record == 0 => ("You asked".into(), p.accent),
        Kind::Prompt => ("Was asked".into(), p.accent),
        Kind::Answer => ("Answered".into(), p.lime),
        Kind::Thinking => ("Thought".into(), p.faint),
        Kind::Note => {
            (if step.failed { "Model error" } else { "Note" }.into(), if step.failed { p.coral } else { p.muted })
        }
        Kind::Tool(kind) => (index.tool(hit.step).map_or_else(|| "Ran a command".into(), words::action), p.tool(kind)),
    }
}

fn marked(snippet: Snippet, p: Palette) -> StyledText {
    let style =
        HighlightStyle { color: Some(p.text), background_color: Some(mix(p.bg, p.lime, 0.28)), ..Default::default() };
    StyledText::new(snippet.text).with_highlights(snippet.marks.into_iter().map(|mark| (mark, style)))
}

pub(super) fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

pub(super) fn count(number: usize, name: &str) -> String {
    if number == 1 { format!("1 {name}") } else { format!("{number} {name}s") }
}

pub(super) fn ago(then: Millis) -> String {
    let minutes = ((now() - then) / 60_000.0).max(0.0) as u64;
    match minutes {
        0 => "now".into(),
        1..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        _ => format!("{}d ago", minutes / 1440),
    }
}

/// Local time minus UTC, so a date means the user's day. The standard library only knows UTC.
#[cfg(windows)]
pub(super) fn utc_offset() -> Millis {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToLocalFileTime(utc: *const u64, local: *mut u64) -> i32;
    }
    // Windows counts 100 ns ticks from 1601.
    let utc = (now() as i64 + 11_644_473_600_000) as u64 * 10_000;
    let mut local = utc;
    // SAFETY: both pointers are to live, aligned values of the size FILETIME has.
    let converted = unsafe { FileTimeToLocalFileTime(&utc, &mut local) };
    if converted == 0 { 0.0 } else { ((local as i64 - utc as i64) / 10_000) as Millis }
}

#[cfg(unix)]
pub(super) fn utc_offset() -> Millis {
    #[repr(C)]
    struct Tm {
        fields: [i32; 9],
        offset: core::ffi::c_long,
        zone: *const u8,
    }
    // Every file that asks for the offset has its own copy of the struct.
    #[allow(clashing_extern_declarations)]
    unsafe extern "C" {
        fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let time = (now() / 1000.0) as i64;
    let mut out = Tm { fields: [0; 9], offset: 0, zone: std::ptr::null() };
    // SAFETY: `Tm` matches the layout of `struct tm` on Linux and macOS.
    let filled = unsafe { localtime_r(&time, &mut out) };
    if filled.is_null() { 0.0 } else { out.offset as Millis * 1000.0 }
}

impl Render for Search {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let low = window.viewport_size().height < px(700.);
        let answer = self.answer.clone();
        let typed = answer.as_ref().is_some_and(|answer| !answer.query.is_empty());
        let problems = answer.as_ref().map(|answer| answer.query.problems.clone()).unwrap_or_default();
        let reading = answer.as_ref().and_then(|answer| answer.query.reading).map(|reading| match reading {
            Reading::Path => "Read as a file path: steps that touch or mention that file.",
            Reading::Message => "Read as a pasted message: steps with most of its words. Numbers do not have to match.",
        });
        let nothing = typed && self.rows.is_empty();
        let body = if nothing {
            let filters = self.text(cx).contains(':');
            let text = if self.shelf.is_empty() && self.open.is_none() {
                "The sessions are still loading."
            } else if filters {
                "No step matches. Try without one of the filters."
            } else {
                "No step matches. Try fewer words, or part of a word."
            };
            quiet(text, p).into_any_element()
        } else if typed {
            v_virtual_list(cx.entity(), "search-rows", self.sizes.clone(), move |this, range, _, cx| {
                range.map(|ix| this.row(ix, p, cx)).collect()
            })
            .track_scroll(&self.scroll)
            .into_any_element()
        } else {
            self.start(p, cx).into_any_element()
        };
        let view = cx.weak_entity();
        v_flex()
            .size_full()
            .on_prepaint(move |bounds, _, cx| {
                let width = f32::from(bounds.size.width) - 32.0;
                view.update(cx, |this, cx| {
                    if (this.width - width).abs() > 1.0 {
                        this.width = width;
                        cx.notify();
                    }
                })
                .ok();
            })
            .p_4()
            .pt_3()
            .gap_2()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.text(cx).is_empty() {
                    return cx.propagate();
                }
                this.remember(cx);
                this.fill(String::new(), window, cx);
            }))
            .child(
                Input::new(&self.input)
                    .aria_label("Search every session")
                    .prefix(Icon::new(IconName::Search).small().text_color(p.faint))
                    .cleanable(true),
            )
            .child(self.status(p, cx))
            .children(problems.into_iter().map(|problem| div().text_xs().text_color(p.amber).child(problem)))
            .children(reading.map(|reading| div().text_xs().text_color(p.sky).child(reading)))
            .children(answer.map(|answer| self.facets(&answer, low, p, cx)))
            .child(div().flex_1().min_h_0().pt_1().child(body))
    }
}
