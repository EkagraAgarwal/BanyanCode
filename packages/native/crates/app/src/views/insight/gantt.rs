//! Agents over time, and the chain of work that set the finish.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use banyan_client::insight::case::Case;
use banyan_client::insight::gantt::{self, Block, Chart, Link, SHORT, View, Work, clock};
use banyan_client::{Millis, ToolKind};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Bounds, Context, Div, Entity, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point,
    ScrollEvent, SharedString, Stateful, Subscription, Task, UniformListScrollHandle, Window, canvas, deferred, div,
    fill, point, px, size, uniform_list,
};

use super::kit;
use super::study::Study;
use crate::paint::mix;
use crate::state::{self, AppState, Signal};
use crate::theme::Palette;
use crate::words;

const ROW: f32 = 30.0;
/// Rows before the chart scrolls inside itself.
const ROWS: usize = 11;
const BAR: f32 = 16.0;
/// Room right of the last bar, so the finish is not on the edge.
const MARGIN: f32 = 10.0;
/// How often a running session is worked out again when nothing else happens.
const PULSE: Duration = Duration::from_secs(1);
/// Links shown once every step is asked for. A longer list belongs in the chart.
const STEPS: usize = 200;
const LATEST: usize = usize::MAX;

pub fn build(state: Entity<AppState>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Gantt::new(state, cx)).into()
}

struct Gantt {
    state: Entity<AppState>,
    study: Entity<Study<Chart>>,
    /// The whole session, also while the user looks back: the chart is where they move from.
    shown: Option<Rc<Shown>>,
    /// The request on show, read by the background work.
    turn: Arc<AtomicUsize>,
    /// None fits the whole request.
    view: Option<View>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    hover: Option<(usize, Point<Pixels>)>,
    drag: Option<Drag>,
    highlight: bool,
    all_links: bool,
    scroll: UniformListScrollHandle,
    full: Option<Task<()>>,
    pulse: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

struct Drag {
    from: Pixels,
    view: View,
    moved: bool,
}

/// A chart with what its painting needs worked out once.
struct Shown {
    chart: Chart,
    on_chain: Vec<bool>,
    /// Vertical lines between rows: when, from which row to which, and whether the chain takes it.
    strands: Vec<(Millis, usize, usize, bool)>,
    legend: Vec<(Work, Millis)>,
}

impl Shown {
    fn new(chart: Chart) -> Self {
        let mut on_chain = vec![false; chart.blocks.len()];
        for ix in chart.chain.iter().filter_map(|link| link.block) {
            on_chain[ix] = true;
        }
        let order = |a: usize, b: usize| (a.min(b), a.max(b));
        let mut strands: Vec<_> = chart
            .handoffs
            .iter()
            .filter(|handoff| !handoff.on_chain)
            .map(|handoff| {
                let (from, to) = order(handoff.from_row, handoff.to_row);
                (handoff.done.min(handoff.first), from, to, false)
            })
            .collect();
        strands.extend(chart.chain.windows(2).filter(|pair| pair[0].row != pair[1].row).map(|pair| {
            let (from, to) = order(pair[0].row, pair[1].row);
            (pair[0].to, from, to, true)
        }));
        let legend = gantt::split(&chart.blocks);
        Self { chart, on_chain, strands, legend }
    }

    fn all(&self) -> View {
        self.chart.span().map_or(View::new(0.0, 1.0), |span| View::new(span.from, span.to))
    }
}

fn color(work: Work, p: Palette) -> Hsla {
    match work {
        Work::Think => mix(p.faint, p.bg, 0.3),
        Work::Write => mix(p.text, p.bg, 0.25),
        Work::Tool(kind) => p.tool(kind),
        Work::Wait => p.line_strong,
    }
}

fn name(work: Work) -> &'static str {
    match work {
        Work::Think => "Thinking",
        Work::Write => "Writing",
        Work::Wait => "Waiting",
        Work::Tool(kind) => match kind {
            ToolKind::Read => "Reading",
            ToolKind::Search => "Searching",
            ToolKind::Edit => "Editing",
            ToolKind::Shell => "Commands",
            ToolKind::Verify => "Checks",
            ToolKind::Web => "Web",
            ToolKind::Agent => "Starting agents",
            ToolKind::Other => "Other tools",
        },
    }
}

fn percent(part: Millis, whole: Millis) -> String {
    match part / whole.max(1.0) * 100.0 {
        share if share > 0.0 && share < 1.0 => "<1%".into(),
        share => format!("{share:.0}%"),
    }
}

/// "0.4s" below ten seconds, whole units above.
fn took(ms: Millis) -> String {
    match ms {
        ms if ms > 0.0 && ms < 9_950.0 => format!("{:.1}s", ms / 1_000.0),
        ms => words::duration(ms),
    }
}

