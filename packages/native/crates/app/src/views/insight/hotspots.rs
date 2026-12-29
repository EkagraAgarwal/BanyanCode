//! Files across sessions: how often they change, what goes with them and what did not last.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::insight::case::Case;
use banyan_client::insight::hotspots::{
    self, Act, Cell, ENOUGH, Missing, Pair, Rewrite, Spot, Stop, Trace, Trend, View, Visit, day_and_month, level, share,
};
use banyan_client::{Change, Id, Millis};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ElementExt, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Div, Entity, FontWeight, Hsla, SharedString, Stateful, Subscription, Task,
    Window, div, px, uniform_list,
};
use rustc_hash::FxHashMap;

use super::kit;
use super::study::{Archive, Study};
use crate::paint::mix;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::words;

const SESSIONS: usize = 50;
const ROW: f32 = 28.0;
const STOP: f32 = 30.0;
const PAIR: f32 = 46.0;
const REWRITE: f32 = 64.0;
/// Changes of the open session gather this long before the counts follow.
const SETTLE: Duration = Duration::from_millis(400);
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

pub fn build(state: Entity<AppState>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Hotspots::new(state, cx)).into()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Files,
    Pairs,
    Rewrites,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shade {
    Edits,
    Reads,
    Failed,
}

impl Shade {
    const ALL: [(Self, &'static str); 3] =
        [(Self::Edits, "Changes"), (Self::Reads, "Reads"), (Self::Failed, "Failed checks")];

    fn of(self, cell: &Cell) -> u32 {
        match self {
            Self::Edits => cell.edits,
            Self::Reads => cell.reads,
            Self::Failed => cell.failed,
        }
    }

    fn color(self, p: Palette) -> Hsla {
        match self {
            Self::Edits => p.leaf,
            Self::Reads => p.sky,
            Self::Failed => p.coral,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sort {
    Sessions,
    Changes,
    Failed,
    ReadOnly,
    Last,
}

/// Columns of the grid and the days each one stands for.
const RANGES: [(&str, usize, usize); 3] = [("2 weeks", 14, 1), ("4 weeks", 28, 1), ("3 months", 13, 7)];

#[derive(Clone, Debug, PartialEq)]
enum Chosen {
    File(String),
    Pair(String, String),
}

struct Answer {
    /// Sessions of the project on show.
    traces: Vec<Arc<Trace>>,
    /// Every project with its folder name, the most recently used first.
    projects: Vec<(String, String)>,
    project: String,
    view: View,
    spots: Vec<Spot>,
    pairs: Vec<Pair>,
    rewrites: Vec<Rewrite>,
    missing: Vec<Missing>,
}

type Shelf = FxHashMap<Id, (Arc<Case>, Option<Arc<Trace>>)>;

struct Hotspots {
    state: Entity<AppState>,
    archive: Entity<Archive>,
    /// The open session as far as the playhead.
    open: Entity<Study<Option<Arc<Trace>>>>,
    /// The open session as it was when last seen live.
    live: Option<Arc<Trace>>,
    shelf: Shelf,
    answer: Option<Arc<Answer>>,
    run: Option<Task<()>>,
    stale: bool,
    limit: usize,
    tab: Tab,
    shade: Shade,
    sort: Sort,
    range: usize,
    folders: bool,
    /// Chosen by the user. Otherwise the project of the open session shows.
    project: Option<String>,
    chosen: Option<Chosen>,
    order: Rc<Vec<usize>>,
    stops: Rc<Vec<Stop>>,
    width: f32,
    chase: Option<(Id, Millis)>,
    _subscriptions: Vec<Subscription>,
}

impl Hotspots {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let archive = Archive::shared(&state, cx);
        let open = Study::new(state.clone(), cx, |case, _| Trace::new(&case).map(Arc::new));
        let subscriptions = vec![
            cx.observe(&archive, |this, _, cx| this.refresh(cx)),
            cx.observe(&open, |this, _, cx| this.refresh(cx)),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active => this.refresh(cx),
                Signal::Store(Change::Transcript(_)) => kit::pursue(&this.state, &mut this.chase, cx),
                _ => {}
            }),
        ];
        let shared = archive.clone();
        cx.defer(move |cx| shared.update(cx, |archive, cx| archive.load(SESSIONS, cx)));
        let mut this = Self {
            state,
            archive,
            open,
            live: None,
            shelf: Shelf::default(),
            answer: None,
            run: None,
            stale: false,
            limit: SESSIONS,
            tab: Tab::Files,
            shade: Shade::Edits,
            sort: Sort::Sessions,
            range: 0,
            folders: false,
            project: None,
            chosen: None,
            order: Rc::default(),
            stops: Rc::default(),
            width: 640.0,
            chase: None,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this
    }

    /// Works everything out again in the background. A change during a run starts one more.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.run.is_some() {
            self.stale = true;
            return;
        }
        self.stale = false;
        let open = self.open.read(cx).answer.as_ref().and_then(|answer| (**answer).clone());
        if self.state.read(cx).is_live() && open.is_some() {
            self.live = open.clone();
        }
        let shelf: Shelf = self
            .archive
            .read(cx)
            .cases
            .iter()
            .map(|(id, case)| {
                let known = self.shelf.get(id).filter(|(known, _)| Arc::ptr_eq(known, case));
                (id.clone(), known.cloned().unwrap_or_else(|| (case.clone(), None)))
            })
            .collect();
        let live = self.live.clone();
        let (_, columns, days) = RANGES[self.range];
        let view = View { now: now(), offset: words::local_offset(now()), columns, days, folders: self.folders };
        let project = self.project.clone();
        self.run = Some(cx.spawn(async move |this, cx| {
            let (shelf, answer) =
                cx.background_executor().spawn(async move { work(shelf, live, open, project, view) }).await;
            let again = this.update(cx, |this, cx| {
                this.shelf = shelf;
                this.answer = Some(Arc::new(answer));
                this.lay_out(cx);
                this.stale
            });
            if again.unwrap_or(false) {
                cx.background_executor().timer(SETTLE).await;
            }
            this.update(cx, |this, cx| {
                this.run = None;
                if this.stale {
                    this.refresh(cx);
                }
            })
            .ok();
        }));
    }

    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let Some(answer) = self.answer.clone() else { return };
        let mut order: Vec<usize> = (0..answer.spots.len()).collect();
        let worth = |ix: usize| {
            let spot = &answer.spots[ix];
            match self.sort {
                Sort::Sessions => spot.changed_by as f64,
                Sort::Changes => f64::from(spot.edits),
                Sort::Failed => f64::from(spot.failed),
                Sort::ReadOnly => f64::from(spot.idle_reads),
                Sort::Last => spot.last,
            }
        };
        // Stable, so files that tie stay with the busiest first.
        order.sort_by(|a, b| worth(*b).total_cmp(&worth(*a)));
        self.order = Rc::new(order);
        self.stops = Rc::new(match &self.chosen {
            None => Vec::new(),
            Some(Chosen::File(path)) => hotspots::stops(&answer.traces, path, answer.view.folders),
            Some(Chosen::Pair(a, b)) => both(&answer, a, b),
        });
        cx.notify();
    }

