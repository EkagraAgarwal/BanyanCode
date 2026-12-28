//! Lets you choose a scripted demo and play it like a video: pause, step, change speed, jump.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::demo::{Beat, Seed, scenarios};
use banyan_client::playback::{Kind, Moment, Playback, SPEEDS};
use banyan_client::{Change, Event, Id, Millis};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, ElementExt, Icon, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, Bounds, ClickEvent, Context, Entity, FontWeight, Global, KeyBinding, Pixels,
    SharedString, Task, WeakEntity, Window, actions, div, px, relative,
};

use super::{Command, Piece, host};
use crate::state::{AppState, Signal, Source, Stage, now};
use crate::theme::Palette;
use crate::words;

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[Command {
        label: "Choose a demo",
        about: "Scripted sessions you can pause, step through and speed up. No model runs.",
        run: choose,
    }],
    keys: Some(keys),
    begin: Some(begin),
    bar: Some(bar),
    ..Piece::new(
        "player",
        "Demo player",
        "Pick a scripted demo and play it with pause, speed and a track you can click. F7, F8 and F9 go back, pause and go on.",
    )
});

actions!(banyan_player, [PreviousMoment, PlayPause, NextMoment]);

/// Real time between redraws of the bar while nothing is due.
const TICK: f64 = 250.0;
/// Finished tools closer than this share of the track share one mark.
const SPACING: f64 = 0.012;

/// Something other than a built-in scenario that can be played.
pub trait Reel: 'static {
    fn title(&self) -> SharedString;
    /// What the bar says about where this comes from.
    fn note(&self) -> &'static str;
    fn seed(&self, at: Millis) -> Seed;
    fn beats(&self, at: Millis) -> Vec<Beat>;
}

#[derive(Clone)]
pub enum Show {
    Scenario(&'static scenarios::Scenario),
    Reel(Rc<dyn Reel>),
}

impl Show {
    fn title(&self) -> SharedString {
        match self {
            Self::Scenario(scenario) => scenario.title.into(),
            Self::Reel(reel) => reel.title(),
        }
    }

    fn note(&self) -> &'static str {
        match self {
            Self::Scenario(_) => "Scripted demo, no model is running",
            Self::Reel(reel) => reel.note(),
        }
    }

    fn seed(&self, at: Millis) -> Seed {
        match self {
            Self::Scenario(scenario) => (scenario.seed)(at),
            Self::Reel(reel) => reel.seed(at),
        }
    }

    fn beats(&self, at: Millis) -> Vec<Beat> {
        match self {
            Self::Scenario(scenario) => (scenario.script)(at),
            Self::Reel(reel) => reel.beats(at),
        }
    }
}

/// How the app should look once it has reopened.
struct Opening {
    show: Show,
    at: f64,
    speed: f64,
    playing: bool,
    /// The view and agent that were open before going back.
    looking: Option<(Stage, Option<Id>)>,
    back: Option<String>,
}

#[derive(Default)]
struct Shared {
    /// Set just before the app reopens, so only a demo started here is played here.
    opening: Option<Opening>,
    current: Option<Entity<Player>>,
}

impl Global for Shared {}

/// Reopens the app on `show` and plays it from the start.
pub fn play(show: Show, state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let open = state.read(cx);
    // Going from demo to demo still leads back to the folder that was open first.
    let earlier = cx.try_global::<Shared>().and_then(|shared| shared.current.as_ref());
    let back = match earlier {
        Some(player) => player.read(cx).back.clone(),
        None => open.demo.is_none().then(|| open.directory.clone()),
    };
    reopen(Opening { show, at: 0.0, speed: 1.0, playing: true, looking: None, back }, window, cx);
}

fn reopen(opening: Opening, window: &mut Window, cx: &mut App) {
    let id = match &opening.show {
        Show::Scenario(scenario) => scenario.id,
        // Any scenario will do: its sessions are replaced before the first frame.
        Show::Reel(_) => "passkey",
    };
    cx.default_global::<Shared>().opening = Some(opening);
    host::launch(Source::Scenario { id: id.to_owned(), hold: true }, window, cx);
}

