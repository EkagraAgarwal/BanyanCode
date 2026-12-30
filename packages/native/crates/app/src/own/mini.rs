//! A small window that stays above other apps while agents work: their trees side by side, and what the one
//! that matters most is doing.
//!
//! It opens when the user leaves the app and closes when they come back. Nothing in it moves by itself, so it
//! costs a picture a few times a second while agents work and nothing at all while they do not.

use std::time::Duration;

use banyan_client::Id;
use banyan_scene::tree::Growth;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, Context, Entity, Global, ImageSource, Pixels, Point, Role, SharedString,
    Subscription, Task, TestSupportExt, Window, WindowBounds, WindowControlArea, WindowKind, WindowOptions, div, img,
    point, px, size,
};
use serde::{Deserialize, Serialize};

use super::{Command, Feature};
use crate::settings::Settings;
use crate::state::{AppState, Signal};
use crate::theme::Palette;
use crate::views::fleet::card::{self, Bucket};
use crate::views::fleet::portrait::{self, Portraits};
use crate::views::fleet::rows::{self, Row};
use crate::views::sessions::title_of;

const KEY: &str = "mini";
const WIDE: f32 = 330.0;
const HIGH: f32 = 176.0;
/// Space to the screen's edge, and above a task bar.
const EDGE: Point<f32> = Point { x: 20.0, y: 64.0 };
/// Trees shown beside the lead's.
const MOST: usize = 6;
/// Looking at another window for a moment is not leaving.
const AWAY: Duration = Duration::from_millis(700);
/// Streaming agents change many times a second. This many pictures say the same.
const PACE: Duration = Duration::from_millis(300);

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Mini window",
    line: "Keeps your agents in sight above other apps while they work. It opens when you leave and closes when you come back.",
    commands: &[Command { id: "mini.open", label: "Open the mini window", run: open }],
    open: Some(open),
    start: Some(start),
    ..Feature::EMPTY
};

/// Where the user last put it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    place: Option<(f32, f32)>,
}

#[derive(Default)]
struct Open {
    window: Option<AnyWindowHandle>,
    /// Opened because the user left, so it closes when they come back.
    by_itself: bool,
    leaving: Option<Task<()>>,
    watcher: Option<Entity<Watcher>>,
}

impl Global for Open {}

/// Sees the user leave the app's window and come back to it.
struct Watcher {
    _activation: Subscription,
}

fn start(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let state = state.clone();
    let watcher = cx.new(|cx| Watcher {
        _activation: cx.observe_window_activation(window, move |_: &mut Watcher, window, cx| {
            if window.is_window_active() {
                let open = cx.default_global::<Open>();
                open.leaving = None;
                if open.by_itself {
                    close(cx);
                }
                return;
            }
            if !super::is_on(Settings::get(cx), KEY) {
                return;
            }
            let (state, main) = (state.clone(), window.window_handle());
            let leaving = cx.spawn(async move |_, cx| {
                cx.background_executor().timer(AWAY).await;
                cx.update(|cx| {
                    let away = main.update(cx, |_, window, _| !window.is_window_active()).unwrap_or(false);
                    let busy = {
                        let state = state.read(cx);
                        state.family().iter().any(|id| state.store.session(id).is_some_and(|known| known.run.is_live()))
                    };
                    if away && busy {
                        show(&state, true, cx);
                    }
                });
            });
            cx.default_global::<Open>().leaving = Some(leaving);
        }),
    });
    cx.default_global::<Open>().watcher = Some(watcher);
}

fn open(state: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    let state = state.clone();
    // The menu that asked for it is still closing, and that gives the app the focus back.
    cx.defer(move |cx| show(&state, false, cx));
}

fn close(cx: &mut App) {
    let open = cx.default_global::<Open>();
    (open.by_itself, open.leaving) = (false, None);
    if let Some(window) = open.window.take() {
        window.update(cx, |_, window, _| window.remove_window()).ok();
    }
}