    fn choose(&mut self, chosen: Chosen, cx: &mut Context<Self>) {
        self.chosen = (self.chosen.as_ref() != Some(&chosen)).then_some(chosen);
        self.lay_out(cx);
    }

    fn go(&mut self, trace: usize, visit: usize, cx: &mut Context<Self>) {
        let Some(answer) = self.answer.clone() else { return };
        let Some(trace) = answer.traces.get(trace) else { return };
        let Some(visit) = trace.visits.get(visit) else { return };
        self.chase = kit::go_to(&self.state, &trace.root, &visit.session, Some(visit.ready), cx);
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        self.limit += SESSIONS;
        let limit = self.limit;
        self.archive.update(cx, |archive, cx| archive.load(limit, cx));
        cx.notify();
    }

    fn tabs(&self, answer: &Answer, p: Palette, cx: &mut Context<Self>) -> Div {
        let entries = [
            (Tab::Files, "Files", answer.spots.len()),
            (Tab::Pairs, "Change together", answer.pairs.len()),
            (Tab::Rewrites, "Rewritten soon", answer.rewrites.len()),
        ];
        h_flex().flex_none().flex_wrap().gap_1().children(entries.into_iter().map(|(tab, name, number)| {
            Button::new(name)
                .small()
                .ghost()
                .selected(self.tab == tab)
                .label(name)
                .child(div().text_xs().text_color(p.faint).child(number.to_string()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    this.chosen = None;
                    this.lay_out(cx);
                }))
        }))
    }

    /// How many sessions the counts rest on, and what they show.
    fn status(&self, answer: &Answer, p: Palette, cx: &mut Context<Self>) -> Div {
        let archive = self.archive.read(cx);
        let known = self.state.read(cx).store.roots().len();
        let changed = answer.traces.iter().filter(|trace| trace.visits.iter().any(|v| v.act == Act::Edit)).count();
        let folder = answer.projects.iter().find(|(id, _)| *id == answer.project).map(|(_, folder)| folder.as_str());
        let read =
            format!("{} {}", folder.unwrap_or_default(), if answer.traces.len() == 1 { "session" } else { "sessions" });
        let mut parts = vec![format!("{} {} read, {changed} of them changed files", answer.traces.len(), read.trim())];
        if archive.waiting > 0 {
            parts.push(format!("{} still loading", archive.waiting));
        }
        if archive.failed > 0 {
            parts.push(format!("{} could not be read", archive.failed));
        }
        let cut = answer.traces.iter().filter(|trace| trace.partial).count();
        let more = known > archive.cases.len() && archive.waiting == 0;
        let projects = answer.projects.clone();
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_2()
            .gap_y_1()
            .text_xs()
            .text_color(p.muted)
            .when(projects.len() > 1, |bar| {
                bar.children(projects.into_iter().take(6).map(|(id, folder)| {
                    let on = id == answer.project;
                    Button::new(SharedString::from(format!("hot-project-{id}")))
                        .xsmall()
                        .ghost()
                        .selected(on)
                        .label(folder)
                        .tooltip("Show the files of this project")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.project = Some(id.clone());
                            this.chosen = None;
                            this.refresh(cx);
                        }))
                }))
            })
            .child(div().child(parts.join(" · ")))
            .when(cut > 0, |bar| {
                bar.child(
                    div()
                        .id("hot-cut")
                        .text_color(p.amber)
                        .child(format!("{cut} cut short"))
                        .tooltip(tip("Only the newest steps of these sessions are loaded, so their counts are low.")),
                )
            })
            .when(more, |bar| {
                bar.child(
                    Button::new("hot-more")
                        .ghost()
                        .xsmall()
                        .label(format!("Load more of {known}"))
                        .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
                )
            })
    }

    /// What usually goes with a file that the open session changed, and is not there.
    fn reminders(&self, answer: &Answer, p: Palette, cx: &mut Context<Self>) -> Div {
        let narrow = self.width < 440.0;
        let shown = if narrow { 1 } else { 3 };
        v_flex().flex_none().gap_1().children(answer.missing.iter().take(shown).enumerate().map(|(ix, one)| {
            let (changed, absent) = (words::file_name(&one.changed), words::file_name(&one.absent));
            let chosen = Chosen::File(one.absent.clone());
            let full = format!("This session changed {changed} but not {absent}, and they usually change together.");
            let text = if narrow { format!("{absent} usually changes with {changed}") } else { full.clone() };
            kit::row(("hot-missing", ix), full.clone(), p)
                .w_full()
                .bg(p.lifted)
                .border_1()
                .border_color(p.line)
                .focus_visible(|row| row.border_color(p.lime))
                .child(kit::dot(p.amber))
                .child(div().flex_1().min_w_0().truncate().text_sm().child(text))
                .child(
                    div().flex_none().text_xs().text_color(p.muted).child(format!("{} of {} before", one.both, one.of)),
                )
                .tooltip(tip(format!(
                    "{full}\n{} was changed too in {} that changed {}.",
                    one.absent,
                    share(one.both, one.of),
                    one.changed
                )))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = Tab::Files;
                    this.folders = false;
                    this.choose(chosen.clone(), cx);
                }))
        }))
    }

    fn controls(&self, answer: &Answer, cx: &mut Context<Self>) -> Div {
        let grid = Look::new(self.width, answer.view.columns).grid;
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .child(h_flex().gap_1().children(RANGES.iter().enumerate().map(|(ix, (name, ..))| {
                Button::new(*name).xsmall().ghost().selected(self.range == ix).label(*name).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.range = ix;
                        this.refresh(cx);
                    },
                ))
            })))
            .child(h_flex().gap_1().children(Shade::ALL.into_iter().filter(|_| grid).map(|(shade, name)| {
                Button::new(SharedString::from(format!("shade-{name}")))
                    .xsmall()
                    .ghost()
                    .selected(self.shade == shade)
                    .label(name)
                    .tooltip("What the squares count")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.shade = shade;
                        cx.notify();
                    }))
            })))
            .child(
                Button::new("hot-folders")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Folder)
                    .label("By folder")
                    .selected(self.folders)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.folders = !this.folders;
                        this.chosen = None;
                        this.refresh(cx);
                    })),
            )
    }

    fn files(&self, answer: &Arc<Answer>, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if answer.spots.is_empty() {
            let text = if answer.traces.iter().all(|trace| trace.visits.is_empty()) {
                "No session here has read or changed a file yet."
            } else {
                "No file was touched in this time. Try a longer one."
            };
            return quiet(text, p).into_any_element();
        }
        let look = Look::new(self.width, answer.view.columns);
        let most = answer
            .spots
            .iter()
            .flat_map(|spot| spot.cells.iter().map(|cell| self.shade.of(cell)))
            .max()
            .unwrap_or_default();
        let answer = answer.clone();
        let list = uniform_list(
            "hot-files",
            self.order.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|at| answer.spots.get(*this.order.get(at)?))
                    .map(|spot| this.file(spot, &answer, look, most, p, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .min_h_0();
        v_flex().size_full().child(self.head(look, p, cx)).child(list).into_any_element()
    }

    fn head(&self, look: Look, p: Palette, cx: &mut Context<Self>) -> Div {
        let Some(answer) = &self.answer else { return div() };
        let view = answer.view;
        let sorts = [
            (Sort::Sessions, "Sessions", "Sessions that changed it", true),
            (Sort::Changes, "Changes", "Edits and writes, all sessions together", true),
            (Sort::Failed, "Failed", "Checks that failed within 10 minutes after a change to it", look.failed),
            (Sort::ReadOnly, "Read only", "Reads in sessions that then left it as it was", look.wide),
            (Sort::Last, "Last", "When it was last read or changed", true),
        ];
        let name = if self.folders { "Folder" } else { "File" };
        h_flex()
            .h(px(24.))
            .flex_none()
            .w_full()
            .px_2()
            .gap_2()
            .text_xs()
            .text_color(p.faint)
            .child(div().flex_1().min_w_0().child(name))
            .when(look.grid, |head| {
                let every = if view.days > 1 { 4 } else { 7 };
                head.child(h_flex().flex_none().w(px(look.grid_width(view.columns))).children(
                    hotspots::labels(view.columns, every).map(|columns| {
                        let (day, month) = day_and_month(view.start(columns.start), view.offset);
                        let wide = columns.len() > 2;
                        div()
                            .w(px(columns.len() as f32 * look.step))
                            .flex_none()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .when(wide, |label| label.child(format!("{day} {}", month_name(month))))
                    }),
                ))
            })
            .children(sorts.into_iter().filter(|(.., shown)| *shown).map(|(sort, name, about, _)| {
                let on = self.sort == sort;
                div()
                    .id(name)
                    .role(gpui_kit::Role::Button)
                    .aria_label(format!("Sort by {name}"))
                    .tab_index(0)
                    .w(px(if sort == Sort::Last { LAST } else { NUMBER }))
                    .flex_none()
                    .text_right()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(on, |head| head.text_color(p.text).font_weight(FontWeight::MEDIUM))
                    .hover(|head| head.text_color(p.text))
                    .focus_visible(|head| head.text_color(p.lime))
                    .child(name)
                    .tooltip(tip(about))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sort = sort;
                        this.lay_out(cx);
                    }))
            }))
    }

    fn file(
        &self,
        spot: &Spot,
        answer: &Answer,
        look: Look,
        most: u32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let chosen = Chosen::File(spot.path.clone());
        let on = self.chosen.as_ref() == Some(&chosen);
        let color = self.shade.color(p);
        let number = |value: usize, tone: Hsla| {
            div()
                .w(px(NUMBER))
                .flex_none()
                .text_right()
                .text_color(if value == 0 { p.faint } else { tone })
                .child(value.to_string())
        };
        let trend = spot.trend.filter(|_| look.wide).map(|trend| match trend {
            Trend::Rising => ("rising", p.amber),
            Trend::Falling => ("falling", p.moss),
            Trend::Steady => ("steady", p.faint),
        });
        kit::row(SharedString::from(format!("hot-{}", spot.path)), spot.path.clone(), p)
            .h(px(ROW))
            .w_full()
            .text_xs()
            .when(on, |row| row.bg(p.lifted))
            .focus_visible(|row| row.bg(p.lifted))
            .child(
                h_flex()
                    .id("name")
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(named(&spot.path, self.folders, p))
                    .children(trend.map(|(name, tone)| div().flex_none().text_color(tone).child(name)))
                    .tooltip(tip(about(spot))),
            )
            .when(look.grid, |row| {
                let view = answer.view;
                row.child(h_flex().flex_none().children(spot.cells.iter().enumerate().map(|(ix, cell)| {
                    let shade = [0.0, 0.3, 0.52, 0.76, 1.0][level(self.shade.of(cell), most)];
                    let fill = if shade == 0.0 { p.line } else { mix(p.bg, color, shade) };
                    div()
                        .id(("cell", ix))
                        .w(px(look.step))
                        .flex_none()
                        .child(div().h(px(14.)).w(px(look.step - 2.0)).rounded(p.corners.small).bg(fill))
                        .when(*cell != Cell::default(), |square| square.tooltip(tip(told(cell, view, ix))))
                })))
            })
            .child(number(spot.changed_by, p.text))
            .child(number(spot.edits as usize, p.text))
            .when(look.failed, |row| row.child(number(spot.failed as usize, p.coral)))
            .when(look.wide, |row| row.child(number(spot.idle_reads as usize, p.sky)))
            .child(div().w(px(LAST)).flex_none().text_right().text_color(p.muted).child(ago(spot.last)))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(chosen.clone(), cx)))
    }

    fn pairs(&self, answer: &Arc<Answer>, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if answer.pairs.is_empty() {
            let text = "No two files have changed together in two or more sessions and more often than chance. \
                        This gets better as more sessions are read.";
            return quiet(text, p).into_any_element();
        }
        let shared = answer.clone();
        let list = uniform_list(
            "hot-pairs",
            answer.pairs.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range.filter_map(|ix| shared.pairs.get(ix)).map(|pair| this.pair(pair, p, cx)).collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .min_h_0();
        let sessions = answer.traces.iter().filter(|trace| trace.visits.iter().any(|v| v.act == Act::Edit)).count();
        let few = if sessions < ENOUGH * 2 { " Few sessions, so read this as a hint." } else { "" };
        let text = format!(
            "Changed in the same sessions more often than chance. All loaded sessions count, except ones that changed more than {} files.{few}",
            hotspots::SWEEP
        );
        v_flex().size_full().gap_2().child(kit::note(text, p).text_xs()).child(list).into_any_element()
    }

    fn pair(&self, pair: &Pair, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let chosen = Chosen::Pair(pair.a.clone(), pair.b.clone());
        let on = self.chosen.as_ref() == Some(&chosen);
        let (a, b) = (short(&pair.a, self.folders), short(&pair.b, self.folders));
        let detail = format!("{a} changed in {}, {b} in {}", pair.a_total, pair.b_total);
        kit::row(SharedString::from(format!("pair-{}-{}", pair.a, pair.b)), format!("{a} and {b}"), p)
            .h(px(PAIR))
            .w_full()
            .when(on, |row| row.bg(p.lifted))
            .focus_visible(|row| row.bg(p.lifted))
            .child(
                v_flex()
                    .id("names")
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(div().min_w_0().truncate().child(a.clone()))
                            .child(div().flex_none().text_color(p.faint).child("+"))
                            .child(div().min_w_0().truncate().child(b.clone())),
                    )
                    .child(div().truncate().text_xs().text_color(p.muted).child(detail))
                    .tooltip(tip(format!("{}\n{}", pair.a, pair.b))),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(p.leaf)
                    .child(format!("together in {}", count(pair.both, "session"))),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.choose(chosen.clone(), cx)))
    }

    fn rewrites(&self, answer: &Arc<Answer>, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if answer.rewrites.is_empty() {
            let text = "No session changed lines that another one had written in the three days before.";
            return quiet(text, p).into_any_element();
        }
        let shared = answer.clone();
        let list = uniform_list(
            "hot-rewrites",
            answer.rewrites.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|ix| Some(this.rewrite(ix, shared.rewrites.get(ix)?, &shared, p, cx)))
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .min_h_0();
        let text = "Lines one session wrote and a later one changed within three days. Matched by their text.";
        v_flex().size_full().gap_2().child(kit::note(text, p).text_xs()).child(list).into_any_element()
    }

    fn rewrite(&self, ix: usize, one: &Rewrite, answer: &Answer, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let (before, after) = (one.before, one.after);
        let end = |at: (usize, usize), verb: &'static str, cx: &mut Context<Self>| {
            let title = answer.traces[at.0].title.clone();
            h_flex()
                .id(verb)
                .role(gpui_kit::Role::Button)
                .aria_label(format!("{verb} in {title}"))
                .tab_index(0)
                .min_w_0()
                .gap_1()
                .cursor_pointer()
                .hover(|link| link.text_color(p.text))
                .focus_visible(|link| link.text_color(p.lime))
                .child(div().flex_none().text_color(p.faint).child(verb))
                .child(div().min_w_0().truncate().child(title.clone()))
                .tooltip(tip(format!("Go to this change in {title}")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.go(at.0, at.1, cx);
                }))
        };
        kit::row(("rewrite", ix), format!("{}: {}", one.path, count(one.lines, "line")), p)
            .h(px(REWRITE))
            .w_full()
            .focus_visible(|row| row.bg(p.lifted))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(named(&one.path, false, p))
                            .child(div().flex_none().text_color(p.amber).child(count(one.lines, "line")))
                            .child(div().flex_1())
                            .child(div().flex_none().text_color(p.muted).child(format!("after {}", gap(one.gap)))),
                    )
                    .child(mono(cx).truncate().text_color(p.coral).child(one.sample.clone()))
                    .child(
                        h_flex()
                            .gap_3()
                            .text_color(p.muted)
                            .child(end(before, "Written", cx))
                            .child(end(after, "Changed", cx)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.go(after.0, after.1, cx)))
    }

    /// The sessions behind the chosen row, each a way back to what happened.
    fn detail(&self, answer: &Arc<Answer>, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (title, about) = match self.chosen.as_ref()? {
            Chosen::File(path) => {
                let changed = self.stops.iter().filter(|stop| stop.edits > 0).count();
                let read = self.stops.len() - changed;
                let mut parts = vec![format!("changed by {}", count(changed, "session"))];
                if read > 0 {
                    parts.push(format!("only read by {read}"));
                }
                (path.clone(), parts.join(", "))
            }
            Chosen::Pair(a, b) => {
                let title = format!("{} + {}", short(a, self.folders), short(b, self.folders));
                (title, format!("changed together in {}", count(self.stops.len(), "session")))
            }
        };
        let shared = answer.clone();
        let rows = self.stops.len();
        let list = uniform_list(
            "hot-stops",
            rows,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let stops = this.stops.clone();
                range.filter_map(|ix| this.stop(stops.get(ix)?, &shared, p, cx)).collect::<Vec<_>>()
            }),
        )
        .h(px(rows.clamp(1, 6) as f32 * STOP));
        Some(
            v_flex()
                .flex_none()
                .pt_2()
                .gap_1()
                .border_t_1()
                .border_color(p.line)
                .child(
                    h_flex()
                        .px_2()
                        .gap_2()
                        .text_xs()
                        .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(title))
                        .child(div().flex_1().min_w(px(80.)).truncate().text_color(p.muted).child(about))
                        .child(
                            Button::new("hot-close").ghost().xsmall().icon(IconName::Close).tooltip("Close").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.chosen = None;
                                    this.lay_out(cx);
                                }),
                            ),
                        ),
                )
                .child(list)
                .into_any_element(),
        )
    }

    fn stop(&self, stop: &Stop, answer: &Answer, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        const MARKS: usize = 12;
        let trace = answer.traces.get(stop.trace)?;
        let visit = |ix: &usize| &trace.visits[*ix];
        let is_edit = |ix: &&usize| visit(ix).act == Act::Edit;
        let main = *stop.visits.iter().rev().find(is_edit).or(stop.visits.last())?;
        let ix = stop.trace;
        let marks = &stop.visits[stop.visits.len().saturating_sub(MARKS)..];
        let what = if stop.edits > 0 { count(stop.edits, "change") } else { "read only".into() };
        let lines = self.width >= 420.0 && stop.edits > 0;
        Some(
            kit::row(SharedString::from(format!("stop-{}", trace.root)), format!("{}, {what}", trace.title), p)
                .h(px(STOP))
                .w_full()
                .text_xs()
                .focus_visible(|row| row.bg(p.lifted))
                .child(div().flex_1().min_w_0().truncate().child(trace.title.clone()))
                .when(self.width >= 520.0, |row| {
                    row.child(h_flex().flex_none().children(marks.iter().map(|&at| {
                        let one = visit(&at);
                        let color = match (one.act, &one.failed) {
                            (_, Some(_)) => p.coral,
                            (Act::Edit, None) => p.leaf,
                            (Act::Read, None) => p.sky,
                        };
                        div()
                            .id(("mark", at))
                            .role(gpui_kit::Role::Button)
                            .aria_label(happened(one))
                            .p(px(3.))
                            .rounded(p.corners.small)
                            .hover(|mark| mark.bg(p.line_strong))
                            .child(div().size(px(8.)).rounded(p.corners.small).bg(color))
                            .tooltip(tip(happened(one)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.go(ix, at, cx);
                            }))
                    })))
                })
                .when(lines, |row| {
                    row.child(
                        h_flex()
                            .w(px(76.))
                            .flex_none()
                            .justify_end()
                            .gap_1()
                            .child(div().text_color(p.leaf).child(format!("+{}", stop.additions)))
                            .child(div().text_color(p.coral).child(format!("-{}", stop.deletions))),
                    )
                })
                .child(div().w(px(66.)).flex_none().text_right().text_color(p.muted).child(what))
                .child(div().w(px(LAST)).flex_none().text_right().text_color(p.faint).child(ago(visit(&main).at)))
                .on_click(cx.listener(move |this, _, _, cx| this.go(ix, main, cx))),
        )
    }
}