pub fn begin(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let shared = cx.default_global::<Shared>();
    let Some(opening) = shared.opening.take() else {
        let current = shared.current.clone();
        let here = current.is_some_and(|player| player.read(cx).state == state.downgrade());
        if !here {
            cx.default_global::<Shared>().current = None;
        }
        return;
    };
    if state.read(cx).scenario.is_none() {
        return;
    }
    let player = cx.new(|cx| Player::new(opening, state, window.window_handle(), cx));
    cx.default_global::<Shared>().current = Some(player);
}

pub fn bar(state: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let player = cx.try_global::<Shared>()?.current.clone()?;
    (player.read(cx).state == state.downgrade()).then(|| player.into_any_element())
}

fn keys(cx: &mut App) {
    // The same three keys that go back, pause and go on in a music player on a Mac keyboard.
    cx.bind_keys([
        KeyBinding::new("f7", PreviousMoment, None),
        KeyBinding::new("f8", PlayPause, None),
        KeyBinding::new("f9", NextMoment, None),
    ]);
    cx.on_action(|_: &PreviousMoment, cx| press(cx, Player::back_a_moment));
    cx.on_action(|_: &PlayPause, cx| press(cx, Player::toggle));
    cx.on_action(|_: &NextMoment, cx| press(cx, Player::on_a_moment));
}

fn press(cx: &mut App, act: fn(&mut Player, &mut Window, &mut Context<Player>)) {
    let shown = super::on("player", cx) || super::on("recorder", cx);
    let player = cx.try_global::<Shared>().and_then(|shared| shared.current.clone()).filter(|_| shown);
    let Some(player) = player.filter(|player| player.read(cx).state.upgrade().is_some()) else {
        return cx.propagate();
    };
    let window = player.read(cx).window;
    // The window is busy handing out this very key press.
    cx.defer(move |cx| {
        window.update(cx, |_, window, cx| player.update(cx, |player, cx| act(player, window, cx))).ok();
    });
}

struct Player {
    show: Show,
    state: WeakEntity<AppState>,
    window: AnyWindowHandle,
    clock: Playback,
    /// The project folder to go back to, when a real one was open.
    back: Option<String>,
    /// The playhead this player set, so the picture stands still while paused.
    frozen: Option<Millis>,
    track: Rc<Cell<Bounds<Pixels>>>,
    timer: Option<Task<()>>,
}

impl Player {
    fn new(opening: Opening, state: &Entity<AppState>, window: AnyWindowHandle, cx: &mut Context<Self>) -> Self {
        let at = now();
        let seed = opening.show.seed(at - opening.at);
        let mut clock = Playback::new(&seed, opening.show.beats(at - opening.at));
        clock.set_speed(opening.speed, at);
        let skipped = clock.open_at(opening.at, at);
        let reel = matches!(opening.show, Show::Reel(_));
        state.update(cx, |state, cx| {
            if reel || opening.at > 0.0 {
                fill(state, seed, reel, cx);
            }
            apply(state, &skipped, cx);
            if let Some((stage, focus)) = opening.looking {
                state.show(stage, cx);
                state.focus_on(focus.filter(|id| state.store.session(id).is_some()), cx);
            }
        });
        let mut player = Self {
            show: opening.show,
            state: state.downgrade(),
            window,
            clock,
            back: opening.back,
            frozen: None,
            track: Rc::default(),
            timer: None,
        };
        if opening.playing {
            player.resume(cx);
        } else {
            player.hold(cx);
        }
        player
    }

    fn resume(&mut self, cx: &mut Context<Self>) {
        self.clock.play(now());
        if let Some(at) = self.frozen.take()
            && let Some(state) = self.state.upgrade()
        {
            state.update(cx, |state, cx| {
                if state.playhead == Some(at) {
                    state.seek(None, cx);
                }
            });
        }
        self.timer = Some(cx.spawn(async move |this, cx| {
            while let Ok(Some(wait)) = this.update(cx, |player, cx| player.tick(cx)) {
                cx.background_executor().timer(Duration::from_secs_f64(wait.clamp(4.0, TICK) / 1000.0)).await;
            }
        }));
        cx.notify();
    }

