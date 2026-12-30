//! Two sessions next to each other, usually two attempts at one request.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::insight::case::{Case, Record};
use banyan_client::insight::versus::{
    self, Change as Edits, File, Fit, Line, Mark, Pair, Pick, Side, Step, Twin, Versus, Way,
};
use banyan_client::{Change, Id, Millis, Outcome};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Bounds, Context, Div, Entity, Hsla, Pixels, SharedString, Subscription, Task,
    UniformListScrollHandle, Window, canvas, div, px, uniform_list,
};

use super::kit;
use super::study::Archive;
use crate::paint::mix;
use crate::state::{self, AppState, Signal};
use crate::theme::Palette;
use crate::words;

/// Sessions read to choose from.
const SESSIONS: usize = 40;
const STEP: f32 = 28.0;
const CODE: f32 = 19.0;
/// Rows on show before a list scrolls inside itself.
const STEPS_SHOWN: usize = 14;
const CODE_SHOWN: usize = 24;
const FILES_SHOWN: usize = 10;
/// How long to wait before a change in one of the two sessions is read again.
const SETTLE: Duration = Duration::from_secs(3);

pub fn build(state: Entity<AppState>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Pairing::new(state, cx)).into()
}

struct Pairing {
    state: Entity<AppState>,
    archive: Entity<Archive>,
    /// The two sessions on show. None lets the background work pick.
    pair: Option<(Id, Id)>,
    /// The user picked at least one of them, so opening another session changes nothing.
    chosen: bool,
    file: Option<String>,
    all_files: bool,
    /// The step that was opened last.
    spot: Option<(bool, usize)>,
    shown: Option<Rc<Shown>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    lanes: UniformListScrollHandle,
    diffs: [UniformListScrollHandle; 2],
    run: Option<Task<()>>,
    refresh: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

struct Shown {
    versus: Versus,
    how: Option<Pick>,
    cases: [Arc<Case>; 2],
    file: Option<(String, Twin)>,
    said: [Option<SharedString>; 2],
    /// Sessions to put on either side, the ones most like the other side first.
    menus: [Arc<Vec<(Id, SharedString)>>; 2],
}

/// What the background work needs to know.
struct Wish {
    cases: Vec<Arc<Case>>,
    pair: Option<(Id, Id)>,
    open: Option<Id>,
    file: Option<String>,
    now: Millis,
}

impl Wish {
    fn work(self) -> Option<Shown> {
        let find = |id: &Id| self.cases.iter().position(|case| case.root().is_some_and(|root| root.info.id == *id));
        let known = self.pair.as_ref().and_then(|(left, right)| Some((find(left)?, find(right)?, None)));
        let (left, right, how) = known.or_else(|| {
            let (left, right, how) = versus::pick(&self.cases, self.open.as_deref())?;
            Some((left, right, Some(how)))
        })?;
        let (left, right) = (self.cases[left].clone(), self.cases[right].clone());
        let versus = Versus::build(&left, &right, self.now, words::action)?;
        let known = |path: &String| versus.files.iter().any(|file| file.path == *path);
        let path = self.file.filter(known).or_else(|| versus.files.first().map(|file| file.path.clone()));
        let menu = |to: &Case| {
            let ranked = versus::ranked(&self.cases, to).into_iter().filter_map(|ix| {
                let root = self.cases[ix].root()?;
                Some((root.info.id.clone(), named(root, self.now).into()))
            });
            Arc::new(ranked.collect::<Vec<_>>())
        };
        Some(Shown {
            how,
            file: path.map(|path| (path.clone(), Twin::build(&left, &right, &path))),
            said: [&left, &right].map(|case| versus::answer(case).map(|text| SharedString::from(text.to_owned()))),
            menus: [menu(&right), menu(&left)],
            versus,
            cases: [left, right],
        })
    }
}

fn named(root: &Record, now: Millis) -> String {
    format!("{}, {}", root.title(), ago(now - root.info.time.created))
}

fn ago(ms: Millis) -> String {
    match (ms / 60_000.0).max(0.0) as u64 {
        0 => "just now".into(),
        minutes @ 1..60 => format!("{minutes}m ago"),
        minutes @ 60..1440 => format!("{}h ago", minutes / 60),
        minutes => format!("{}d ago", minutes / 1440),
    }
}

fn plural(count: usize, one: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {one}s") }
}

/// The letter a side goes by on the whole page.
fn letter(second: bool, p: Palette) -> Div {
    div()
        .flex_none()
        .size(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(p.corners.normal)
        .bg(p.line_strong)
        .text_xs()
        .font_medium()
        .text_color(p.text)
        .child(if second { "B" } else { "A" })
}

impl Pairing {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let archive = Archive::shared(&state, cx);
        let subscriptions = vec![
            cx.observe(&archive, |this, _, cx| this.work(cx)),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active => {
                    let open = this.state.read(cx).active.clone();
                    let inside = this.pair.as_ref().zip(open).is_some_and(|((a, b), open)| *a == open || *b == open);
                    if !this.chosen && !inside {
                        this.pair = None;
                        this.work(cx);
                    }
                }
                Signal::Store(Change::Session(id) | Change::Transcript(id) | Change::Message { session: id, .. }) => {
                    let shown = this.shown.as_ref();
                    if shown.is_some_and(|shown| shown.cases.iter().any(|case| case.position(id).is_some())) {
                        this.reload(cx);
                    }
                }
                _ => {}
            }),
        ];
        archive.update(cx, |archive, cx| archive.load(SESSIONS, cx));
        let mut this = Self {
            state,
            archive,
            pair: None,
            chosen: false,
            file: None,
            all_files: false,
            spot: None,
            shown: None,
            bounds: Rc::default(),
            lanes: UniformListScrollHandle::new(),
            diffs: [UniformListScrollHandle::new(), UniformListScrollHandle::new()],
            run: None,
            refresh: None,
            _subscriptions: subscriptions,
        };
        this.work(cx);
        this
    }

    /// Reads the sessions again, soon and once, however many changes arrive.
    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.refresh.is_some() {
            return;
        }
        self.refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update(cx, |this, cx| {
                this.refresh = None;
                this.archive.update(cx, |archive, cx| archive.load(SESSIONS, cx));
            })
            .ok();
        }));
    }

    fn work(&mut self, cx: &mut Context<Self>) {
        let archive = self.archive.read(cx);
        // Picking while sessions still arrive would make the page jump from pair to pair.
        if self.pair.is_none() && archive.waiting > 0 {
            return cx.notify();
        }
        let wish = Wish {
            cases: archive.all(),
            pair: self.pair.clone(),
            open: self.state.read(cx).active.clone(),
            file: self.file.clone(),
            now: state::now(),
        };
        self.run = Some(cx.spawn(async move |this, cx| {
            let answer = cx.background_executor().spawn(async move { wish.work() }).await;
            this.update(cx, |this, cx| {
                let how = this.shown.as_ref().and_then(|shown| shown.how).filter(|_| this.pair.is_some());
                this.shown = answer.map(|mut shown| {
                    shown.how = shown.how.or(how).filter(|_| !this.chosen);
                    Rc::new(shown)
                });
                if let Some(shown) = &this.shown {
                    this.pair = Some((shown.versus.left.id.clone(), shown.versus.right.id.clone()));
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn choose(&mut self, second: bool, id: Id, cx: &mut Context<Self>) {
        let Some((left, right)) = self.pair.take() else { return };
        // Taking the session of the other side swaps the two.
        self.pair = Some(match second {
            false if id == right => (right, left),
            true if id == left => (right, left),
            false => (id, right),
            true => (left, id),
        });
        (self.chosen, self.file, self.spot, self.all_files) = (true, None, None, false);
        self.work(cx);
    }

    fn swap(&mut self, cx: &mut Context<Self>) {
        if let Some((left, right)) = self.pair.take() {
            (self.pair, self.spot) = (Some((right, left)), None);
            self.work(cx);
        }
    }

    fn open_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.file = Some(path);
        self.work(cx);
    }

    fn open_step(&mut self, second: bool, ix: usize, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.clone() else { return };
        let side = if second { &shown.versus.right } else { &shown.versus.left };
        let Some(step) = side.steps.get(ix) else { return };
        self.spot = Some((second, ix));
        let root = side.id.clone();
        kit::go_to(&self.state, &root, &step.session, Some(step.at), cx);
        cx.notify();
    }

    fn narrow(&self) -> bool {
        self.bounds.get().size.width < px(520.)
    }

    /// The switch for one side: its session, and who worked on it.
    fn picker(&self, shown: &Shown, second: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let side = if second { &shown.versus.right } else { &shown.versus.left };
        let menu = shown.menus[usize::from(second)].clone();
        let view = cx.entity().downgrade();
        let current = side.id.clone();
        let others = side.models.len().saturating_sub(1);
        let model = match (side.models.first(), others) {
            (None, _) => "Model not known".to_owned(),
            (Some(model), 0) => model.clone(),
            (Some(model), others) => format!("{model} and {others} more"),
        };
        kit::card(p, cx)
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                h_flex().gap_2().min_w_0().child(letter(second, p)).child(
                    div().flex_1().min_w_0().overflow_hidden().child(
                        Button::new(if second { "versus-pick-b" } else { "versus-pick-a" })
                            .ghost()
                            .small()
                            .max_w_full()
                            .label(side.title.clone())
                            .dropdown_caret(true)
                            .tooltip("Choose another session. The ones most like the other side come first")
                            .dropdown_menu(move |mut list: PopupMenu, _, _| {
                                list = list.scrollable(true).max_w(px(420.));
                                for (id, label) in menu.iter() {
                                    let (view, id) = (view.clone(), id.clone());
                                    list =
                                        list.item(PopupMenuItem::new(label.clone()).checked(id == current).on_click(
                                            move |_, _, cx| {
                                                view.update(cx, |this, cx| this.choose(second, id.clone(), cx)).ok();
                                            },
                                        ));
                                }
                                list
                            }),
                    ),
                ),
            )
            .child(div().pl(px(30.)).text_xs().text_color(p.muted).truncate().child(model))
            .child(div().pl(px(30.)).text_xs().text_color(p.faint).truncate().child(format!(
                "Led by the {}, {}",
                side.agent,
                ago(state::now() - side.started)
            )))
    }

    fn header(&self, shown: &Shown, p: Palette, cx: &mut Context<Self>) -> Div {
        let versus = &shown.versus;
        let open = self.state.read(cx).active.as_ref();
        let inside = open.is_some_and(|open| *open == versus.left.id || *open == versus.right.id);
        let why = match shown.how {
            Some(Pick::Open) => Some("The open session next to the one most like it."),
            // Following a step opened one of the two since.
            Some(Pick::Closest) if inside => None,
            Some(Pick::Closest) => Some("No other session is like the open one, so these are the two most alike."),
            None => None,
        };
        let request = match versus.same_request {
            true => format!("Both were asked: {}", versus.left.request),
            false => "They were asked different things, so compare the numbers with care.".to_owned(),
        };
        let failed = self.archive.read(cx).failed;
        v_flex()
            .gap_2()
            .children(why.map(|why| kit::note(why, p)))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    // Two columns would leave no room for the titles.
                    .when(self.narrow(), |row| row.flex_col().items_stretch())
                    .child(self.picker(shown, false, p, cx))
                    .child(
                        div().flex().flex_none().justify_center().child(
                            Button::new("versus-swap")
                                .ghost()
                                .xsmall()
                                .icon(Icon::empty().path("icons/arrow-left-right.svg"))
                                .tooltip("Swap the two sides")
                                .on_click(cx.listener(|this, _, _, cx| this.swap(cx))),
                        ),
                    )
                    .child(self.picker(shown, true, p, cx)),
            )
            .child(kit::note(request, p).line_clamp(3))
            .when(versus.left.partial || versus.right.partial, |header| {
                header.child(kit::note("Older steps are missing on one side, so its numbers are too low.", p))
            })
            .when(failed > 0, |header| {
                header.child(kit::note(format!("{} could not be read.", plural(failed, "session")), p))
            })
    }

    fn facts(&self, shown: &Shown, p: Palette, cx: &App) -> Div {
        let (a, b) = (&shown.versus.left, &shown.versus.right);
        let bars = !self.narrow();
        let ends = |side: &Side| match (side.running, side.outcome) {
            (true, _) => ("Still running", p.lime),
            (_, Some(Outcome::Succeeded)) => ("Finished", p.text),
            (_, Some(Outcome::Failed)) => ("Failed", p.coral),
            (_, Some(Outcome::Interrupted)) => ("Interrupted", p.amber),
            (_, None) => ("Not known", p.faint),
        };
        let line = |name: &'static str, cells: [(String, Hsla, Option<f64>); 2]| {
            let most = cells.iter().filter_map(|cell| cell.2).fold(0.0, f64::max);
            h_flex()
                .gap_3()
                .py_1()
                .text_sm()
                .child(div().flex_none().w(px(if bars { 128.0 } else { 84.0 })).text_color(p.muted).child(name))
                .children(cells.into_iter().map(|(text, tone, size)| {
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(tone)
                                .when(bars, |cell| cell.flex_none().w(px(104.)))
                                .child(text),
                        )
                        .when(bars, |cell| {
                            cell.child(
                                div().flex_1().children(
                                    size.filter(|_| most > 0.0)
                                        .map(|size| kit::bar((size / most) as f32, mix(p.faint, p.bg, 0.3), p)),
                                ),
                            )
                        })
                }))
        };
        let number = |name, a: f64, b: f64, text: &dyn Fn(f64) -> String| {
            line(name, [(text(a), p.text, Some(a)), (text(b), p.text, Some(b))])
        };
        let whole = |value: f64| format!("{value:.0}");
        let tests = |side: &Side| match (side.tests.all, side.tests.failed) {
            (0, _) => ("None".to_owned(), p.faint, Some(0.0)),
            (all, 0) => (all.to_string(), p.text, Some(all as f64)),
            (all, failed) => (format!("{all}, {failed} failed"), p.text, Some(all as f64)),
        };
        let failures = |side: &Side| {
            (side.failed.to_string(), if side.failed > 0 { p.coral } else { p.text }, Some(side.failed as f64))
        };
        let lines = |side: &Side| {
            let size = f64::from(side.additions + side.deletions);
            (format!("+{} -{}", side.additions, side.deletions), p.text, Some(size))
        };
        let files = |second: bool| {
            let touched = |file: &&File| if second { file.right.is_some() } else { file.left.is_some() };
            shown.versus.files.iter().filter(touched).count() as f64
        };
        let (left, right) = (ends(a), ends(b));
        let written = |side: &Side| side.tokens.output + side.tokens.reasoning;
        let heads = [false, true].map(|second| div().flex_1().child(letter(second, p)));
        kit::card(p, cx)
            .gap_0()
            .child(
                h_flex()
                    .gap_3()
                    .pb_1()
                    .child(
                        div()
                            .flex_none()
                            .w(px(if bars { 128.0 } else { 84.0 }))
                            .text_sm()
                            .font_medium()
                            .child("In numbers"),
                    )
                    .children(heads),
            )
            .child(line("How it ended", [(left.0.into(), left.1, None), (right.0.into(), right.1, None)]))
            .child(number("Time at work", a.took, b.took, &words::duration))
            .child(number("Cost", a.cost, b.cost, &kit::money))
            .child(number("Tokens", a.tokens.total(), b.tokens.total(), &kit::count))
            .child(number("Tokens written", written(a), written(b), &kit::count))
            .child(number("Agents", a.agents as f64, b.agents as f64, &whole))
            .child(number("Steps", a.steps.len() as f64, b.steps.len() as f64, &whole))
            .child(line("Failed steps", [failures(a), failures(b)]))
            .child(line("Test runs", [tests(a), tests(b)]))
            .child(number("Files changed", files(false), files(true), &whole))
            .child(line("Lines in edits", [lines(a), lines(b)]))
    }

    fn fork(&self, shown: &Shown, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let versus = &shown.versus;
        if versus.left.steps.is_empty() && versus.right.steps.is_empty() {
            return None;
        }
        let Some(fork) = &versus.fork else {
            return Some(
                kit::card(p, cx).child(kit::title("Where they went different ways", p)).child(kit::note(
                    "They did not. Every step has its match on the other side, in the same order.",
                    p,
                )),
            );
        };
        let before = match fork.common.as_slice() {
            [] => "They had done nothing the same before this.".to_owned(),
            [one] => format!("Before this, both had one step in common: {one}."),
            many => {
                let named = many.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
                let more = many.len().saturating_sub(3);
                let more = if more > 0 { format!(" and {more} more") } else { String::new() };
                format!("Before this, both had {} steps in common: {named}{more}.", many.len())
            }
        };
        let narrow = self.narrow();
        let column = |second: bool, way: &Way| {
            let side = if second { &versus.right } else { &versus.left };
            let step = way.step.and_then(|ix| Some((ix, side.steps.get(ix)?)));
            let lead = match (&way.reason, way.thought) {
                (Some(_), true) => "Its thinking",
                (Some(_), false) => "What it had said",
                (None, _) => "No thinking on record before this step.",
            };
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .child(letter(second, p))
                        .child(div().min_w_0().truncate().text_xs().text_color(p.muted).child(lead)),
                )
                .children(way.reason.clone().map(|text| {
                    div()
                        .pl_3()
                        .border_l_2()
                        .border_color(p.line_strong)
                        .text_sm()
                        .text_color(p.text)
                        .line_clamp(9)
                        .child(SharedString::from(text))
                }))
                .child(match step {
                    Some((ix, step)) => kit::row(("versus-fork", usize::from(second)), step.label.clone(), p)
                        .min_w_0()
                        .border_1()
                        .border_color(p.line)
                        .text_sm()
                        .tooltip({
                            let label = SharedString::from(step.label.clone());
                            move |window, cx| Tooltip::new(label.clone()).build(window, cx)
                        })
                        .child(square(p.tool(step.kind), p))
                        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(step.label.clone())))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_step(second, ix, cx)))
                        .into_any_element(),
                    None => kit::note("It had no more steps of its own.", p).into_any_element(),
                })
        };
        let columns = [column(false, &fork.left), column(true, &fork.right)];
        Some(
            kit::card(p, cx).child(kit::title("Where they went different ways", p)).child(kit::note(before, p)).child(
                div()
                    .flex()
                    .gap_4()
                    .when(narrow, |row| row.flex_col())
                    .children(columns.map(|column| if narrow { column.w_full() } else { column })),
            ),
        )
    }

    fn lanes(&self, shown: &Rc<Shown>, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let versus = &shown.versus;
        let (a, b) = (versus.left.steps.len(), versus.right.steps.len());
        if a + b == 0 {
            return Some(
                kit::card(p, cx)
                    .child(kit::title("Step by step", p))
                    .child(kit::note("Neither session has steps on record, so there is nothing to line up.", p)),
            );
        }
        let mark = versus.fork.as_ref().map(|fork| fork.row);
        let count = versus.pairs.len() + usize::from(mark.is_some());
        let rows = shown.clone();
        let list = uniform_list(
            "versus-steps",
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .map(|row| match mark {
                        Some(mark) if row == mark => parting(p).into_any_element(),
                        Some(mark) if row > mark => this.pair_row(&rows, row - 1, p, cx),
                        _ => this.pair_row(&rows, row, p, cx),
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.lanes)
        .h(px(STEP * count.min(STEPS_SHOWN) as f32));
        let cut = a.max(b) > versus::STEPS;
        Some(
            kit::card(p, cx)
                .child(kit::title("Step by step", p))
                .child(kit::note(
                    format!(
                        "{}, out of {a} in A and {b} in B. Select a step to go there.",
                        match versus.same {
                            1 => "1 step matches".to_owned(),
                            same => format!("{same} steps match"),
                        }
                    ),
                    p,
                ))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_x_4()
                        .text_xs()
                        .text_color(p.muted)
                        .child(joined(p.text, px(2.), "the same file, command or search"))
                        .child(joined(p.faint, px(1.), "the same kind of step"))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(div().size(px(12.)).rounded(p.corners.small).border_1().border_color(p.muted))
                                .child("where they went different ways"),
                        ),
                )
                .child(
                    h_flex()
                        .child(h_flex().flex_1().px_2().child(letter(false, p)))
                        .child(div().flex_none().w(px(24.)))
                        .child(h_flex().flex_1().px_2().child(letter(true, p))),
                )
                .child(list)
                .when(cut, |card| {
                    card.child(kit::note(format!("Only the first {} steps of each are lined up.", versus::STEPS), p))
                }),
        )
    }

    fn pair_row(&self, shown: &Shown, row: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(&Pair { left, right, fit }) = shown.versus.pairs.get(row) else {
            return div().h(px(STEP)).into_any_element();
        };
        let join = match fit {
            Fit::Same => Some((p.text, px(2.))),
            Fit::Alike => Some((p.faint, px(1.))),
            Fit::Apart => None,
        };
        h_flex()
            .h(px(STEP))
            .w_full()
            .child(self.step_cell(&shown.versus, false, left, p, cx))
            .child(
                div()
                    .flex_none()
                    .w(px(24.))
                    .px_0p5()
                    .children(join.map(|(tone, high)| div().w_full().h(high).bg(tone))),
            )
            .child(self.step_cell(&shown.versus, true, right, p, cx))
            .into_any_element()
    }

    fn step_cell(
        &self,
        versus: &Versus,
        second: bool,
        ix: Option<usize>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side = if second { &versus.right } else { &versus.left };
        let Some((ix, step)) = ix.and_then(|ix| Some((ix, side.steps.get(ix)?))) else {
            return div().flex_1().min_w_0().into_any_element();
        };
        let Step { label, failed, agent, helper, took, .. } = step;
        let tip: SharedString = match failed {
            Some(failed) => format!("{label}. {failed}."),
            None => format!("{label}. Took {}.", words::duration(*took)),
        }
        .into();
        let wide = !self.narrow();
        let parted = versus.fork.as_ref().is_some_and(|fork| {
            let way = if second { &fork.right } else { &fork.left };
            way.step == Some(ix)
        });
        kit::row((if second { "versus-b" } else { "versus-a" }, ix), label.clone(), p)
            .flex_1()
            .min_w_0()
            .h(px(STEP - 2.0))
            .text_sm()
            .border_1()
            .border_color(if parted { p.muted } else { gpui_kit::transparent_black() })
            .when(self.spot == Some((second, ix)), |cell| cell.bg(p.lifted))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .child(square(p.tool(step.kind), p))
            .child(div().flex_1().min_w_0().truncate().text_color(p.text).child(SharedString::from(label.clone())))
            .children(failed.is_some().then(|| match wide {
                true => div().flex_none().text_xs().text_color(p.coral).child("failed"),
                false => kit::dot(p.coral),
            }))
            .when(wide && *helper, |cell| {
                cell.child(div().flex_none().text_xs().text_color(p.faint).child(SharedString::from(agent.clone())))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.open_step(second, ix, cx)))
            .into_any_element()
    }

    fn files(&self, shown: &Shown, p: Palette, cx: &mut Context<Self>) -> Div {
        let files = &shown.versus.files;
        let both = files.iter().filter(|file| file.both()).count();
        let narrow = self.narrow();
        let wide = px(if narrow { 62.0 } else { 116.0 });
        let change = |change: Option<Edits>| {
            let cell = div().flex_none().w(wide).text_xs();
            match change {
                None => cell.text_color(p.faint).child(if narrow { "no" } else { "not changed" }),
                Some(Edits { additions, deletions, edits }) => cell.child(
                    h_flex()
                        .gap_1p5()
                        .child(div().text_color(p.leaf).child(format!("+{additions}")))
                        .child(
                            div()
                                .text_color(if deletions > 0 { p.coral } else { p.faint })
                                .child(format!("-{deletions}")),
                        )
                        .when(edits > 1 && !narrow, |cell| {
                            cell.child(div().text_color(p.faint).child(format!("{edits} edits")))
                        }),
                ),
            }
        };
        let limit = if self.all_files { files.len() } else { FILES_SHOWN };
        let current = shown.file.as_ref().map(|(path, _)| path.as_str());
        let rows: Vec<_> = files
            .iter()
            .take(limit)
            .enumerate()
            .map(|(ix, file)| {
                let path = file.path.clone();
                let (folder, name) = path.rsplit_once('/').map_or(("", path.as_str()), |(folder, name)| (folder, name));
                let tip = SharedString::from(path.clone());
                kit::row(("versus-file", ix), path.clone(), p)
                    .text_sm()
                    .when(current == Some(path.as_str()), |row| row.bg(p.lifted))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(div().flex_none().max_w_full().truncate().child(SharedString::from(name.to_owned())))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(p.faint)
                                    .child(SharedString::from(folder.to_owned())),
                            ),
                    )
                    .child(change(file.left))
                    .child(change(file.right))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_file(path.clone(), cx)))
            })
            .collect();
        let note = match (files.len(), both) {
            (0, _) => "Neither session changed a file.".to_owned(),
            (_, 0) => "No file was changed by both.".to_owned(),
            (_, both) => {
                format!("{} changed by both, listed first. Select a file to see its changes.", plural(both, "file"))
            }
        };
        kit::card(p, cx)
            .child(kit::title("Files", p))
            .child(kit::note(note, p))
            .when(!files.is_empty(), |card| {
                card.child(
                    h_flex()
                        .px_2()
                        .gap_2()
                        .child(div().flex_1())
                        .child(div().flex_none().w(wide).child(letter(false, p)))
                        .child(div().flex_none().w(wide).child(letter(true, p))),
                )
                .child(v_flex().children(rows))
            })
            .when(files.len() > FILES_SHOWN, |card| {
                let label = if self.all_files { "Show less".into() } else { format!("Show all {} files", files.len()) };
                card.child(h_flex().child(Button::new("versus-all-files").ghost().small().label(label).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.all_files = !this.all_files;
                        cx.notify();
                    }),
                )))
            })
    }

    fn diff(&self, shown: &Rc<Shown>, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let (path, twin) = shown.file.as_ref()?;
        let (a, b) = twin.changed;
        let note = match (twin.left.is_empty(), twin.right.is_empty()) {
            (true, true) => "The server sent no diff for this file.".to_owned(),
            (true, _) => format!("Only B changed this file, {}.", plural(b, "line")),
            (_, true) => format!("Only A changed this file, {}.", plural(a, "line")),
            _ => format!(
                "{} the same on both sides, out of {a} in A and {b} in B. They stand next to each other.",
                match twin.shared {
                    0 => "No changed line is".to_owned(),
                    1 => "1 changed line is".to_owned(),
                    shared => format!("{shared} changed lines are"),
                }
            ),
        };
        let lists: Vec<AnyElement> = if twin.left.is_empty() && twin.right.is_empty() {
            Vec::new()
        } else if self.narrow() {
            // Two columns of code do not fit, so the sides stand below each other.
            let sides = [(false, twin.left.len()), (true, twin.right.len())];
            let list = |(second, count): (bool, usize)| {
                v_flex()
                    .gap_1()
                    .child(letter(second, p))
                    .child(self.code(shown, count, Some(second), cx))
                    .into_any_element()
            };
            sides.into_iter().filter(|(_, count)| *count > 0).map(list).collect()
        } else {
            let heads = [false, true].map(|second| div().flex_1().px_2().child(letter(second, p)));
            vec![
                h_flex().gap_2().children(heads).into_any_element(),
                self.code(shown, twin.rows.len(), None, cx).into_any_element(),
            ]
        };
        Some(
            kit::card(p, cx)
                .child(kit::title(path.clone(), p).truncate())
                .child(kit::note(note, p))
                .children(lists)
                .when(twin.missing > 0, |card| {
                    let text = format!("The server sent no diff for {}.", plural(twin.missing, "more edit"));
                    card.child(kit::note(text, p))
                })
                .when(twin.left.len().max(twin.right.len()) >= versus::LINES, |card| {
                    card.child(kit::note(format!("Only the first {} lines are shown.", versus::LINES), p))
                }),
        )
    }

    /// The lines of one side, or of both next to each other.
    fn code(
        &self,
        shown: &Rc<Shown>,
        count: usize,
        only: Option<bool>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let shown = shown.clone();
        let p = Palette::of(cx);
        let second = only == Some(true);
        uniform_list(
            if second { "versus-code-b" } else { "versus-code-a" },
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let p = Palette::of(cx);
                let Some((_, twin)) = &shown.file else { return Vec::new() };
                range
                    .map(|row| {
                        let line = h_flex().h(px(CODE)).w_full().gap_2();
                        match only {
                            Some(second) => line.child(this.code_cell(twin, second, Some(row), p, cx)),
                            None => {
                                let (left, right) = twin.rows.get(row).copied().unwrap_or_default();
                                line.child(this.code_cell(twin, false, left, p, cx))
                                    .child(this.code_cell(twin, true, right, p, cx))
                            }
                        }
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.diffs[usize::from(second)])
        .h(px(CODE * count.min(CODE_SHOWN) as f32))
        .rounded(p.corners.normal)
        .border_1()
        .border_color(cx.theme().border)
    }

    fn code_cell(
        &self,
        twin: &Twin,
        second: bool,
        ix: Option<usize>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cell = div().flex_1().min_w_0().h_full().px_2().overflow_hidden().whitespace_nowrap();
        let lines = if second { &twin.right } else { &twin.left };
        let Some((ix, Line { mark, text, session, at })) = ix.and_then(|ix| Some((ix, lines.get(ix)?))) else {
            return cell.into_any_element();
        };
        let id = (if second { "versus-line-b" } else { "versus-line-a" }, ix);
        let (sign, back) = match mark {
            Mark::Edit => {
                let (session, at, state) = (session.clone(), *at, self.state.clone());
                let root = self.shown.as_ref().map_or_else(
                    || session.clone(),
                    |shown| if second { shown.versus.right.id.clone() } else { shown.versus.left.id.clone() },
                );
                return cell
                    .id(id)
                    .role(gpui_kit::Role::Button)
                    .aria_label("Go to this edit")
                    .tab_index(0)
                    .bg(p.lifted)
                    .text_xs()
                    .line_height(px(CODE))
                    .text_color(p.muted)
                    .cursor_pointer()
                    .hover(|cell| cell.text_color(p.text))
                    .focus_visible(|cell| cell.text_color(p.text))
                    .tooltip(|window, cx| Tooltip::new("Go to this edit").build(window, cx))
                    .child(format!("Edit by the {text}"))
                    .on_click(move |_, _, cx| {
                        kit::go_to(&state, &root, &session, Some(at), cx);
                    })
                    .into_any_element();
            }
            Mark::Gap => {
                return cell.text_xs().line_height(px(CODE)).text_color(p.faint).child("...").into_any_element();
            }
            Mark::Context => (" ", None),
            Mark::Add => ("+", Some(p.added)),
            Mark::Delete => ("-", Some(p.removed)),
        };
        let whole = SharedString::from(text.clone());
        cell.id(id)
            .when_some(back, |cell, back| cell.bg(back))
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(px(12.))
            .line_height(px(CODE))
            .text_color(if back.is_some() { p.text } else { p.muted })
            .when(text.chars().count() > 34, |cell| {
                cell.tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx))
            })
            .child(SharedString::from(format!("{sign} {}", text.replace('\t', "  "))))
            .into_any_element()
    }

    fn said(&self, shown: &Shown, p: Palette, cx: &App) -> Option<Div> {
        shown.said.iter().any(Option::is_some).then(|| {
            let narrow = self.narrow();
            let columns = shown.said.iter().zip([false, true]).map(|(text, second)| {
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .gap_2()
                    .when(narrow, |column| column.w_full())
                    .child(letter(second, p))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(if text.is_some() { p.text } else { p.faint })
                            .line_clamp(8)
                            .child(text.clone().unwrap_or_else(|| "Nothing yet.".into())),
                    )
            });
            kit::card(p, cx)
                .child(kit::title("What each said at the end", p))
                .child(div().flex().gap_4().when(narrow, |row| row.flex_col()).children(columns))
        })
    }
}