const NUMBER: f32 = 56.0;
const LAST: f32 = 56.0;

/// Which columns fit on the stage.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    grid: bool,
    failed: bool,
    wide: bool,
    /// Width of one square and the space after it.
    step: f32,
}

impl Look {
    fn new(width: f32, columns: usize) -> Self {
        let wide = width >= 660.0;
        let failed = width >= 440.0;
        let numbers = LAST + NUMBER * (2.0 + f32::from(u8::from(failed)) + f32::from(u8::from(wide))) + 56.0;
        let room = width - numbers - 150.0;
        let step = (room / columns as f32).clamp(0.0, 15.0).floor();
        Self { grid: step >= 6.0, failed, wide, step }
    }

    fn grid_width(self, columns: usize) -> f32 {
        self.step * columns as f32
    }
}

fn work(
    mut shelf: Shelf,
    live: Option<Arc<Trace>>,
    open: Option<Arc<Trace>>,
    project: Option<String>,
    view: View,
) -> (Shelf, Answer) {
    for (case, trace) in shelf.values_mut().filter(|(_, trace)| trace.is_none()) {
        *trace = Trace::new(case).map(Arc::new);
    }
    let mut traces: Vec<Arc<Trace>> = shelf.values().filter_map(|(_, trace)| trace.clone()).collect();
    // The archive only knows the open session as it was when fetched.
    if let Some(live) = live {
        match traces.iter_mut().find(|trace| trace.root == live.root) {
            Some(known) => *known = Arc::new(Trace::clone(&live).with(known)),
            None => traces.push(live),
        }
    }
    traces.sort_by(|a, b| b.updated.total_cmp(&a.updated));
    let mut projects: Vec<(String, String)> = Vec::new();
    for trace in traces.iter().filter(|trace| !trace.visits.is_empty()) {
        if projects.iter().all(|(known, _)| *known != trace.project) {
            projects.push((trace.project.clone(), trace.folder.clone()));
        }
    }
    let project = project
        .or_else(|| open.as_ref().map(|open| open.project.clone()))
        .or_else(|| projects.first().map(|(id, _)| id.clone()))
        .unwrap_or_default();
    traces.retain(|trace| trace.project == project);
    let answer = Answer {
        spots: hotspots::heat(&traces, view),
        pairs: hotspots::pairs(&traces, view.folders),
        rewrites: hotspots::rewrites(&traces),
        missing: open.map(|open| hotspots::missing(&open, &traces)).unwrap_or_default(),
        traces,
        projects,
        project,
        view,
    };
    (shelf, answer)
}

