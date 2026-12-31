//! Split view: two stages at once, side by side or stacked, with a divider to drag.
//!
//! The main side is `AppState::stage`. The other side is kept in the settings. Every stage view
//! exists once, so showing on one side what the other side has trades their places.

use std::cell::Cell;

use gpui_kit::assets::IconName;
use gpui_kit::base::{ElementExt, TestSupportExt};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::resizable::resize_handle;
use gpui_kit::component::{Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Axis, Bounds, DragMoveEvent, Empty, Entity, FocusHandle, Global, KeyDownEvent, Pixels, Role,
    SharedString, Size, Window, div, px, relative,
};
use serde::{Deserialize, Serialize};

use crate::own::{self, Command, Feature};
use crate::settings::Settings;
use crate::shell::{ShowFleet, ShowFollow, ShowGrove, ShowInsight, ShowMap, ShowPlan, ShowReview, ShowTerminal};
use crate::state::{AppState, Signal, Stage};
use crate::theme::Palette;

const KEY: &str = "split";

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Split view",
    line: "Two stages at once, side by side or stacked. Start it with the buttons beside the tabs.",
    commands: &[
        Command { id: "split-right", label: "Split right", run: |state, _, cx| split(state, false, cx) },
        Command { id: "split-down", label: "Split down", run: |state, _, cx| split(state, true, cx) },
        Command { id: "split-swap", label: "Swap sides", run: |state, _, cx| swap(state, cx) },
        Command { id: "split-close", label: "Close split", run: |_, _, cx| close(cx) },
        Command { id: "split-focus", label: "Focus other side", run: focus_other },
    ],
    open: Some(|state, window, cx| {
        window.close_all_dialogs(cx);
        split(state, false, cx);
    }),
    start: Some(start),
    ..Feature::EMPTY
};

/// The narrowest a side may get beside the other before they stack instead.
const SIDE: f32 = 290.0;
/// The least a side keeps while the divider moves.
const MIN_WIDTH: f32 = 220.0;
const MIN_HEIGHT: f32 = 130.0;
/// What a tab row with all names needs, without and with buttons at its end.
const NAMES: f32 = 442.0;
const NAMES_AND_BUTTONS: f32 = 528.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    /// Key of the stage on the other side. None while there is no split.
    other: Option<String>,
    down: bool,
    /// The main side's share of the space.
    ratio: f32,
}

impl Default for Options {
    fn default() -> Self {
        Self { other: None, down: false, ratio: 0.5 }
    }
}

fn key(stage: Stage) -> &'static str {
    match stage {
        Stage::Grove => "grove",
        Stage::Plan => "plan",
        Stage::Map => "map",
        Stage::Fleet => "agents",
        Stage::Review => "review",
        Stage::Terminal => "terminal",
        Stage::Insight => "insight",
        Stage::Follow => "follow",
    }
}

fn label(stage: Stage) -> &'static str {
    Stage::ALL.iter().find(|(known, _)| *known == stage).map_or("", |(_, label)| label)
}

pub fn icon(stage: Stage) -> IconName {
    match stage {
        Stage::Grove => IconName::TreePine,
        Stage::Plan => IconName::ListTodo,
        Stage::Map => IconName::Building2,
        Stage::Fleet => IconName::Bot,
        Stage::Review => IconName::FileDiff,
        Stage::Terminal => IconName::SquareTerminal,
        Stage::Insight => IconName::Lightbulb,
        Stage::Follow => IconName::Eye,
    }
}

impl Options {
    /// The stage beside `main`, never `main` itself. An unknown name means there is no split.
    fn beside(&self, main: Stage) -> Option<Stage> {
        let other = self.other.as_deref()?;
        let (stage, _) = Stage::ALL.into_iter().find(|(stage, _)| key(*stage) == other)?;
        Some(if stage == main { partner(main) } else { stage })
    }

    /// The main side moved from `last` to `now`. If the other side had `now`, it takes `last`.
    fn moved(&self, last: Stage, now: Stage) -> Option<Self> {
        let trades = last != now && self.other.as_deref() == Some(key(now));
        trades.then(|| Self { other: Some(key(last).into()), ..self.clone() })
    }
}

/// What to open beside a stage when nothing was chosen yet.
fn partner(main: Stage) -> Stage {
    if main == Stage::Review { Stage::Grove } else { Stage::Review }
}