fn quoted(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    match line.char_indices().nth(60) {
        Some((end, _)) => format!("\"{}...\"", line[..end].trim_end()),
        None => format!("\"{line}\""),
    }
}

impl Gantt {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let turn = Arc::new(AtomicUsize::new(LATEST));
        let wanted = turn.clone();
        let study = Study::new(state.clone(), cx, move |case, moment| {
            let turn = Some(wanted.load(Ordering::Relaxed)).filter(|turn| *turn != LATEST);
            Chart::build(&case, moment, turn, words::action)
        });
        let subscriptions = vec![
            cx.observe(&study, Self::take),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active => {
                    let open = this.state.read(cx).active.clone();
                    if this.shown.as_ref().and_then(|shown| shown.chart.root.clone()) != open {
                        this.turn.store(LATEST, Ordering::Relaxed);
                        (this.shown, this.view, this.hover, this.all_links) = (None, None, None, false);
                    }
                    cx.notify();
                }
                Signal::Playhead | Signal::Focus => cx.notify(),
                _ => {}
            }),
        ];
        Self {
            state,
            study,
            shown: None,
            turn,
            view: None,
            bounds: Rc::default(),
            hover: None,
            drag: None,
            highlight: true,
            all_links: false,
            scroll: UniformListScrollHandle::new(),
            full: None,
            pulse: None,
            _subscriptions: subscriptions,
        }
    }

    fn take(&mut self, study: Entity<Study<Chart>>, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if state.playhead.is_none() {
            let answer = study.read(cx).answer.clone();
            return self.show(answer.map(|chart| (*chart).clone()), cx);
        }
        let Some(case) = state.active.as_ref().and_then(|id| Case::from_store(&state.store, id)) else { return };
        let turn = Some(self.turn.load(Ordering::Relaxed)).filter(|turn| *turn != LATEST);
        self.full = Some(cx.spawn(async move |this, cx| {
            let work = async move { Chart::build(&case, state::now(), turn, words::action) };
            let chart = cx.background_executor().spawn(work).await;
            this.update(cx, |this, cx| this.show(Some(chart), cx)).ok();
        }));
    }

    fn show(&mut self, chart: Option<Chart>, cx: &mut Context<Self>) {
        // Block numbers shift when work is added, so what the pointer is on has to be found again.
        let held = self.hover.and_then(|(ix, at)| {
            let block = self.shown.as_ref()?.chart.blocks.get(ix)?;
            Some((block.row, block.from, at))
        });
        self.shown = chart.map(|chart| Rc::new(Shown::new(chart)));
        self.hover = held.and_then(|(row, from, at)| {
            let blocks = &self.shown.as_ref()?.chart.blocks;
            Some((blocks.iter().position(|block| block.row == row && block.from == from)?, at))
        });
        let running = self.shown.as_ref().is_some_and(|shown| shown.chart.running);
        if !running {
            self.pulse = None;
        } else if self.pulse.is_none() {
            self.pulse = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(PULSE).await;
                    let alive = this.update(cx, |this, cx| this.study.update(cx, |study, cx| study.again(cx)));
                    if alive.is_err() {
                        return;
                    }
                }
            }));
        }
        cx.notify();
    }

    fn choose_turn(&mut self, turn: usize, last: bool, cx: &mut Context<Self>) {
        self.turn.store(if last { LATEST } else { turn }, Ordering::Relaxed);
        (self.view, self.all_links) = (None, false);
        self.study.update(cx, |study, cx| study.again(cx));
    }

    /// Between two steps no block is open, yet the session goes on.
    fn running(&self, chart: &Chart, cx: &App) -> bool {
        let state = self.state.read(cx);
        let live = |id: &banyan_client::Id| state.store.session(id).is_some_and(|session| session.run.is_live());
        chart.running || chart.turn + 1 == chart.turns.len() && state.family().iter().any(live)
    }

    fn gutter(&self) -> f32 {
        if f32::from(self.bounds.get().size.width) < 560.0 { 104.0 } else { 172.0 }
    }

    /// Width of the time axis.
    fn width(&self) -> f32 {
        (f32::from(self.bounds.get().size.width) - self.gutter() - MARGIN).max(40.0)
    }

    fn local(&self, at: Point<Pixels>) -> f32 {
        f32::from(at.x - self.bounds.get().origin.x) - self.gutter()
    }

    fn zoom(&mut self, at: Option<Millis>, by: f64, cx: &mut Context<Self>) {
        let Some(all) = self.shown.as_ref().map(|shown| shown.all()) else { return };
        let view = self.view.unwrap_or(all);
        let next = view.zoom(at.unwrap_or((view.from + view.to) / 2.0), by, all);
        self.view = (next.length() < all.length() - 1.0).then_some(next);
        self.hover = None;
        cx.notify();
    }

    fn go(&self, row: usize, at: Millis, cx: &mut App) {
        let Some(id) = self.shown.as_ref().and_then(|shown| Some(shown.chart.rows.get(row)?.id.clone())) else {
            return;
        };
        kit::go_to(&self.state, &id, Some(at), cx);
    }

    fn header(&self, shown: &Shown, p: Palette, cx: &mut Context<Self>) -> Div {
        let chart = &shown.chart;
        let total = chart.total();
        let mut held = vec![0.0; chart.rows.len()];
        chart.chain.iter().filter(|link| link.work != Work::Wait).for_each(|link| held[link.row] += link.took());
        let most = (0..held.len()).max_by(|&a, &b| held[a].total_cmp(&held[b]).then(b.cmp(&a)));
        let running = self.running(chart, cx);
        let headline = most.map(|row| {
            let (info, share) = (&chart.rows[row], percent(held[row], total));
            let namesakes = chart.rows.iter().filter(|other| other.agent == info.agent).count();
            let agent = match namesakes {
                1 => info.agent.clone(),
                _ => format!("{} on {}", info.agent, quoted(&info.title)),
            };
            let verb = if running { "has set the pace most so far" } else { "set the finish time more than any other" };
            let held = took(held[row]);
            match chart.rows.len() {
                1 => format!("One agent did all the work in {}.", took(total)),
                // Idle time that outweighs every agent is the first thing to know.
                _ if !running && chart.nobody > total * 0.3 => format!(
                    "Nobody worked for {} of {}. Of the agents, the {agent} held the finish back most: {held}.",
                    took(chart.nobody),
                    took(total)
                ),
                _ => format!("The {agent} {verb}: {held} of {}, {share}.", took(total)),
            }
        });
        let turns = chart.turns.len();
        let asked = chart.span().map(|turn| turn.text.lines().next().unwrap_or_default().to_owned());
        let turn = chart.turn;
        let step = |id: &'static str, icon: &'static str, tip: &'static str| {
            Button::new(id).ghost().xsmall().icon(Icon::empty().path(icon)).tooltip(tip)
        };
        v_flex().gap_1().child(div().text_size(px(15.)).font_medium().children(headline)).child(
            h_flex()
                .gap_2()
                .min_w_0()
                .when(turns > 1, |line| {
                    line.child(
                        h_flex()
                            .flex_none()
                            .text_xs()
                            .text_color(p.muted)
                            .child(
                                step("gantt-earlier", "icons/chevron-left.svg", "Earlier request")
                                    .disabled(turn == 0)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.choose_turn(turn.saturating_sub(1), false, cx)
                                    })),
                            )
                            .child(format!("Request {} of {turns}", turn + 1))
                            .child(
                                step("gantt-later", "icons/chevron-right.svg", "Later request")
                                    .disabled(turn + 1 == turns)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.choose_turn(turn + 1, turn + 2 == turns, cx)
                                    })),
                            ),
                    )
                })
                .child(kit::note(asked.unwrap_or_default(), p).min_w_0().truncate()),
        )
    }

    fn stats(&self, chart: &Chart, p: Palette, cx: &App) -> Div {
        let total = chart.total();
        let agents = chart.rows.len();
        let one = agents == 1;
        let stat = |value: String, label: String, tone: Hsla| kit::stat(value, label, tone, p, cx).min_w(px(112.));
        h_flex()
            .flex_wrap()
            .items_stretch()
            .gap_2()
            .child(stat(took(total), if self.running(chart, cx) { "so far" } else { "start to finish" }.into(), p.text))
            .child(stat(
                took(chart.chain_work()),
                format!("of work on the chain, {} of the time", percent(chart.chain_work(), total)),
                p.text,
            ))
            .when(!one, |stats| {
                stats.child(stat(took(chart.agent_time), format!("of work by {agents} agents together"), p.text)).child(
                    stat(
                        percent(chart.together, total),
                        match chart.peak {
                            0 | 1 => "ran side by side".into(),
                            peak => format!("ran side by side, {peak} agents at most"),
                        },
                        p.text,
                    ),
                )
            })
            .child(stat(took(chart.nobody), "when nobody worked".into(), p.text))
    }

    fn tools(&self, shown: &Shown, p: Palette, cx: &mut Context<Self>) -> Div {
        let tool = |id: &'static str, icon: &'static str, tip: &'static str| {
            Button::new(id).ghost().xsmall().icon(Icon::empty().path(icon)).tooltip(tip)
        };
        let playhead = self.state.read(cx).playhead;
        let start = shown.all().from;
        let looking = playhead.map(|at| format!("Looking at {}", clock(at - start)));
        let state = self.state.clone();
        h_flex()
            .flex_wrap()
            .gap_1()
            .child(kit::title("Agents over time", p).mr_2())
            .children(looking.map(|text| {
                h_flex().gap_2().child(kit::chip(text, p.lime, p)).child(
                    Button::new("gantt-now")
                        .ghost()
                        .xsmall()
                        .label("Back to now")
                        .on_click(move |_, _, cx| state.update(cx, |state, cx| state.seek(None, cx))),
                )
            }))
            .child(div().flex_1())
            .child(
                Button::new("gantt-chain")
                    .ghost()
                    .xsmall()
                    .label("Chain")
                    .selected(self.highlight)
                    .tooltip("Fade the work that did not set the finish time")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.highlight = !this.highlight;
                        cx.notify();
                    })),
            )
            .child(
                tool("gantt-out", "icons/zoom-out.svg", "Zoom out")
                    .disabled(self.view.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.zoom(None, 0.5, cx))),
            )
            .child(
                tool(
                    "gantt-in",
                    "icons/zoom-in.svg",
                    "Zoom in. Ctrl and scroll works too, and dragging moves the chart",
                )
                .on_click(cx.listener(|this, _, _, cx| this.zoom(None, 2.0, cx))),
            )
            .child(tool("gantt-fit", "icons/maximize.svg", "Show all of it").disabled(self.view.is_none()).on_click(
                cx.listener(|this, _, _, cx| {
                    this.view = None;
                    cx.notify();
                }),
            ))
    }

    fn chart(&self, shown: &Rc<Shown>, p: Palette, cx: &mut Context<Self>) -> Div {
        let (all, count) = (shown.all(), shown.chart.rows.len());
        let view = self.view.unwrap_or(all);
        let (gutter, width) = (self.gutter(), self.width());
        let (known, this) = (self.bounds.clone(), cx.entity());
        let ticks = view.ticks(all.from, width, 76.0);
        let measured = known.get().size.width > px(1.0);
        let axis = div().relative().h(px(20.)).ml(px(gutter)).text_xs().text_color(p.faint).overflow_hidden().children(
            ticks.iter().filter(|_| measured).map(|(x, label)| {
                // The last label stays inside when its mark is close to the edge.
                let left = (x + 4.0).min(width + MARGIN - label.len() as f32 * 7.0);
                div().absolute().left(px(left)).whitespace_nowrap().child(SharedString::from(label.clone()))
            }),
        );
        let ticks: Rc<Vec<f32>> = Rc::new(ticks.into_iter().map(|(x, _)| x).collect());
        let shown = shown.clone();
        let rows = uniform_list(
            "gantt-rows",
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range.map(|row| this.row(row, &shown, view, &ticks, p, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .h(px(ROW * count.min(ROWS) as f32));
        v_flex()
            .relative()
            .child(
                canvas(
                    move |bounds, window, _| {
                        if known.replace(bounds).size != bounds.size {
                            window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(axis)
            .child(rows)
            .children(self.hint(p))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let (width, all) = (this.width(), this.shown.as_ref().map(|shown| shown.all()));
                if event.pressed_button != Some(MouseButton::Left) {
                    this.drag = None;
                }
                let (Some(drag), Some(all)) = (&mut this.drag, all) else { return };
                let by = f32::from(event.position.x - drag.from);
                drag.moved |= by.abs() > 4.0;
                if drag.moved && this.view.is_some() {
                    let shift = -f64::from(by / width) * drag.view.length();
                    (this.view, this.hover) = (Some(drag.view.shift(shift, all)), None);
                    cx.notify();
                }
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
    }

    fn row(
        &self,
        row: usize,
        shown: &Rc<Shown>,
        view: View,
        ticks: &Rc<Vec<f32>>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let info = &shown.chart.rows[row];
        let state = self.state.read(cx);
        let looked = state.shown() == Some(&info.id);
        let brush = Brush {
            shown: shown.clone(),
            row,
            view,
            ticks: ticks.clone(),
            highlight: self.highlight,
            hover: self.hover.map(|(block, _)| block),
            playhead: state.playhead,
            p,
        };
        let top = Rc::new(Cell::new(px(0.)));
        let seen = top.clone();
        let first = shown.chart.blocks[shown.chart.blocks_of(row)].first().map(|block| block.from);
        let working = shown.chart.blocks[shown.chart.blocks_of(row)].iter().any(|block| block.live);
        let tip: SharedString = format!("{}. Worked for {}.", info.title, took(info.busy)).into();
        div()
            .id(("gantt-row", row))
            .flex()
            .h(px(ROW))
            .w_full()
            .child(
                h_flex()
                    .id(("gantt-agent", row))
                    .role(gpui_kit::Role::Button)
                    .aria_label(info.title.clone())
                    .tab_index(0)
                    .flex_none()
                    .w(px(self.gutter()))
                    .h_full()
                    .pl(px(info.depth.min(4) as f32 * 10.0 + 4.0))
                    .pr_2()
                    .gap_1p5()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|cell| cell.bg(p.lifted))
                    .text_xs()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(kit::dot(if working {
                        p.lime
                    } else if looked {
                        p.text
                    } else {
                        p.line_strong
                    }))
                    .child(
                        div()
                            .flex_none()
                            .text_color(p.text)
                            .when(looked, |name| name.font_medium())
                            .child(SharedString::from(info.agent.clone())),
                    )
                    .when(self.gutter() > 150.0, |cell| {
                        cell.child(div().min_w_0().truncate().text_color(p.faint).child(info.title.clone()))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(at) = first {
                            this.go(row, at, cx);
                        }
                    })),
            )
            .child(
                div()
                    .id(("gantt-track", row))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .cursor_pointer()
                    .child(
                        canvas(
                            move |bounds, _, _| seen.set(bounds.origin.y),
                            move |bounds, _, window, _| brush.paint(bounds, window),
                        )
                        .size_full(),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, _| {
                            this.drag = Some(Drag { from: event.position.x, view, moved: false });
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        if this.drag.as_ref().is_some_and(|drag| drag.moved) {
                            return;
                        }
                        let hover = this.block_at(row, event.position, top.get(), view);
                        let hover = hover.map(|block| (block, event.position));
                        if this.hover != hover {
                            this.hover = hover;
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                        if !inside && this.hover.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                        let by = event.delta.pixel_delta(px(20.));
                        let (x, y) = (f32::from(by.x), f32::from(by.y));
                        if event.modifiers.control || event.modifiers.platform {
                            let at = view.time(this.local(event.position), this.width());
                            this.zoom(Some(at), f64::from(y * 0.006).exp(), cx);
                            cx.stop_propagation();
                        } else if x.abs() > y.abs()
                            && let (Some(view), Some(all)) = (this.view, this.shown.as_ref().map(|shown| shown.all()))
                        {
                            let shift = -f64::from(x / this.width()) * view.length();
                            this.view = Some(view.shift(shift, all));
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }))
                    .on_click(cx.listener(move |this, event: &gpui_kit::ClickEvent, _, cx| {
                        if this.drag.take().is_some_and(|drag| drag.moved) {
                            return;
                        }
                        let x = this.local(event.position());
                        let at = view.time(x, this.width());
                        let start = this.hover.and_then(|(ix, _)| {
                            let block = this.shown.as_ref()?.chart.blocks.get(ix)?;
                            (block.row == row && block.work != Work::Wait).then_some(block.from)
                        });
                        this.go(row, start.unwrap_or(at), cx);
                    })),
            )
    }

    fn block_at(&self, row: usize, at: Point<Pixels>, top: Pixels, view: View) -> Option<usize> {
        let chart = &self.shown.as_ref()?.chart;
        let range = chart.blocks.get(chart.blocks_of(row))?;
        let y = (f32::from(at.y - top) - (ROW - BAR) / 2.0) / BAR;
        Some(chart.blocks_of(row).start + view.hit(range, self.local(at), y, self.width(), 4.0)?)
    }

    /// What the block under the pointer was.
    fn hint(&self, p: Palette) -> Option<impl IntoElement + use<>> {
        let (ix, at) = self.hover?;
        let shown = self.shown.as_ref()?;
        let block: &Block = shown.chart.blocks.get(ix)?;
        let row = shown.chart.rows.get(block.row)?;
        let start = shown.all().from;
        let bounds = self.bounds.get();
        let (x, y) = (f32::from(at.x - bounds.origin.x), f32::from(at.y - bounds.origin.y));
        let wide = f32::from(bounds.size.width);
        let line = |text: String, tone: Hsla| div().text_color(tone).child(SharedString::from(text));
        let when = format!(
            "{} to {}, {}",
            clock(block.from - start),
            if block.live { "now".into() } else { clock(block.to - start) },
            took(block.took())
        );
        let written = block.ran.map(|ran| ran - block.from).filter(|written| *written > 1_000.0);
        let detail = match block.work {
            Work::Write => Some("Text, or waiting for the model. The server does not tell them apart.".to_owned()),
            _ => written.map(|written| format!("The first {} went into writing the call.", took(written))),
        };
        let on_chain = shown.on_chain.get(ix).copied().unwrap_or_default();
        Some(deferred(
            v_flex()
                .absolute()
                .left(px((x + 14.0).min(wide - 296.0).max(0.0)))
                .top(px(y + 18.0))
                .w(px(290.))
                .px_2()
                .py_1p5()
                .gap_0p5()
                .rounded(px(6.))
                .border_1()
                .border_color(p.line_strong)
                .bg(p.lifted)
                .text_xs()
                .child(line(block.label.clone(), p.text).font_medium().line_clamp(2))
                .child(line(format!("{}, {when}", row.agent), p.muted))
                .children(block.failed.clone().map(|text| line(text, p.coral).line_clamp(2)))
                .children(detail.map(|text| line(text, p.muted)))
                .when(on_chain && block.work != Work::Wait, |hint| {
                    hint.child(line("Part of the chain that set the finish".into(), p.muted))
                }),
        ))
    }

    fn legend(&self, shown: &Shown, p: Palette) -> Div {
        h_flex().flex_wrap().gap_x_4().gap_y_1().text_xs().text_color(p.muted).children(
            shown.legend.iter().filter(|(_, time)| *time >= 50.0).map(|(work, time)| {
                h_flex()
                    .gap_1p5()
                    .child(div().size(px(8.)).flex_none().rounded(px(2.)).bg(color(*work, p)))
                    .child(format!("{} {}", name(*work), took(*time)))
            }),
        )
    }

    fn chain(&self, shown: &Shown, p: Palette, cx: &mut Context<Self>) -> Div {
        let (chart, total) = (&shown.chart, shown.chart.total());
        let start = shown.all().from;
        let steps = chart.chain.len();
        let (links, limit) = match self.all_links {
            true => (&chart.chain, STEPS),
            false => (&chart.short, SHORT),
        };
        let folded = chart.short.len() < steps || steps > SHORT;
        let most = links.iter().map(Link::took).fold(1.0, f64::max);
        let narrow = self.gutter() < 150.0;
        let mut agent = usize::MAX;
        let rows = links.iter().take(limit).enumerate().map(|(ix, link)| {
            let fresh = std::mem::replace(&mut agent, link.row) != link.row;
            let info = &chart.rows[link.row];
            let (row, at) = (link.row, link.from);
            let idle = link.work == Work::Wait;
            let label: SharedString = match link.steps {
                1 => link.label.clone(),
                steps => format!("Mostly {}, {steps} steps", name(link.work).to_lowercase()),
            }
            .into();
            let title: SharedString = info.title.clone().into();
            let agent = SharedString::from(info.agent.clone());
            let line = kit::row(("gantt-link", ix), label.clone(), p)
                .text_sm()
                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
                .when(!narrow, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .w(px(58.))
                            .text_xs()
                            .text_right()
                            .text_color(p.faint)
                            .child(clock(link.from - start)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(86.))
                            .truncate()
                            .text_color(p.text)
                            .children(fresh.then(|| agent.clone())),
                    )
                })
                .child(div().size(px(8.)).flex_none().rounded(px(2.)).bg(color(link.work, p)))
                .child(
                    div().flex_1().min_w_0().truncate().text_color(if idle { p.faint } else { p.muted }).child(label),
                )
                .children(link.failed.then(|| div().flex_none().text_xs().text_color(p.coral).child("failed")))
                .when(!narrow, |row| {
                    row.child(div().flex_none().w(px(90.)).child(kit::bar(
                        (link.took() / most) as f32,
                        color(link.work, p),
                        p,
                    )))
                })
                .child(div().flex_none().w(px(56.)).text_right().text_color(p.text).child(took(link.took())))
                .when(!narrow, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .w(px(36.))
                            .text_right()
                            .text_xs()
                            .text_color(p.muted)
                            .child(percent(link.took(), total)),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| this.go(row, at, cx)));
            let heading = (narrow && fresh).then(|| div().px_2().pt_1().text_sm().text_color(p.text).child(agent));
            v_flex().children(heading).child(line)
        });
        let rows: Vec<_> = rows.collect();
        kit::card(p, cx)
            .child(kit::title(if self.running(chart, cx) { "The chain so far" } else { "What set the finish time" }, p))
            .child(kit::note(
                "Read back from the last thing that ended: each step here had to end before the next could start. Select one to go there.",
                p,
            ))
            .child(v_flex().children(rows))
            .when(self.all_links && steps > STEPS, |card| {
                card.child(kit::note(format!("These are the first {STEPS} of {steps} steps."), p))
            })
            .when(folded, |card| {
                let label = if self.all_links { "Show less".into() } else { format!("Show all {steps} steps") };
                card.child(h_flex().child(Button::new("gantt-all").ghost().small().label(label).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.all_links = !this.all_links;
                        cx.notify();
                    },
                ))))
            })
    }

    fn faster(&self, shown: &Shown, p: Palette, cx: &mut Context<Self>) -> Div {
        let chart = &shown.chart;
        let total = chart.total();
        let finding = |id: &'static str, value: String, text: String, why: String, to: Option<(usize, Millis)>| {
            let line = match to {
                Some(_) => kit::row(id, text.clone(), p),
                None => h_flex().id(id).px_2().py_1().gap_2(),
            };
            let line = line
                .items_start()
                .child(div().flex_none().w(px(72.)).text_sm().font_medium().text_color(p.text).child(value))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .child(div().text_color(p.text).child(text))
                        .child(div().text_color(p.muted).child(why)),
                );
            match to {
                Some((row, at)) => line.on_click(cx.listener(move |this, _, _, cx| this.go(row, at, cx))),
                None => line,
            }
        };
        let mut found = Vec::new();
        let sent = chart.handoffs.len();
        match &chart.advice {
            Some(advice) if advice.saved >= 1_000.0 => {
                let (first, second) = (&chart.handoffs[advice.first], &chart.handoffs[advice.second]);
                found.push(finding(
                    "gantt-together",
                    took(advice.saved),
                    format!("Start {} together with {}.", quoted(&second.title), quoted(&first.title)),
                    format!(
                        "They ran one after the other, yet the second touched no file the first changed or named. \
                         Side by side, the finish would have been about {} instead of {}. This is a guess: \
                         the second may have needed something that left no trace.",
                        took(total - advice.saved),
                        took(total)
                    ),
                    Some((second.from_row, second.at)),
                ));
            }
            Some(advice) => {
                let (first, second) = (&chart.handoffs[advice.first], &chart.handoffs[advice.second]);
                found.push(finding(
                    "gantt-together",
                    "No gain".into(),
                    format!("{} could have started with {}.", quoted(&second.title), quoted(&first.title)),
                    "It seems to use nothing from it, but it was not on the chain, so the finish would be the same. This is a guess.".into(),
                    Some((second.from_row, second.at)),
                ));
            }
            None => {
                let (text, why) = match sent {
                    0 => ("One agent did everything.", "Nothing could run side by side."),
                    1 => (
                        "Only one agent was started.",
                        "The rest of the work was done by the lead, one step at a time.",
                    ),
                    _ => (
                        "No agent seems to have started too late.",
                        "Those that ran one after the other used files the earlier ones changed or named, or already overlapped.",
                    ),
                };
                found.push(finding("gantt-together", "No gain".into(), text.into(), why.into(), None));
            }
        }
        let longest = chart.chain.iter().filter(|link| link.work != Work::Wait);
        if let Some(link) = longest.max_by(|a, b| a.took().total_cmp(&b.took())) {
            found.push(finding(
                "gantt-longest",
                took(link.took()),
                format!("The longest single step: {}.", link.label),
                format!("By the {}, {} of the whole time.", chart.rows[link.row].agent, percent(link.took(), total)),
                Some((link.row, link.from)),
            ));
        }
        let (failed, spent) = chart.chain_failures();
        if let Some(link) = chart.chain.iter().find(|link| link.failed) {
            let steps = if failed == 1 {
                "One step on the chain failed.".into()
            } else {
                format!("{failed} steps on the chain failed.")
            };
            found.push(finding(
                "gantt-failed",
                took(spent),
                steps,
                "Time spent on them pushed the finish back. A failed test can still be useful work.".into(),
                Some((link.row, link.from)),
            ));
        }
        let gap =
            chart.chain.iter().filter(|link| link.work == Work::Wait).max_by(|a, b| a.took().total_cmp(&b.took()));
        if let Some(link) = gap.filter(|_| chart.nobody >= 1_000.0) {
            let after = if link.label == "Starting" { "before an agent started" } else { "before the next step" };
            found.push(finding(
                "gantt-gap",
                took(chart.nobody),
                "Nobody worked for this long in all.".into(),
                format!(
                    "The longest stretch was {} {after}, at {}.",
                    took(link.took()),
                    clock(link.from - shown.all().from)
                ),
                Some((link.row, link.from)),
            ));
        }
        kit::card(p, cx)
            .child(kit::title("What would have made this faster", p))
            .child(v_flex().gap_1().children(found))
    }
}