/// The sessions that changed both files, with their visits of either.
fn both(answer: &Answer, a: &str, b: &str) -> Vec<Stop> {
    let folders = answer.view.folders;
    let Some(pair) = answer.pairs.iter().find(|pair| pair.a == a && pair.b == b) else { return Vec::new() };
    let mut stops = hotspots::stops(&answer.traces, a, folders);
    stops.retain(|stop| pair.traces.contains(&stop.trace));
    for other in hotspots::stops(&answer.traces, b, folders) {
        let Some(stop) = stops.iter_mut().find(|stop| stop.trace == other.trace) else { continue };
        stop.visits.extend(other.visits);
        stop.visits.sort_unstable();
        stop.edits += other.edits;
        stop.additions += other.additions;
        stop.deletions += other.deletions;
    }
    stops
}

/// "40m", "5h", "2 days". Nobody needs the minutes of a day.
fn gap(time: Millis) -> String {
    let minutes = (time / 60_000.0).max(0.0) as u64;
    match minutes {
        0..60 => format!("{minutes}m"),
        60..2880 => format!("{}h", minutes / 60),
        _ => count(minutes as usize / 1440, "day"),
    }
}

fn short(path: &str, folder: bool) -> String {
    if folder { path.to_owned() } else { words::file_name(path) }
}

