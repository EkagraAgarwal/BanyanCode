//! Short hints, each shown once, at the moment it is useful.
//!
//! What is due is worked out by [`next`] from plain facts about the open session.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use banyan_client::{Change, MessageBody, Part, ToolKind, ToolState};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Entity, Global, MouseButton, MouseUpEvent, Pixels, Subscription, Task,
    WeakEntity, Window, canvas, div, px,
};

use super::{Command, Piece, host, on};
use crate::settings::Settings;
use crate::state::{AppState, Signal, Stage};
use crate::theme::Palette;

const ID: &str = "hints";
/// No hint while the user types, nor just after.
const QUIET: Duration = Duration::from_millis(2_500);
/// Between two hints, so closing one is not answered with the next.
const REST: Duration = Duration::from_secs(8);
/// A hint that was up this long has been read, even when nobody closed it.
const READ: Duration = Duration::from_secs(6);
/// Events arrive many times a second; the facts change far less often.
const SETTLE: Duration = Duration::from_millis(500);
pub const WIDTH: f32 = 290.0;

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[Command {
        label: "Show the hints again",
        about: "Each hint appears once more, when it is useful.",
        run: again,
    }],
    begin: Some(begin),
    bar: Some(draw),
    ..Piece::new(ID, "Hints", "A short tip in the corner when something new appears. Each shows once.")
});

/// In order of importance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hint {
    Ask,
    Back,
    Map,
    Review,
    Limb,
    Steer,
}

/// What the hints go by.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Facts {
    /// The app follows the session as it happens.
    live: bool,
    stage: Stage,
    chat_shown: bool,
    subagents: bool,
    /// A subagent is picked out.
    focused: bool,
    /// An agent waits for an answer.
    asked: bool,
    /// The agent in the chat is working.
    running: bool,
    /// An agent finished changing a file.
    changed: bool,
    /// There is a code map to look at.
    mapped: bool,
    /// The user wrote to a working agent.
    spoke: bool,
    typing: bool,
    /// The last hint closed a moment ago.
    resting: bool,
}

impl Hint {
    const ALL: [Self; 6] = [Self::Ask, Self::Back, Self::Map, Self::Review, Self::Limb, Self::Steer];

    fn key(self) -> &'static str {
        match self {
            Self::Ask => "hints:ask",
            Self::Back => "hints:back",
            Self::Map => "hints:map",
            Self::Review => "hints:review",
            Self::Limb => "hints:limb",
            Self::Steer => "hints:steer",
        }
    }

    /// The moment it speaks about is now.
    fn fits(self, facts: &Facts) -> bool {
        match self {
            Self::Ask => facts.asked,
            Self::Back => facts.focused && facts.chat_shown,
            Self::Map => facts.stage == Stage::Map && facts.mapped,
            Self::Review => facts.changed && facts.stage != Stage::Review,
            Self::Limb => facts.stage == Stage::Grove && facts.subagents && !facts.focused && facts.chat_shown,
            Self::Steer => facts.running && facts.chat_shown && !facts.asked,
        }
    }

    /// The user already did what it suggests, whether or not it was shown.
    fn learned(self, facts: &Facts) -> bool {
        match self {
            Self::Review => facts.stage == Stage::Review,
            Self::Limb => facts.focused,
            Self::Steer => facts.spoke,
            Self::Ask | Self::Back | Self::Map => false,
        }
    }

    /// Its moment ends only when the user does what it says.
    fn ends_done(self) -> bool {
        matches!(self, Self::Ask | Self::Back)
    }

    fn title(self) -> &'static str {
        match self {
            Self::Ask => "An agent needs you",
            Self::Back => "This is a subagent's chat",
            Self::Map => "Every block is a file",
            Self::Review => "An agent changed a file",
            Self::Limb => "Every limb is an agent",
            Self::Steer => "You can write while it works",
        }
    }

    fn text(self, demo: bool) -> &'static str {
        match self {
            Self::Ask if demo => {
                "What it asks is in the card above the message field. The buttons there do nothing in the demo."
            }
            Self::Ask => "What it asks is in the card above the message field. The agent waits until you answer.",
            Self::Back => {
                "The Lead button at the top of the chat takes you back to the lead agent. So does a click on the ground under the tree."
            }
            Self::Map => {
                "It lights up for a few seconds when an agent reads or edits it. Click a block to see which files use it."
            }
            Self::Review => {
                "Review shows every change piece by piece. You can keep it, undo it or ask for something else."
            }
            Self::Limb => "Click a limb, or the name beside it, to read what that subagent is doing.",
            Self::Steer => {
                "The agent gets your message before its next step. Queue for after holds it until the agent is done."
            }
        }
    }
}