impl Render for Gantt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let Some(shown) = self.shown.clone() else {
            let open = self.state.read(cx).active.is_some();
            let text =
                if open { "Working out who did what when." } else { "Open a session to see its agents over time." };
            return kit::empty(text, p).into_any_element();
        };
        if shown.chart.span().is_none() {
            return kit::empty("This session has no work yet. Its agents show up here once they start.", p)
                .into_any_element();
        }
        kit::page("gantt")
            .child(self.header(&shown, p, cx))
            .child(self.stats(&shown.chart, p, cx))
            .child(
                kit::card(p, cx)
                    .child(self.tools(&shown, p, cx))
                    .child(self.chart(&shown, p, cx))
                    .child(self.legend(&shown, p))
                    .when(shown.chart.partial, |card| {
                        card.child(kit::note("Older steps are not loaded, so the start may be missing.", p))
                    }),
            )
            .child(self.chain(&shown, p, cx))
            .child(self.faster(&shown, p, cx))
            .into_any_element()
    }
}

/// Everything one row needs to paint itself.
struct Brush {
    shown: Rc<Shown>,
    row: usize,
    view: View,
    ticks: Rc<Vec<f32>>,
    highlight: bool,
    hover: Option<usize>,
    playhead: Option<Millis>,
    p: Palette,
}