/// The name, with its folder behind it in a quieter tone.
fn named(path: &str, folder: bool, p: Palette) -> Div {
    let parent = path.rsplit_once('/').map(|(parent, _)| parent.to_owned()).filter(|_| !folder);
    h_flex()
        .min_w_0()
        .gap_2()
        .child(div().flex_none().max_w(px(260.)).truncate().child(short(path, folder)))
        .children(parent.map(|parent| div().min_w_0().truncate().text_color(p.faint).child(parent)))
}

fn mono(cx: &App) -> Div {
    use gpui_kit::component::ActiveTheme;
    div().font_family(cx.theme().mono_font_family.clone())
}

fn about(spot: &Spot) -> String {
    let mut parts = vec![spot.path.clone(), format!("Changed by {}", count(spot.changed_by, "session"))];
    if spot.read_by > 0 {
        parts.push(format!("Only read by {}", count(spot.read_by, "session")));
    }
    parts.push(format!("+{} -{} lines", spot.additions, spot.deletions));
    parts.join("\n")
}

fn told(cell: &Cell, view: View, column: usize) -> String {
    let (day, month) = day_and_month(view.start(column), view.offset);
    let when = format!("{day} {}", month_name(month));
    let when = if view.days > 1 { format!("Week from {when}") } else { when };
    let entries = [(cell.edits, "change"), (cell.reads, "read"), (cell.failed, "failed check")];
    let parts: Vec<_> = entries
        .into_iter()
        .filter(|(number, _)| *number > 0)
        .map(|(number, name)| count(number as usize, name))
        .collect();
    format!("{when}: {}", parts.join(", "))
}