/// The hint to show now. One that is up stays up while it fits, unless an agent needs an answer.
fn next(current: Option<Hint>, facts: &Facts, seen: impl Fn(Hint) -> bool) -> Option<Hint> {
    if !facts.live || facts.typing {
        return None;
    }
    let mut due = Hint::ALL.into_iter().filter(|hint| hint.fits(facts) && !hint.learned(facts) && !seen(*hint));
    let first = due.next()?;
    if first == Hint::Ask {
        return Some(first);
    }
    if let Some(current) = current.filter(|current| first == *current || due.any(|hint| hint == *current)) {
        return Some(current);
    }
    (first == Hint::Back || !facts.resting).then_some(first)
}

struct Hints {
    /// Weak, so an old session source can go when the app reopens on another.
    state: WeakEntity<AppState>,
    current: Option<(Hint, Instant)>,
    closed: Option<Instant>,
    typed: Option<Instant>,
    spoke: bool,
    mapped: bool,
    looked_for_map: Option<String>,
    /// Where the card was last drawn.
    card: Rc<Cell<Bounds<Pixels>>>,
    /// The next look, and when it happens.
    check: Option<(Instant, Task<()>)>,
    _subscriptions: Vec<Subscription>,
}

struct Held(Entity<Hints>);

impl Global for Held {}

fn begin(state: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    let hints = cx.new(|cx| Hints::new(state, cx));
    cx.set_global(Held(hints));
}

fn again(_: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    Settings::change(cx, |s| s.start_seen.retain(|key| !key.starts_with("hints:")));
    let Some(hints) = cx.try_global::<Held>().map(|held| held.0.clone()) else { return };
    hints.update(cx, |hints, cx| {
        hints.current = None;
        hints.closed = None;
        hints.spoke = false;
        hints.look(cx);
    });
}

/// Whether a hint is up, for whoever shares the corner.
pub fn showing(cx: &App) -> bool {
    on(ID, cx) && cx.try_global::<Held>().is_some_and(|held| held.0.read(cx).current.is_some())
}

/// Closes the hint that is up, to make room.
pub fn dismiss(cx: &mut App) {
    if let Some(hints) = cx.try_global::<Held>().map(|held| held.0.clone()) {
        hints.update(cx, |hints, cx| hints.close(cx));
    }
}

fn seen(hint: Hint, cx: &App) -> bool {
    Settings::get(cx).start_seen.contains(hint.key())
}

impl Hints {
    fn new(state: &Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let weak = cx.weak_entity();
        let subscriptions = vec![
            cx.subscribe(state, |this, state, signal, cx| {
                if let Signal::Store(Change::Inbox(id)) = signal {
                    let state = state.read(cx);
                    let busy = state.store.session(id).is_some_and(|session| session.run.is_live());
                    let wrote = state.store.inbox.get(id).is_some_and(|items| items.iter().any(|i| i.kind == "user"));
                    this.spoke |= busy && wrote && state.shown() == Some(id);
                }
                this.soon(SETTLE, cx);
            }),
            cx.observe_global::<Settings>(|this, cx| this.soon(SETTLE, cx)),
            cx.intercept_keystrokes(move |event, _, cx| {
                let keys = &event.keystroke;
                if keys.key_char.is_none() || keys.modifiers.control || keys.modifiers.platform {
                    return;
                }
                weak.update(cx, |this, cx| {
                    this.typed = Some(Instant::now());
                    if this.current.is_some() {
                        this.look(cx);
                    }
                })
                .ok();
            }),
        ];
        let mut hints = Self {
            state: state.downgrade(),
            current: None,
            closed: None,
            typed: None,
            spoke: false,
            mapped: false,
            looked_for_map: None,
            card: Rc::default(),
            check: None,
            _subscriptions: subscriptions,
        };
        hints.soon(Duration::from_millis(1_500), cx);
        hints
    }