/// How the sides fit in the space there is.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fit {
    down: bool,
    ratio: f32,
    /// Only the chosen tab keeps its name, the others are icons.
    short_main: bool,
    short_other: bool,
}

fn fit(options: &Options, width: f32, height: f32) -> Fit {
    // Not measured yet: the next frame knows better.
    let known = width > 0.0 && height > 0.0;
    let down = options.down || (known && width < SIDE * 2.0);
    let (length, least) = if down { (height, MIN_HEIGHT) } else { (width, MIN_WIDTH) };
    let edge = if known { (least / length).min(0.5) } else { 0.0 };
    let ratio = if options.ratio.is_finite() { options.ratio.clamp(edge, 1.0 - edge) } else { 0.5 };
    let (main, other) = if down { (width, width) } else { (width * ratio, width * (1.0 - ratio)) };
    Fit { down, ratio, short_main: known && main < NAMES, short_other: known && other < NAMES_AND_BUTTONS }
}

struct Sides {
    main_focus: FocusHandle,
    other_focus: FocusHandle,
    divider_focus: FocusHandle,
    last: Stage,
    /// The main stage while the other side's view is being told that it shows, see [`wake`].
    waking: Option<Stage>,
    size: Size<Pixels>,
}

impl Global for Sides {}

fn options(cx: &App) -> Options {
    own::options(Settings::get(cx), KEY)
}

fn change(cx: &mut App, edit: impl FnOnce(&mut Options)) {
    let mut next = options(cx);
    edit(&mut next);
    Settings::change(cx, |settings| own::set_options(settings, KEY, &next));
}

fn start(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let last = state.read(cx).stage;
    let (main_focus, other_focus, divider_focus) = (cx.focus_handle(), cx.focus_handle(), cx.focus_handle());
    cx.set_global(Sides { main_focus, other_focus, divider_focus, last, waking: None, size: Size::default() });
    window
        .subscribe(state, cx, |state, signal, window, cx| match signal {
            Signal::Stage if cx.global::<Sides>().waking.is_none() => {
                let now = state.read(cx).stage;
                let last = std::mem::replace(&mut cx.global_mut::<Sides>().last, now);
                if own::is_on(Settings::get(cx), KEY)
                    && let Some(next) = options(cx).moved(last, now)
                {
                    change(cx, |options| *options = next);
                }
            }
            Signal::Active | Signal::Connection => wake(&state, false, window, cx),
            _ => {}
        })
        .detach();
    let watched = state.clone();
    let seen = Cell::new(None);
    window
        .observe_global::<Settings>(cx, move |window, cx| {
            let on = own::is_on(Settings::get(cx), KEY);
            let other = options(cx).beside(watched.read(cx).stage).filter(|_| on);
            if seen.replace(other) != other {
                wake_soon(&watched, window, cx);
            }
        })
        .detach();
    wake_soon(state, window, cx);
}

fn wake_soon(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let state = state.clone();
    window.defer(cx, move |window, cx| wake(&state, false, window, cx));
}

/// Review and the code map load when they become the main stage. On the other side they never do,
/// so for one frame the state says so. What is drawn stays put meanwhile.
fn wake(state: &Entity<AppState>, take_focus: bool, window: &mut Window, cx: &mut App) {
    let main = state.read(cx).stage;
    if !own::is_on(Settings::get(cx), KEY) || cx.global::<Sides>().waking.is_some() {
        return;
    }
    let Some(other) = options(cx).beside(main).filter(|other| matches!(other, Stage::Review | Stage::Map)) else {
        return;
    };
    let focus = window.focused(cx).filter(|_| !take_focus);
    cx.global_mut::<Sides>().waking = Some(main);
    state.update(cx, |state, cx| state.show(other, cx));
    let state = state.clone();
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, cx| {
            state.update(cx, |state, cx| state.show(main, cx));
            if let Some(focus) = focus {
                window.focus(&focus, cx);
            }
            window.defer(cx, |_, cx| cx.global_mut::<Sides>().waking = None);
        });
    });
}

fn split(state: &Entity<AppState>, down: bool, cx: &mut App) {
    let main = state.read(cx).stage;
    change(cx, |options| {
        let other = options.beside(main).unwrap_or_else(|| partner(main));
        *options = Options { other: Some(key(other).into()), down, ..options.clone() };
    });
}

fn close(cx: &mut App) {
    change(cx, |options| options.other = None);
}