fn happened(visit: &Visit) -> String {
    let what = match visit.act {
        Act::Edit => format!("Changed +{} -{}", visit.additions, visit.deletions),
        Act::Read => "Read".into(),
    };
    let failed = visit.failed.as_ref().map(|(_, check)| format!(", then failed: {check}")).unwrap_or_default();
    format!("{} {}, {}{failed}", what, words::file_name(&visit.path), ago(visit.at))
}

fn month_name(month: u32) -> &'static str {
    MONTHS.get(month.saturating_sub(1) as usize).copied().unwrap_or_default()
}

impl Render for Hotspots {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let Some(answer) = self.answer.clone() else {
            return quiet("Reading your sessions.", p).into_any_element();
        };
        let body = match self.tab {
            Tab::Files => self.files(&answer, p, cx),
            Tab::Pairs => self.pairs(&answer, p, cx),
            Tab::Rewrites => self.rewrites(&answer, p, cx),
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
            .child(self.tabs(&answer, p, cx))
            .child(self.status(&answer, p, cx))
            .when(!answer.missing.is_empty() && (self.width >= 440.0 || self.tab == Tab::Files), |page| {
                page.child(self.reminders(&answer, p, cx))
            })
            .when(self.tab == Tab::Files, |page| page.child(self.controls(&answer, cx)))
            .child(div().flex_1().min_h_0().child(body))
            .children(self.detail(&answer, p, cx))
            .into_any_element()
    }
}

/// Like the kit's empty note, but it also wraps on the narrowest stage.
fn quiet(text: impl Into<SharedString>, p: Palette) -> Div {
    h_flex().size_full().p_4().child(div().w_full().text_center().text_sm().text_color(p.muted).child(text.into()))
}

fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

fn count(number: usize, name: &str) -> String {
    if number == 1 { format!("1 {name}") } else { format!("{number} {name}s") }
}

fn ago(then: Millis) -> String {
    let minutes = ((now() - then) / 60_000.0).max(0.0) as u64;
    match minutes {
        0 => "now".into(),
        1..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        _ => format!("{}d ago", minutes / 1440),
    }
}