fn square(color: Hsla, p: Palette) -> Div {
    div().size(px(8.)).flex_none().rounded(p.corners.small).bg(color)
}

fn joined(tone: Hsla, high: Pixels, text: &'static str) -> Div {
    h_flex().gap_2().child(div().w(px(20.)).h(high).bg(tone)).child(text)
}

/// The row between the last step before the fork and the first after it.
fn parting(p: Palette) -> Div {
    let rule = || div().flex_1().h(px(1.)).bg(p.muted);
    h_flex()
        .h(px(STEP))
        .w_full()
        .gap_2()
        .child(rule())
        .child(div().flex_none().text_xs().text_color(p.text).child("Different ways from here"))
        .child(rule())
}

impl Render for Pairing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let Some(shown) = self.shown.clone() else {
            let archive = self.archive.read(cx);
            let text = match (archive.waiting, archive.cases.len()) {
                (0, 0) if archive.failed > 0 => "The past sessions could not be read. Check the connection.".to_owned(),
                (0, 0 | 1) => {
                    "Comparing needs two sessions. Give the same request to another model to see both here.".into()
                }
                (0, _) => "Looking for two sessions that are alike.".into(),
                (waiting, _) => format!("Reading past sessions, {waiting} to go."),
            };
            return kit::empty(text, p).into_any_element();
        };
        let (known, this) = (self.bounds.clone(), cx.entity());
        let measure = canvas(
            move |bounds, window, _| {
                if known.replace(bounds).size != bounds.size {
                    window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, _, _, _| {},
        );
        kit::page("versus")
            .child(self.header(&shown, p, cx).relative().child(measure.absolute().size_full()))
            .child(self.facts(&shown, p, cx))
            .children(self.fork(&shown, p, cx))
            .children(self.lanes(&shown, p, cx))
            .child(self.files(&shown, p, cx))
            .children(self.diff(&shown, p, cx))
            .children(self.said(&shown, p, cx))
            .into_any_element()
    }
}