fn swap(state: &Entity<AppState>, cx: &mut App) {
    let Some(other) = options(cx).beside(state.read(cx).stage) else { return };
    // A name that fell back to its partner is written down first, so the trade finds it.
    change(cx, |options| options.other = Some(key(other).into()));
    state.update(cx, |state, cx| state.show(other, cx));
}

fn choose(state: &Entity<AppState>, stage: Stage, cx: &mut App) {
    if stage == state.read(cx).stage {
        return swap(state, cx);
    }
    change(cx, |options| options.other = Some(key(stage).into()));
}

fn focus_other(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if options(cx).beside(state.read(cx).stage).is_none() {
        return;
    }
    let sides = cx.global::<Sides>();
    let to_main = sides.other_focus.contains_focused(window, cx);
    let handle = if to_main { sides.main_focus.clone() } else { sides.other_focus.clone() };
    window.focus(&handle, cx);
    if !to_main {
        wake(state, true, window, cx);
    }
}

struct Divider;

/// The stage the shell calls current. The one-frame visit of [`wake`] does not count.
pub fn main_stage(stage: Stage, cx: &App) -> Stage {
    cx.try_global::<Sides>().and_then(|sides| sides.waking).unwrap_or(stage)
}

/// Whether a stage is on screen, on either side.
pub fn shows(state: &AppState, stage: Stage, cx: &App) -> bool {
    state.stage == stage
        || (own::is_on(Settings::get(cx), KEY) && options(cx).beside(state.stage).is_some_and(|other| other == stage))
}