    /// Looks again after a pause, once for all that happens until then.
    fn soon(&mut self, after: Duration, cx: &mut Context<Self>) {
        let at = Instant::now() + after;
        let sooner = self.check.as_ref().is_some_and(|(due, _)| *due <= at);
        if sooner || !on(ID, cx) || Hint::ALL.iter().all(|hint| seen(*hint, cx)) {
            return;
        }
        let look = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            this.update(cx, |this, cx| {
                this.check = None;
                this.look(cx);
            })
            .ok();
        });
        self.check = Some((at, look));
    }

    fn facts(&self, cx: &App) -> Option<Facts> {
        let state = self.state.upgrade()?;
        let state = state.read(cx);
        let family = state.family();
        let mine = |id| family.contains(id);
        let finished_edit = |part: &Part| {
            matches!(part, Part::Tool(tool) if ToolKind::of(&tool.name) == ToolKind::Edit
                && matches!(tool.state, ToolState::Completed { .. }))
        };
        // Reading every transcript is the dear part, so only while it can still matter.
        let changed = !seen(Hint::Review, cx)
            && family.iter().filter_map(|id| state.store.transcript(id)).flat_map(|known| &known.messages).any(
                |message| match &message.body {
                    MessageBody::Assistant(assistant) => assistant.content.iter().any(finished_edit),
                    _ => false,
                },
            );
        Some(Facts {
            live: state.is_live(),
            stage: state.stage,
            chat_shown: Settings::get(cx).show_chat,
            subagents: family.len() > 1,
            focused: state.focus.is_some(),
            asked: state.store.permissions.iter().any(|ask| mine(&ask.session))
                || state.store.forms.iter().any(|form| mine(&form.session)),
            running: state.shown().and_then(|id| state.store.session(id)).is_some_and(|shown| shown.run.is_live()),
            changed,
            mapped: state.demo.is_some() || self.mapped,
            spoke: self.spoke,
            typing: self.typed.is_some_and(|at| at.elapsed() < QUIET),
            resting: self.closed.is_some_and(|at| at.elapsed() < REST),
        })
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        if !on(ID, cx) {
            return self.put(None, cx);
        }
        self.find_map(cx);
        let Some(facts) = self.facts(cx) else { return };
        let mut learned: Vec<Hint> =
            Hint::ALL.into_iter().filter(|hint| hint.learned(&facts) && !seen(*hint, cx)).collect();
        if let Some((hint, since)) = self.current
            && !hint.fits(&facts)
            && (hint.ends_done() || since.elapsed() >= READ)
        {
            learned.push(hint);
        }
        self.remember(&learned, cx);
        let current = self.current.map(|(hint, _)| hint);
        let next = next(current, &facts, |hint| seen(hint, cx));
        self.put(next, cx);
        // Nothing else would wake a hint that only waits for a quiet moment.
        if facts.typing {
            self.soon(QUIET, cx);
        } else if facts.resting && next.is_none() {
            self.soon(REST, cx);
        }
    }

    fn remember(&self, hints: &[Hint], cx: &mut Context<Self>) {
        if !hints.is_empty() {
            Settings::change(cx, |s| s.start_seen.extend(hints.iter().map(|hint| hint.key().to_owned())));
        }
    }

    fn put(&mut self, next: Option<Hint>, cx: &mut Context<Self>) {
        if self.current.map(|(hint, _)| hint) == next {
            return;
        }
        self.current = next.map(|hint| (hint, Instant::now()));
        // The host may be the one calling.
        cx.defer(host::refresh);
    }

    /// The user is done with the hint that is up.
    fn close(&mut self, cx: &mut Context<Self>) {
        let Some((hint, _)) = self.current else { return };
        self.closed = Some(Instant::now());
        self.remember(&[hint], cx);
        self.look(cx);
    }

    /// A project whose map was never built has no blocks to talk about.
    fn find_map(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.state.upgrade() else { return };
        let state = state.read(cx);
        let Some(api) = state.api.as_ref().filter(|_| state.stage == Stage::Map && !seen(Hint::Map, cx)) else {
            return;
        };
        if self.looked_for_map.as_ref() == Some(&state.directory) {
            return;
        }
        self.looked_for_map = Some(state.directory.clone());
        self.mapped = false;
        let request = api.graph_files(&state.directory);
        cx.spawn(async move |this, cx| {
            let found = request.await.is_ok_and(|files| !files.is_empty());
            this.update(cx, |this, cx| {
                this.mapped = found;
                this.look(cx);
            })
            .ok();
        })
        .detach();
    }
}

