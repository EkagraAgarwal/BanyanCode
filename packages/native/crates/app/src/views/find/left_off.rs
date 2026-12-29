//! A slim card in the chat that says what happened while the user was away, and takes them there.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use banyan_client::seen::{Look, Missed, Seen, Watch, long_ago, missed};
use banyan_client::{Change, Id, Millis};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Global, Hsla, KeyBinding, Subscription, Task, WeakEntity, Window, actions, div, px,
};

use super::{Feature, Reach};
use crate::settings::{self, Settings};
use crate::state::{Signal, now};
use crate::theme::Palette;

actions!(banyan_find, [FirstNew]);

pub const FEATURE: Feature = Feature {
    id: "left-off",
    label: "Pick up where you left off",
    line: "When you come back to a session, the chat says what is new and takes you to it.",
    action: || Box::new(FirstNew),
    keys: |cx| cx.bind_keys([KeyBinding::new("alt-n", FirstNew, None)]),
    make: |reach, window, cx| {
        let view = cx.new(|cx| LeftOff::new(reach, window, cx));
        cx.set_global(Shown(view.downgrade()));
        view.into()
    },
    listen: |root, view| {
        let Ok(view) = view.clone().downcast::<LeftOff>() else { return root };
        root.on_action(move |_: &FirstNew, _, cx| {
            view.update(cx, |view, cx| {
                if !view.go(Target::New, cx) {
                    cx.propagate();
                }
            })
        })
    },
};

/// Often enough that a crash loses little, rarely enough to stay off the disk.
const SAVE_AFTER: Duration = Duration::from_secs(5);

/// How the chat finds the card.
struct Shown(WeakEntity<LeftOff>);

impl Global for Shown {}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    New,
    Problem,
}

struct Card {
    session: Id,
    seen: Seen,
    /// When the user came back.
    until: Millis,
    missed: Missed,
    /// The new steps, or the problem, was already looked at.
    visited: Option<Target>,
}

pub struct LeftOff {
    reach: Reach,
    watch: Watch,
    /// The file was read. Nothing is judged before that.
    loaded: bool,
    card: Option<Card>,
    saving: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl LeftOff {
    fn new(reach: Reach, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe_in(&reach.state, window, |this, _, signal, window, cx| match signal {
                Signal::Store(Change::Transcript(_) | Change::Sessions | Change::Permissions | Change::Forms) => {
                    this.look(window.is_window_active(), cx);
                    this.count(cx);
                }
                Signal::Store(Change::Message { .. }) | Signal::Active | Signal::Playhead => {
                    this.look(window.is_window_active(), cx)
                }
                _ => {}
            }),
            cx.observe_window_activation(window, |this, window, cx| this.look(window.is_window_active(), cx)),
            cx.observe_global_in::<Settings>(window, |this, window, cx| this.look(window.is_window_active(), cx)),
            // Closing the window drops this view, which is the last chance to write.
            cx.on_release(|this, cx| {
                this.watch(false, cx);
                if this.loaded {
                    write(this.watch.clone());
                }
            }),
        ];
        let read = cx.background_executor().spawn(async { read() });
        cx.spawn_in(window, async move |this, cx| {
            let seen = read.await;
            this.update_in(cx, |this, window, cx| {
                this.watch = Watch::new(seen);
                this.loaded = true;
                this.look(window.is_window_active(), cx);
            })
            .ok();
        })
        .detach();
        Self { reach, watch: Watch::default(), loaded: false, card: None, saving: None, _subscriptions: subscriptions }
    }

    /// Tells the watch what the user sees now.
    fn watch(&mut self, active: bool, cx: &App) -> Option<(Id, Seen)> {
        let state = self.reach.state.read(cx);
        let session = state.active.as_ref().filter(|_| Settings::get(cx).show_chat);
        let follows = state.is_live() && self.reach.chat.read(cx).reading(cx).is_none();
        let seen = self.watch.look(Look { session, active, follows }, &state.store, now());
        session.cloned().zip(seen)
    }

    fn look(&mut self, active: bool, cx: &mut Context<Self>) {
        if !self.loaded {
            return;
        }
        let back = self.watch(active, cx);
        self.save_soon(cx);
        let open = self.reach.state.read(cx).active.clone();
        if self.card.as_ref().is_some_and(|card| Some(&card.session) != open.as_ref()) {
            self.card = None;
        }
        let Some((session, seen)) = back else { return };
        // A card nobody acted on keeps counting from where it did.
        let seen = self.card.take().map_or(seen, |card| card.seen);
        self.card = Some(Card { session, seen, until: now(), missed: Missed::default(), visited: None });
        self.count(cx);
    }

    /// Counts again, because messages may load long after the session opened.
    fn count(&mut self, cx: &mut Context<Self>) {
        let Some(card) = &mut self.card else { return };
        let found = missed(&self.reach.state.read(cx).store, &card.session, &card.seen, card.until);
        if found != card.missed {
            card.missed = found;
            self.redraw(cx);
        }
    }