/// Lays out the main stage under its tabs, and the other side when there is one.
pub fn around(
    state: &Entity<AppState>,
    main: Stage,
    row: AnyElement,
    view: impl Fn(Stage) -> AnyElement,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let p = Palette::of(cx);
    let column = |row: AnyElement, view: AnyElement| {
        let row = div().flex_none().border_b_1().border_color(p.line).child(row);
        v_flex().size_full().min_w_0().min_h_0().child(row).child(div().flex_1().min_h_0().child(view))
    };
    if !own::is_on(Settings::get(cx), KEY) || !cx.has_global::<Sides>() {
        return column(row, view(main)).into_any_element();
    }
    let options = options(cx);
    let Sides { main_focus, other_focus, divider_focus, size, .. } = cx.global::<Sides>();
    let (main_focus, other_focus, divider_focus) = (main_focus.clone(), other_focus.clone(), divider_focus.clone());
    let size = *size;
    let fit = fit(&options, size.width.into(), size.height.into());
    let measured = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        if bounds.size == size {
            return;
        }
        cx.global_mut::<Sides>().size = bounds.size;
        window.defer(cx, |window, _| window.refresh());
    };

    let Some(other) = options.beside(main) else {
        let short = size.width > px(0.) && f32::from(size.width) < NAMES + 74.0;
        let row =
            if short { h_flex().h(px(40.)).px_1().child(tabs(state, main, main, true, p)).into_any() } else { row };
        let buttons = h_flex()
            .flex_none()
            .pr_3()
            .gap(px(2.))
            .child(
                button("split-right", IconName::Columns2, "Split right")
                    .on_click(on(state, |s, cx| split(s, false, cx))),
            )
            .child(button("split-down", IconName::Rows2, "Split down").on_click(on(state, |s, cx| split(s, true, cx))));
        let row = h_flex().flex_none().child(div().flex_1().min_w_0().child(row)).child(buttons);
        return div()
            .size_full()
            .child(column(row.into_any_element(), view(main)))
            .on_prepaint(measured)
            .into_any_element();
    };

    let row = if fit.short_main {
        h_flex().h(px(40.)).flex_none().px_1().child(tabs(state, main, main, true, p)).into_any_element()
    } else {
        row
    };
    let turn = if fit.down { ("Side by side", IconName::Columns2) } else { ("Stacked", IconName::Rows2) };
    let (down, turns) = (options.down, f32::from(size.width) >= SIDE * 2.0);
    let swap_icon = if fit.down { IconName::ArrowUpDown } else { IconName::ArrowLeftRight };
    let other_row = h_flex()
        .h(px(40.))
        .flex_none()
        .pl_1()
        .pr_3()
        .gap(px(2.))
        .child(tabs(state, other, main, fit.short_other, p))
        .child(div().flex_1())
        .child(button("split-swap", swap_icon, "Swap sides").on_click(on(state, swap)))
        // Where side by side does not fit, turning would change nothing.
        .when(turns, |row| {
            row.child(button("split-turn", turn.1, turn.0).on_click(on(state, move |s, cx| split(s, !down, cx))))
        })
        .child(button("split-close", IconName::X, "Close split").on_click(|_, _, cx| close(cx)));

    let mark = |focus: &FocusHandle, window: &Window, cx: &App| {
        // Which side the stage shortcuts act on, once the keyboard is in one of them.
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(2.))
            .when(focus.contains_focused(window, cx), |mark| mark.bg(p.line_strong))
    };
    let main_side = div()
        .id("split-main")
        .relative()
        .track_focus(&main_focus)
        .flex_none()
        .overflow_hidden()
        .map(|side| if fit.down { side.w_full().h(relative(fit.ratio)) } else { side.h_full().w(relative(fit.ratio)) })
        .child(column(row, view(main)))
        .child(mark(&main_focus, window, cx));
    let pick = |stage: Stage| {
        let state = state.clone();
        move |window: &mut Window, cx: &mut App| {
            // The view that had the keyboard may go away with this.
            let handle = cx.global::<Sides>().other_focus.clone();
            window.focus(&handle, cx);
            choose(&state, stage, cx);
        }
    };
    let (grove, plan, map, fleet, review, terminal, insight, follow) = (
        pick(Stage::Grove),
        pick(Stage::Plan),
        pick(Stage::Map),
        pick(Stage::Fleet),
        pick(Stage::Review),
        pick(Stage::Terminal),
        pick(Stage::Insight),
        pick(Stage::Follow),
    );
    let axis = if fit.down { Axis::Vertical } else { Axis::Horizontal };
    let other_side = div()
        .id("split-other")
        .relative()
        .track_focus(&other_focus)
        .flex_1()
        .min_w_0()
        .min_h_0()
        // The stage shortcuts act on the side that has the keyboard.
        .on_action(move |_: &ShowGrove, window, cx| grove(window, cx))
        .on_action(move |_: &ShowPlan, window, cx| plan(window, cx))
        .on_action(move |_: &ShowMap, window, cx| map(window, cx))
        .on_action(move |_: &ShowFleet, window, cx| fleet(window, cx))
        .on_action(move |_: &ShowReview, window, cx| review(window, cx))
        .on_action(move |_: &ShowTerminal, window, cx| terminal(window, cx))
        .on_action(move |_: &ShowInsight, window, cx| insight(window, cx))
        .on_action(move |_: &ShowFollow, window, cx| follow(window, cx))
        .child(div().size_full().overflow_hidden().child(column(other_row.into_any_element(), view(other))))
        .child(mark(&other_focus, window, cx))
        .child(
            resize_handle::<Divider, Empty>("split-divider", axis)
                .track_focus(&divider_focus)
                .tab_index(0)
                .role(Role::Splitter)
                .aria_label("Divider between the two sides")
                .focus_visible(|handle| handle.bg(p.lifted))
                .on_drag(Divider, |_, _, _, cx| cx.new(|_| Empty))
                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                    let step = match event.keystroke.key.as_str() {
                        "left" | "up" => -0.04,
                        "right" | "down" => 0.04,
                        _ => return,
                    };
                    cx.stop_propagation();
                    change(cx, |options| options.ratio = fit.ratio + step);
                })
                .on_click(|event, _, cx| {
                    if event.click_count() == 2 {
                        change(cx, |options| options.ratio = 0.5);
                    }
                }),
        );
    div()
        .id("split")
        .size_full()
        .flex()
        .when(fit.down, |split| split.flex_col())
        .on_drag_move(move |event: &DragMoveEvent<Divider>, _, cx| {
            let (at, bounds) = (event.event.position, event.bounds);
            let ratio = if fit.down {
                (at.y - bounds.top()) / bounds.size.height
            } else {
                (at.x - bounds.left()) / bounds.size.width
            };
            if ratio.is_finite() {
                change(cx, |options| options.ratio = ratio.clamp(0.1, 0.9));
            }
        })
        .child(main_side)
        .child(other_side)
        .on_prepaint(measured)
        .into_any_element()
}

fn on(
    state: &Entity<AppState>,
    run: impl Fn(&Entity<AppState>, &mut App) + 'static,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
    let state = state.clone();
    move |_, _, cx| run(&state, cx)
}

fn button(id: &'static str, icon: IconName, tip: &'static str) -> Button {
    Button::new(id).ghost().small().icon(Icon::new(icon)).tooltip(tip)
}