fn show(state: &Entity<AppState>, by_itself: bool, cx: &mut App) {
    let known = cx.default_global::<Open>().window;
    if known.is_some_and(|known| cx.windows().contains(&known)) {
        cx.default_global::<Open>().by_itself &= by_itself;
        return;
    }
    let place = super::options::<Options>(Settings::get(cx), KEY).place;
    let screens: Vec<Bounds<Pixels>> = cx.displays().iter().map(|screen| screen.bounds()).collect();
    let main = cx.primary_display().map(|screen| screen.bounds()).unwrap_or_default();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds(place, &screens, main))),
        titlebar: None,
        kind: WindowKind::PopUp,
        // The user is typing somewhere else.
        focus: false,
        is_resizable: false,
        is_minimizable: false,
        ..WindowOptions::default()
    };
    let state = state.clone();
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("BanyanCode agents");
        cx.new(|cx| Mini::new(state, window, cx))
    });
    cx.spawn(async move |cx| {
        let Ok((window, _)) = opening.await else { return };
        cx.update(|cx| {
            let open = cx.default_global::<Open>();
            (open.window, open.by_itself) = (Some(window), by_itself);
        });
    })
    .detach();
}

/// Where the user left it, or the lower right corner when that is on no screen any more.
fn bounds(place: Option<(f32, f32)>, screens: &[Bounds<Pixels>], main: Bounds<Pixels>) -> Bounds<Pixels> {
    let own = size(px(WIDE), px(HIGH));
    let middle = |at: Point<Pixels>| point(at.x + own.width * 0.5, at.y + own.height * 0.5);
    let kept =
        place.map(|(x, y)| point(px(x), px(y))).filter(|at| screens.iter().any(|screen| screen.contains(&middle(*at))));
    let corner = main.bottom_right();
    let at = kept.unwrap_or(point(corner.x - own.width - px(EDGE.x), corner.y - own.height - px(EDGE.y)));
    Bounds::new(at, own)
}

struct Mini {
    state: Entity<AppState>,
    portraits: Entity<Portraits>,
    pointed: Option<Id>,
    place: Option<(f32, f32)>,
    waiting: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Mini {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let portraits = cx.new(|_| Portraits::default());
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active => cx.notify(),
                _ if this.waiting.is_some() => {}
                _ => {
                    this.waiting = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(PACE).await;
                        this.update(cx, |this, cx| {
                            this.waiting = None;
                            cx.notify();
                        })
                        .ok();
                    }))
                }
            }),
            cx.observe(&portraits, |_, _, cx| cx.notify()),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            cx.observe_window_bounds(window, |this, window, _| {
                let at = window.bounds().origin;
                this.place = Some((at.x.into(), at.y.into()));
            }),
            // Written once, when it closes, not on every step of a drag.
            cx.on_release(|this, cx| {
                this.portraits.update(cx, |portraits, cx| portraits.keep(&[], cx));
                let Some(place) = this.place else { return };
                Settings::change(cx, |settings| {
                    super::set_options(settings, KEY, &Options { place: Some(place) });
                });
            }),
        ];
        Self { state, portraits, pointed: None, place: None, waiting: None, _subscriptions: subscriptions }
    }

    /// Back to the app, at this agent when one is given.
    fn go(&self, agent: Option<Id>, cx: &mut Context<Self>) {
        if let Some(agent) = agent {
            self.state.update(cx, |state, cx| {
                let lead = state.active.as_ref() == Some(&agent);
                state.focus_on((!lead).then_some(agent), cx);
            });
        }
        let Some(main) = super::main_window(cx) else { return };
        cx.defer(move |cx| {
            main.update(cx, |_, window, _| window.activate_window()).ok();
            close(cx);
        });
    }

    fn tree(&self, p: Palette, row: &Row, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = row.card.id.clone();
        let look = rows::look(p, &row.card, cx);
        let grow = if row.card.is_lead { 1.18 } else { 0.78 };
        let failed = look.state == Growth::Failed;
        let resting = matches!(row.card.bucket, Bucket::Done | Bucket::Stopped) && !row.card.is_lead && !failed;
        let picture = self.portraits.update(cx, |portraits, cx| portraits.of(&id, look, cx));
        let (over, went) = (id.clone(), id.clone());
        div()
            .id(SharedString::from(format!("mini-{id}")))
            .test_support()
            .flex()
            .flex_col()
            .role(Role::Button)
            .aria_label(row.card.title.clone())
            .items_center()
            .gap_1()
            .cursor_pointer()
            .tab_index(0)
            .focus_visible(|tree| tree.bg(p.lifted))
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                match inside {
                    true => this.pointed = Some(over.clone()),
                    false if this.pointed.as_ref() == Some(&over) => this.pointed = None,
                    false => return,
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.go(Some(went.clone()), cx)))
            .child(
                div()
                    .w(px(portrait::SIZE.0 * grow))
                    .h(px(portrait::SIZE.1 * grow))
                    .when(resting, |tree| tree.opacity(0.55))
                    .children(picture.map(|picture| img(ImageSource::Render(picture)).size_full())),
            )
            .child(div().w(px(16.)).h(px(3.)).rounded(px(1.5)).bg(rows::tone(p, &row.card)))
    }
}