impl Brush {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let (p, chart, row) = (self.p, &self.shown.chart, self.row);
        let width = f32::from(bounds.size.width) - MARGIN;
        if width <= 0.0 {
            return;
        }
        let x = |at: Millis| self.view.x(at, width);
        let mut rect = |x0: f32, x1: f32, y0: f32, y1: f32, color: Hsla| {
            let (x0, x1) = (x0.max(0.0), x1.min(width + 1.0));
            if x1 > x0 && y1 > y0 {
                let corner = point(bounds.origin.x + px(x0), bounds.origin.y + px(y0));
                window.paint_quad(fill(Bounds::new(corner, size(px(x1 - x0), px(y1 - y0))), color));
            }
        };
        for &tick in self.ticks.iter() {
            rect(tick, tick + 1.0, 0.0, ROW, p.line);
        }
        let middle = ROW / 2.0;
        let (top, bottom) = (middle - BAR / 2.0, middle + BAR / 2.0);
        let loud = self.highlight;
        for &(at, from, to, chain) in &self.shown.strands {
            if row < from || row > to {
                continue;
            }
            let (y0, y1) = (if row == from { middle } else { 0.0 }, if row == to { middle } else { ROW });
            let (at, wide) = (x(at), if chain && loud { 1.5 } else { 1.0 });
            rect(at - wide / 2.0, at + wide / 2.0, y0, y1, if chain && loud { p.text } else { p.line_strong });
        }
        let mut last = (f32::NEG_INFINITY, usize::MAX, Work::Wait, false);
        for ix in chart.blocks_of(row) {
            let block = &chart.blocks[ix];
            let (x0, x1) = (x(block.from), x(block.to));
            if x1 < 0.0 || x0 > width {
                continue;
            }
            let on_chain = self.shown.on_chain[ix];
            let hovered = self.hover == Some(ix);
            if block.work == Work::Wait {
                let tone = if hovered { p.muted } else { p.line_strong };
                rect(x0, x1, middle - 0.5, middle + 0.5, tone);
                continue;
            }
            let x1 = x1.max(x0 + 1.5);
            // Many short steps can share one pixel. Painting them once looks the same.
            let same = (x1.round(), block.lane, block.work, on_chain);
            if same == last && !hovered && block.failed.is_none() {
                continue;
            }
            last = same;
            let own = color(block.work, p);
            let tone = if loud && !on_chain && !hovered { mix(own, p.bg, 0.68) } else { own };
            let high = BAR / block.lanes as f32;
            let (y0, gap) = (top + high * block.lane as f32, if block.lanes > 1 { 1.0 } else { 0.0 });
            // A thin seam keeps neighbours of one kind apart.
            let seam = if x1 - x0 > 5.0 { 1.0 } else { 0.0 };
            rect(x0, x1 - seam, y0, y0 + high - gap, tone);
            if block.failed.is_some() {
                rect(x0, x1 - seam, y0, y0 + 3.0, p.coral);
            }
            if hovered {
                rect(x0, x1 - seam, top - 3.0, top - 1.5, p.text);
            }
        }
        if loud {
            for link in chart.chain.iter().filter(|link| link.row == row) {
                rect(x(link.from), x(link.to).max(x(link.from) + 1.0), bottom + 1.5, bottom + 3.0, p.text);
            }
        }
        if let Some(at) = self.playhead {
            let at = x(at);
            rect(at.max(0.0), width + MARGIN, 0.0, ROW, p.bg.opacity(0.62));
            if at >= 0.0 {
                rect(at - 0.75, at + 0.75, 0.0, ROW, p.lime);
            }
        }
    }
}