/// The tabs of one side, in the shell's style. `main` tells which side they belong to.
fn tabs(state: &Entity<AppState>, current: Stage, main: Stage, short: bool, p: Palette) -> impl IntoElement {
    let is_main = current == main;
    let tabs = Stage::ALL.map(|(stage, _)| {
        let active = stage == current;
        let name = label(stage);
        let state = state.clone();
        let spoken = if is_main { SharedString::from(name) } else { format!("{name} on the other side").into() };
        let tab = div()
            .id(SharedString::from(format!("split-{}-{}", if is_main { "main" } else { "other" }, key(stage))))
            .role(Role::Tab)
            .aria_label(spoken)
            .aria_selected(active)
            .tab_index(0)
            .h(px(40.))
            .flex()
            .items_center()
            .text_sm()
            .cursor_pointer()
            .border_b_2()
            .border_color(if active { p.text } else { gpui_kit::transparent_black() })
            .text_color(if active { p.text } else { p.muted })
            .hover(|tab| tab.text_color(p.text))
            .focus_visible(|tab| tab.bg(p.lifted));
        let tab = if short && !active {
            tab.px_2()
                .child(Icon::new(icon(stage)).size(px(15.)))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(name).build(window, cx))
        } else {
            tab.px(px(11.)).child(name)
        };
        tab.on_click(move |_, _, cx| {
            if is_main {
                return state.update(cx, |state, cx| state.show(stage, cx));
            }
            choose(&state, stage, cx);
        })
        .test_support()
    });
    h_flex().flex_none().children(tabs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(other: Option<&str>) -> Options {
        Options { other: other.map(Into::into), ..Options::default() }
    }

    #[test]
    fn a_stage_is_never_on_both_sides() {
        for (main, _) in Stage::ALL {
            for (other, _) in Stage::ALL {
                assert_ne!(with(Some(key(other))).beside(main), Some(main));
            }
        }
        assert_eq!(with(Some("terminal")).beside(Stage::Map), Some(Stage::Terminal));
        assert_eq!(with(None).beside(Stage::Map), None);
        assert_eq!(with(Some("gone")).beside(Stage::Map), None);
    }

    #[test]
    fn showing_the_other_side_trades_places() {
        let traded = with(Some("review")).moved(Stage::Grove, Stage::Review).unwrap();
        assert_eq!(traded.beside(Stage::Review), Some(Stage::Grove));
        assert_eq!(traded.moved(Stage::Review, Stage::Grove).unwrap(), with(Some("review")));
        assert_eq!(with(Some("review")).moved(Stage::Grove, Stage::Map), None);
        assert_eq!(with(Some("review")).moved(Stage::Review, Stage::Review), None);
        assert_eq!(with(None).moved(Stage::Grove, Stage::Review), None);
    }

    #[test]
    fn stacks_when_narrow_and_keeps_both_sides_usable() {
        let options = with(Some("review"));
        assert!(!fit(&options, 750.0, 700.0).down);
        assert!(fit(&options, 330.0, 440.0).down);
        assert!(fit(&Options { down: true, ..options.clone() }, 1200.0, 700.0).down);
        let squeezed = fit(&Options { ratio: 0.95, ..options.clone() }, 750.0, 700.0);
        assert!((750.0 * (1.0 - squeezed.ratio) - MIN_WIDTH).abs() < 0.1);
        assert_eq!(fit(&Options { ratio: f32::NAN, ..options.clone() }, 750.0, 700.0).ratio, 0.5);
        assert_eq!(fit(&options, 200.0, 100.0).ratio, 0.5);
        assert_eq!(fit(&options, 0.0, 0.0), Fit { down: false, ratio: 0.5, short_main: false, short_other: false });
    }

    #[test]
    fn tab_names_shorten_only_where_they_do_not_fit() {
        let wide = fit(&with(Some("review")), 1100.0, 700.0);
        assert!(!wide.short_main && !wide.short_other);
        let tight = fit(&with(Some("review")), 1000.0, 700.0);
        assert!(!tight.short_main && tight.short_other);
        assert!(fit(&with(Some("review")), 600.0, 700.0).short_main);
    }

    #[test]
    fn damaged_options_mean_no_split() {
        let mut settings = Settings::default();
        settings.extras.insert(KEY.into(), serde_json::json!({ "on": true, "other": 4 }));
        assert_eq!(own::options::<Options>(&settings, KEY), Options::default());
    }
}