/// The part of the window the views draw in, left edge and width.
///
/// The app lays itself out from these same settings. A chat pulled wider by hand is not known here.
pub fn stage_area(window: f32, settings: &Settings) -> (f32, f32) {
    let left = if settings.show_sessions { 250.0 } else { 0.0 };
    let room = window - left;
    let chat = if settings.show_chat { settings.chat_width.clamp(320.0, 900.0).min(room - 280.0) } else { 0.0 };
    (left, (room - chat).max(0.0))
}

/// How far the views end above the bars under the app.
pub fn below_stage(settings: &Settings) -> f32 {
    if settings.show_timeline { 116.0 } else { 0.0 }
}

/// A bar without height: it only tells where the app ends, and the card hangs above it.
fn draw(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let hints = cx.try_global::<Held>()?.0.clone();
    let (hint, _) = hints.read(cx).current?;
    if hints.read(cx).state != state.downgrade() || window.has_active_dialog(cx) || window.has_active_sheet(cx) {
        return None;
    }
    let p = Palette::of(cx);
    let settings = Settings::get(cx);
    let (left, width) = stage_area(f32::from(window.viewport_size().width), settings);
    let wide = WIDTH.min(width - 24.0);
    let bottom = below_stage(settings) + 52.0;
    let at = left + width - wide - 12.0;
    let demo = state.read(cx).demo.is_some();
    let act: Option<(&'static str, fn(&mut AppState, &mut Context<AppState>))> = match hint {
        Hint::Review => Some(("Open Review", |state, cx| state.show(Stage::Review, cx))),
        Hint::Ask if !settings.show_chat => {
            Some(("Show the chat", |_, cx| Settings::change(cx, |s| s.show_chat = true)))
        }
        _ => None,
    };
    let known = hints.read(cx).card.clone();
    let (outside, map) = (known.clone(), hints.clone());
    let stage = left..left + width;
    let watch = canvas(
        move |bounds, _, _| known.set(bounds),
        move |_, _, window, _| {
            if hint != Hint::Map {
                return;
            }
            // Clicking the map is what this hint asks for, and the map has no signal for it.
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
                let on_map = stage.contains(&x) && y > 92.0 && !outside.get().contains(&event.position);
                if phase.capture() && event.button == MouseButton::Left && on_map {
                    map.update(cx, |hints, cx| hints.close(cx));
                }
            });
        },
    )
    .absolute()
    .size_full();
    let (close, done, off) = (hints.clone(), hints.clone(), hints);
    let state = state.clone();
    let card = v_flex()
        .id("hint")
        .absolute()
        .left(px(at))
        .bottom(px(bottom))
        .w(px(wide))
        .p_3()
        .gap_2()
        .rounded(px(10.))
        .border_1()
        .border_color(p.line_strong)
        .bg(p.raised)
        .occlude()
        .child(watch)
        .child(
            h_flex()
                .items_start()
                .gap_2()
                .child(div().flex_1().min_w_0().text_sm().font_semibold().child(hint.title()))
                .child(
                    Button::new("hint-close")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip("Close this hint")
                        .on_click(move |_, _, cx| close.update(cx, |hints, cx| hints.close(cx))),
                ),
        )
        .child(div().text_sm().text_color(p.muted).child(hint.text(demo)))
        .child(
            h_flex()
                .gap_1()
                .child(match act {
                    Some((label, run)) => Button::new("hint-act").small().label(label).on_click(move |_, _, cx| {
                        state.update(cx, run);
                        done.update(cx, |hints, cx| hints.close(cx));
                    }),
                    None => Button::new("hint-done")
                        .small()
                        .label("Got it")
                        .on_click(move |_, _, cx| done.update(cx, |hints, cx| hints.close(cx))),
                })
                .child(
                    Button::new("hint-off")
                        .ghost()
                        .small()
                        .label("No more hints")
                        .tooltip("Turns hints off. The switch is in Settings, Behaviour.")
                        .on_click(move |_, _, cx| {
                            Settings::change(cx, |s| {
                                s.start.remove(ID);
                            });
                            off.update(cx, |hints, cx| hints.put(None, cx));
                        }),
                ),
        );
    Some(div().relative().flex_none().w_full().h(px(0.)).child(card).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nothing(_: Hint) -> bool {
        false
    }

    fn working() -> Facts {
        Facts { live: true, chat_shown: true, subagents: true, running: true, ..Default::default() }
    }

    #[test]
    fn the_most_pressing_hint_comes_first() {
        let facts = Facts { changed: true, ..working() };
        assert_eq!(next(None, &facts, nothing), Some(Hint::Review));
        assert_eq!(next(None, &Facts { asked: true, ..facts }, nothing), Some(Hint::Ask));
        assert_eq!(next(None, &working(), nothing), Some(Hint::Limb));
        assert_eq!(next(None, &working(), |hint| hint == Hint::Limb), Some(Hint::Steer));
    }

    #[test]
    fn a_hint_stays_until_its_moment_is_over() {
        let facts = Facts { changed: true, ..working() };
        assert_eq!(next(Some(Hint::Limb), &facts, nothing), Some(Hint::Limb));
        assert_eq!(next(Some(Hint::Limb), &Facts { asked: true, ..facts }, nothing), Some(Hint::Ask));
        let moved = Facts { stage: Stage::Map, mapped: true, ..working() };
        assert_eq!(next(Some(Hint::Limb), &moved, nothing), Some(Hint::Map));
    }

    #[test]
    fn nothing_shows_while_typing_or_looking_back() {
        let facts = Facts { asked: true, ..working() };
        assert_eq!(next(Some(Hint::Ask), &Facts { typing: true, ..facts }, nothing), None);
        assert_eq!(next(None, &Facts { live: false, ..facts }, nothing), None);
    }

    #[test]
    fn after_one_closes_only_what_cannot_wait_shows() {
        let facts = Facts { resting: true, ..working() };
        assert_eq!(next(None, &facts, nothing), None);
        assert_eq!(next(None, &Facts { focused: true, ..facts }, nothing), Some(Hint::Back));
        assert_eq!(next(None, &Facts { asked: true, ..facts }, nothing), Some(Hint::Ask));
    }

    #[test]
    fn what_the_user_already_does_is_not_explained() {
        assert!(Hint::Limb.learned(&Facts { focused: true, ..working() }));
        assert!(Hint::Review.learned(&Facts { stage: Stage::Review, ..working() }));
        let wrote = Facts { spoke: true, ..working() };
        assert_eq!(next(None, &wrote, |hint| hint == Hint::Limb), None);
        assert_eq!(next(None, &working(), |_| true), None);
    }

    #[test]
    fn a_map_that_was_never_built_is_not_explained() {
        let facts = Facts { stage: Stage::Map, running: false, ..working() };
        assert_eq!(next(None, &facts, nothing), None);
        assert_eq!(next(None, &Facts { mapped: true, ..facts }, nothing), Some(Hint::Map));
    }

    #[test]
    fn the_stage_lies_between_the_panels() {
        let settings = Settings::default();
        assert_eq!(stage_area(1440.0, &settings), (250.0, 750.0));
        assert_eq!(stage_area(900.0, &settings), (250.0, 280.0));
        let bare = Settings { show_sessions: false, show_chat: false, ..Settings::default() };
        assert_eq!(stage_area(900.0, &bare), (0.0, 900.0));
    }
}