/// Who the lines are about when nobody is pointed at: whoever needs the user, then the agent that did something last.
fn speaker(rows: &[Row]) -> Option<&Row> {
    let last = |row: &&Row| row.card.steps.last().map_or(0.0, |step| step.at);
    let of = |bucket: Bucket| rows.iter().filter(move |row| row.card.bucket == bucket);
    of(Bucket::NeedsYou)
        .next()
        .or_else(|| of(Bucket::Working).max_by(|a, b| last(a).total_cmp(&last(b))))
        .or_else(|| rows.first())
}

impl Render for Mini {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let state = self.state.read(cx);
        let earlier = state.earlier();
        let ids = state.family().into_iter().filter(|id| !earlier.contains(id));
        let rows: Vec<Row> = ids.filter_map(|id| Row::of(state, &id, false)).collect();
        let root = state.active.as_ref().and_then(|id| state.store.session(id));
        let title = SharedString::from(root.map_or("No session is open", |root| title_of(root.info.title.as_deref())));
        let working = rows.iter().filter(|row| row.card.working).count();
        let asks = rows.iter().any(|row| row.card.bucket == Bucket::NeedsYou);
        let cost: f64 = rows.iter().map(|row| row.card.cost).sum();
        let count = match working {
            0 if asks => "Waiting for you".to_owned(),
            0 => "Finished".to_owned(),
            working => format!("{working} working"),
        };
        let note = if cost > 0.0 { format!("{count}, {}", card::money(cost)) } else { count };
        let pointed = self.pointed.as_ref().and_then(|id| rows.iter().find(|row| row.card.id == *id));
        let about = pointed.or_else(|| speaker(&rows));
        let (name, words, tone) = about.map_or_else(Default::default, |row| {
            (
                row.card.title.clone(),
                row.card.quiet.clone().unwrap_or_else(|| row.card.words.clone()),
                rows::tone(p, &row.card),
            )
        });
        let shown = rows.iter().filter(|row| !row.card.is_lead).count().min(MOST);
        let more = rows.len().saturating_sub(shown + 1);
        let trees: Vec<_> = rows.iter().take(shown + 1).map(|row| self.tree(p, row, cx).into_any_element()).collect();
        let speaker = about.map(|row| row.card.id.clone());
        div()
            .id("mini")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .bg(p.bg)
            .text_color(p.text)
            .border_1()
            .border_color(if asks { p.amber } else { p.line_strong })
            .child(
                h_flex()
                    .flex_none()
                    .h(px(32.))
                    .pl_3()
                    .pr_1()
                    .gap_2()
                    .window_control_area(WindowControlArea::Drag)
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.muted).child(title))
                    .child(div().flex_none().text_xs().text_color(if asks { p.amber } else { p.muted }).child(note))
                    .child(
                        Button::new("mini-close")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .on_click(cx.listener(|_, _, _, cx| cx.defer(close))),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .px_3()
                    .pb_1()
                    .gap_1()
                    .items_end()
                    .justify_center()
                    .children(trees)
                    .when(more > 0, |trees| {
                        trees.child(div().pb_2().text_xs().text_color(p.muted).child(format!("+{more}")))
                    }),
            )
            .child(
                v_flex()
                    .id("mini-words")
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .tab_index(0)
                    .flex_none()
                    .px_3()
                    .py_2()
                    .cursor_pointer()
                    .hover(|words| words.bg(p.lifted))
                    .focus_visible(|words| words.bg(p.lifted))
                    .on_click(cx.listener(move |this, _, _, cx| this.go(speaker.clone(), cx)))
                    .child(div().truncate().text_sm().font_medium().child(name))
                    .child(div().truncate().text_xs().text_color(tone).child(words)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(x: f32, y: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(1920.), px(1080.)))
    }

    #[test]
    fn it_opens_where_the_user_left_it_as_long_as_that_screen_is_there() {
        let screens = [screen(0.0, 0.0), screen(1920.0, 0.0)];
        let corner = bounds(None, &screens, screens[0]);
        assert_eq!(corner.origin, point(px(1920. - WIDE - EDGE.x), px(1080. - HIGH - EDGE.y)));
        assert_eq!(bounds(Some((2400.0, 40.0)), &screens, screens[0]).origin, point(px(2400.), px(40.)));
        assert_eq!(bounds(Some((2400.0, 40.0)), &screens[..1], screens[0]), corner);
    }
}