    /// The card is drawn by the chat, between the transcript and the composer.
    fn redraw(&self, cx: &mut Context<Self>) {
        self.reach.chat.update(cx, |_, cx| cx.notify());
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.card = None;
        self.redraw(cx);
    }

    /// False when there is nothing to go to.
    fn go(&mut self, target: Target, cx: &mut Context<Self>) -> bool {
        let Some(card) = &mut self.card else { return false };
        let place = match target {
            Target::New => card.missed.first.clone(),
            Target::Problem => card.missed.problem.clone(),
        };
        let Some(place) = place else { return false };
        let both = card.missed.problem.is_some() && card.missed.problem != card.missed.first;
        if !both || card.visited.is_some_and(|visited| visited != target) {
            self.card = None;
        } else {
            card.visited = Some(target);
        }
        self.redraw(cx);
        self.reach.go(place, cx);
        true
    }

    fn save_soon(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            return;
        }
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            this.update(cx, |this, cx| {
                this.saving = None;
                let watch = this.watch.clone();
                cx.background_executor().spawn(async move { write(watch) }).detach();
            })
            .ok();
        }));
    }
}

impl Render for LeftOff {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The card for the chat to draw, or None when there is no news. `clock` writes a time of day.
pub fn bar(clock: fn(Millis) -> String, cx: &App) -> Option<AnyElement> {
    let view = cx.try_global::<Shown>()?.0.clone();
    let left_off = view.upgrade()?;
    let left_off = left_off.read(cx);
    let card = left_off.card.as_ref().filter(|card| card.missed.is_news())?;
    if !left_off.reach.state.read(cx).is_live() {
        return None;
    }
    let p = Palette::of(cx);
    let when = long_ago(card.seen.at, card.until).unwrap_or_else(|| format!("since {}", clock(card.seen.at)));
    let missed = &card.missed;
    let tone = match (missed.failed, missed.waiting) {
        (0, 0) => p.lime,
        (0, _) => p.amber,
        _ => p.coral,
    };
    let button = |id: &'static str, label: &'static str, tip: &'static str, target: Target| {
        let view = view.clone();
        Button::new(id).small().label(label).tooltip(tip).on_click(move |_, _, cx| {
            view.update(cx, |view, cx| view.go(target, cx)).ok();
        })
    };
    let closer = view.clone();
    let distinct = missed.problem.is_some() && missed.problem != missed.first;
    let part = |text: String, tone: Hsla| div().flex_none().text_color(tone).child(text);
    Some(
        h_flex()
            .id("left-off")
            .mx_3()
            .mb_2()
            .pl_3()
            .pr_1()
            .py_1()
            .gap_x_2()
            .gap_y_1()
            .flex_none()
            .flex_wrap()
            .rounded(px(8.))
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .text_sm()
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(190.))
                    .gap_2()
                    .child(div().size(px(8.)).flex_none().rounded_full().bg(tone))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .flex_wrap()
                            .gap_x_2()
                            .child(part(missed.news(&when), p.text))
                            .children(missed.failures().map(|text| part(text, p.coral)))
                            .children(missed.asks().map(|text| part(text, p.amber))),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .when(missed.first.is_some() && card.visited != Some(Target::New), |row| {
                        row.child(button("left-off-new", "First new", "Go to the first new step (Alt N)", Target::New))
                    })
                    .when(distinct && card.visited != Some(Target::Problem), |row| {
                        let tip = "Go to the first step that failed";
                        row.child(button("left-off-problem", "First problem", tip, Target::Problem))
                    })
                    .child(
                        Button::new("left-off-close")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip("Dismiss")
                            .on_click(move |_, _, cx| {
                                closer.update(cx, |view, cx| view.close(cx)).ok();
                            }),
                    ),
            )
            .into_any_element(),
    )
}

fn file() -> Option<PathBuf> {
    Some(settings::path()?.with_file_name("native-left-off.json"))
}

fn read() -> BTreeMap<Id, Seen> {
    let Some(path) = file() else { return BTreeMap::new() };
    let Ok(text) = std::fs::read_to_string(&path) else { return BTreeMap::new() };
    serde_json::from_str(&text).unwrap_or_else(|error| {
        // Kept aside, because the next write would replace it.
        let aside = path.with_extension("damaged.json");
        tracing::warn!(%error, kept = %aside.display(), "what was seen could not be read");
        std::fs::rename(&path, aside).ok();
        BTreeMap::new()
    })
}

fn write(mut watch: Watch) {
    let Some(path) = file() else { return };
    // Another window may have saved in the meantime.
    watch.merge(read());
    let fresh = path.with_extension("json.new");
    let saved = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&fresh, serde_json::to_string(&watch.seen).unwrap_or_default()))
        .and_then(|()| std::fs::rename(&fresh, &path));
    if let Err(error) = saved {
        tracing::warn!(%error, "what was seen was not saved");
    }
}