    /// Applies what is due and says how long to wait for more.
    fn tick(&mut self, cx: &mut Context<Self>) -> Option<f64> {
        let state = self.state.upgrade()?;
        let events = self.clock.due(now());
        state.update(cx, |state, cx| apply(state, &events, cx));
        cx.notify();
        self.clock.wait(now())
    }

    /// Stops the clock and the picture. An open question stays on screen, so the picture stays live then.
    fn hold(&mut self, cx: &mut Context<Self>) {
        self.clock.pause(now());
        self.timer = None;
        cx.notify();
        if self.clock.finished() {
            return;
        }
        let Some(state) = self.state.upgrade() else { return };
        let frozen = &mut self.frozen;
        state.update(cx, |state, cx| {
            if state.playhead.is_some() && state.playhead != *frozen {
                return;
            }
            let asking = !state.store.forms.is_empty() || !state.store.permissions.is_empty();
            *frozen = (!asking).then(now);
            state.seek(*frozen, cx);
        });
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.clock.playing() {
            return self.hold(cx);
        }
        if self.clock.finished() {
            return self.go(0.0, true, window, cx);
        }
        self.resume(cx);
    }

    fn on_a_moment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.clock.after(self.clock.position(now())).map(|moment| moment.at) {
            self.go(at, self.clock.playing(), window, cx);
        }
    }

    fn back_a_moment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.clock.before(self.clock.position(now()));
        self.go(at, self.clock.playing(), window, cx);
    }

    fn go(&mut self, to: f64, playing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.state.upgrade() else { return };
        let Some(events) = self.clock.jump(to, now()) else {
            let open = state.read(cx);
            let opening = Opening {
                show: self.show.clone(),
                at: to,
                speed: self.clock.speed(),
                playing,
                looking: Some((open.stage, open.focus.clone())),
                back: self.back.clone(),
            };
            self.timer = None;
            // This player is being updated, so the next one waits its turn.
            return window.defer(cx, move |window, cx| reopen(opening, window, cx));
        };
        state.update(cx, |state, cx| apply(state, &events, cx));
        if playing { self.resume(cx) } else { self.hold(cx) }
    }

    fn set_speed(&mut self, speed: f64, cx: &mut Context<Self>) {
        self.clock.set_speed(speed, now());
        if self.clock.playing() {
            self.resume(cx);
        }
        cx.notify();
    }

    fn leave(&self, window: &mut Window, cx: &mut App) {
        host::launch(Source::Service { directory: self.back.clone() }, window, cx);
    }

    fn mark(&self, ix: usize, moment: &Moment, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (color, size) = match moment.kind {
            Kind::Agent => (p.sky, 9.0),
            Kind::Tool => (p.moss, 6.0),
            Kind::ToolFailed => (p.coral, 7.0),
            Kind::Question => (p.amber, 10.0),
            Kind::End => (p.muted, 9.0),
        };
        let (at, label) = (moment.at, SharedString::from(moment.label.clone()));
        let text: SharedString = format!("{} at {}", moment.label, clock(moment.at)).into();
        div()
            .id(("demo-moment", ix))
            .aria_label(text.clone())
            .absolute()
            .top_0()
            .left(relative((at / self.clock.length()) as f32))
            .ml(px(-7.))
            .w(px(14.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .group("moment")
            .child(
                div()
                    .size(px(size))
                    .rounded(px(2.))
                    .border_1()
                    .border_color(p.raised)
                    .bg(color)
                    .group_hover("moment", |mark| mark.border_color(p.text)),
            )
            .tooltip(move |window, cx| {
                Tooltip::new(SharedString::from(format!("{label}, {}", clock(at)))).build(window, cx)
            })
            .on_click(cx.listener(move |player, _, window, cx| {
                cx.stop_propagation();
                player.go(at, player.clock.playing(), window, cx);
            }))
    }

    fn track(&self, position: f64, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let length = self.clock.length().max(1.0);
        let bounds = self.track.clone();
        let marks: Vec<_> = self
            .clock
            .marks(SPACING)
            .into_iter()
            .enumerate()
            .map(|(ix, moment)| self.mark(ix, moment, p, cx))
            .collect();
        let line = |color| div().absolute().top(px(11.)).left_0().h(px(4.)).rounded(px(2.)).bg(color);
        div()
            .id("demo-track")
            .aria_label("Demo progress")
            .relative()
            .flex_1()
            .min_w(px(80.))
            .h(px(26.))
            .cursor_pointer()
            .on_prepaint(move |area, _, _| bounds.set(area))
            .child(line(p.line_strong).w_full())
            .child(line(p.lime).w(relative((position / length) as f32)))
            .children(marks)
            .on_click(cx.listener(move |player, event: &ClickEvent, window, cx| {
                let area = player.track.get();
                let share = (event.position().x - area.left()) / area.size.width.max(px(1.));
                let to = f64::from(share.clamp(0.0, 1.0)) * player.clock.length();
                player.go(to, player.clock.playing(), window, cx);
            }))
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let position = self.clock.position(now());
        let (playing, finished) = (self.clock.playing(), self.clock.finished());
        let narrow = window.viewport_size().width < px(1000.);
        let button = |id: &'static str, icon: &'static str, tip: &'static str| {
            Button::new(id).ghost().small().icon(Icon::empty().path(icon)).tooltip(tip).accessibility_label(tip)
        };
        let main = match (playing, finished) {
            (true, _) => button("demo-play", "icons/pause.svg", "Pause (F8)"),
            (_, true) => button("demo-play", "icons/play.svg", "Play again (F8)"),
            _ => button("demo-play", "icons/play.svg", "Play (F8)"),
        };
        let speeds = SPEEDS.map(|speed| {
            Button::new(SharedString::from(format!("demo-speed-{speed}")))
                .ghost()
                .xsmall()
                .label(SharedString::from(format!("{speed}x")))
                .accessibility_label(format!("Play at {speed} times the speed"))
                .selected(self.clock.speed() == speed)
                .on_click(cx.listener(move |player, _, _, cx| player.set_speed(speed, cx)))
        });
        let ahead: SharedString = match self.clock.after(position) {
            _ if finished => "The demo is over. Play it again, or look around.".into(),
            Some(moment) => format!("Next: {}", moment.label).into(),
            None => "".into(),
        };
        v_flex()
            .id("demo-player")
            .flex_none()
            .w_full()
            .px_3()
            .pt(px(5.))
            .pb(px(6.))
            .gap(px(1.))
            .border_t_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .text_color(p.text)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        button("demo-restart", "icons/rotate-ccw.svg", "Start over")
                            .on_click(cx.listener(|player, _, window, cx| player.go(0.0, true, window, cx))),
                    )
                    .child(
                        button("demo-back", "icons/step-back.svg", "Back to the moment before (F7)")
                            .on_click(cx.listener(|player, _, window, cx| player.back_a_moment(window, cx))),
                    )
                    .child(main.on_click(cx.listener(|player, _, window, cx| player.toggle(window, cx))))
                    .child(
                        button("demo-next", "icons/step-forward.svg", "On to the next moment (F9)")
                            .disabled(finished)
                            .on_click(cx.listener(|player, _, window, cx| player.on_a_moment(window, cx))),
                    )
                    .child(div().w(px(6.)))
                    .child(self.track(position, p, cx))
                    .child(div().w(px(6.)))
                    .child(div().flex_none().text_sm().text_color(p.muted).child(format!(
                        "{} of {}",
                        clock(position),
                        clock(self.clock.length())
                    )))
                    .child(h_flex().flex_none().gap(px(1.)).children(speeds))
                    .when(self.back.is_some(), |row| {
                        row.child(
                            Button::new("demo-leave")
                                .outline()
                                .small()
                                .label("Leave demo")
                                .tooltip("Go back to the project you had open")
                                .on_click(cx.listener(|player, _, window, cx| player.leave(window, cx))),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child(
                        div().flex_none().max_w(relative(0.5)).truncate().text_color(p.text).child(self.show.title()),
                    )
                    .child(div().flex_none().child(self.show.note()))
                    .child(div().flex_1())
                    .when(!narrow, |row| row.child(div().min_w_0().truncate().child(ahead))),
            )
    }
}

/// "1:05".
fn clock(ms: f64) -> String {
    let seconds = (ms / 1000.0).max(0.0) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Applies events as one change, so skipping ahead does not draw every step on the way.
fn apply(state: &mut AppState, events: &[Event], cx: &mut Context<AppState>) {
    if let [event] = events {
        return state.apply(event, cx);
    }
    let mut changes: Vec<Change> = Vec::new();
    for change in events.iter().flat_map(|event| state.store.apply(event)) {
        if !changes.contains(&change) {
            changes.push(change);
        }
    }
    if changes.is_empty() {
        return;
    }
    for change in changes {
        cx.emit(Signal::Store(change));
    }
    cx.notify();
}

/// Puts a seed in place of the sessions the app opened on.
fn fill(state: &mut AppState, seed: Seed, reel: bool, cx: &mut Context<AppState>) {
    if reel {
        // The built-in reply still answers what you type, and says it is scripted.
        state.scenario = None;
    }
    state.store = Default::default();
    state.store.set_sessions(seed.sessions.clone());
    for (id, messages) in &seed.messages {
        state.store.set_messages(id, messages.clone(), None);
    }
    state.store.projects = seed.projects.clone();
    state.store.agents = seed.agents.clone();
    state.store.models = seed.models.clone();
    state.store.providers = seed.providers.clone();
    state.store.commands = seed.commands.clone();
    state.store.limits = Some(seed.limits.clone());
    let active = seed.active.clone();
    state.demo = Some(Arc::new(seed));
    state.open(active, cx);
    for change in [Change::Sessions, Change::Catalog, Change::Permissions, Change::Forms] {
        cx.emit(Signal::Store(change));
    }
}

/// What the picker says about one demo, worked out from its script.
struct Card {
    scenario: &'static scenarios::Scenario,
    length: SharedString,
}

fn cards() -> Vec<Card> {
    let at = now();
    scenarios::all()
        .map(|scenario| {
            let length: u64 = (scenario.script)(at).iter().map(|beat| beat.after).sum();
            Card { scenario, length: words::duration(length as f64).into() }
        })
        .collect()
}

fn choose(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let cards = Rc::new(cards());
    let real = state.read(cx).demo.is_none();
    let state = state.clone();
    window.open_dialog(cx, move |dialog: Dialog, window, cx| {
        let p = Palette::of(cx);
        let height = (window.viewport_size().height - px(230.)).min(px(620.));
        let rows = cards.iter().enumerate().map(|(ix, card)| {
            let state = state.clone();
            let scenario = card.scenario;
            h_flex()
                .id(("demo-card", ix))
                .items_start()
                .gap_3()
                .px_3()
                .py_3()
                .rounded(px(8.))
                .border_1()
                .border_color(p.line)
                .bg(p.raised)
                .hover(|row| row.border_color(p.line_strong).bg(p.lifted))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(scenario.title),
                                )
                                .child(div().flex_none().text_xs().text_color(p.muted).child(card.length.clone())),
                        )
                        .child(div().text_sm().text_color(p.muted).child(scenario.about)),
                )
                .child(
                    Button::new(("play-demo", ix))
                        .outline()
                        .small()
                        .icon(Icon::empty().path("icons/play.svg"))
                        .label("Play")
                        .accessibility_label(format!("Play {}", scenario.title))
                        .on_click(move |_, window, cx| {
                            window.close_all_dialogs(cx);
                            play(Show::Scenario(scenario), &state, window, cx);
                        }),
                )
        });
        dialog
            .title("Choose a demo")
            .w((window.viewport_size().width - px(48.)).min(px(600.)))
            .margin_top(px(60.))
            .child(
                v_flex()
                    .gap_3()
                    .child(div().text_sm().text_color(p.muted).child(
                        "These sessions are scripted. No model runs, no files change and nothing leaves this computer.",
                    ))
                    .child(v_flex().id("demo-cards").max_h(height).overflow_y_scroll().gap_2().children(rows))
                    .when(real, |list| {
                        list.child(div().text_xs().text_color(p.muted).child(
                            "A demo takes the place of the project you have open. Agents on the service keep working, and Leave demo brings you back.",
                        ))
                    }),
            )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_like_a_player() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(65_400.0), "1:05");
        assert_eq!(clock(-5.0), "0:00");
    }

    #[test]
    fn every_demo_has_a_length() {
        let cards = cards();
        assert!(!cards.is_empty());
        assert!(cards.iter().all(|card| card.length != "0s"));
    }
}
