//! The window: title bar, session list, stage, chat and time machine.

use banyan_client::{Change, Id, RunState};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::{IconName, Selectable, Sizable, StyledExt, TitleBar, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, KeyBinding, KeyDownEvent, Role, SharedString, StyleRefinement,
    Subscription, SystemNotification, TestSupportExt, WeakFocusHandle, Window, actions, div, px,
};

use crate::access::{self, Access};
use crate::alerts::Alerts;
use crate::settings::Settings;
use crate::state::{AppState, Connection, Signal, Stage};
use crate::theme::{self, Palette};
use crate::views::{chat, fleet, grove, map, palette, review, sessions, settings, terminal, timeline};
use crate::words;

actions!(
    banyan,
    [
        OpenPalette,
        OpenSettings,
        NewSession,
        ToggleSessions,
        ToggleChat,
        ToggleTimeline,
        ShowGrove,
        ShowMap,
        ShowFleet,
        ShowReview,
        ShowTerminal,
        StopAgent,
        GoLive,
        NextPlace,
        PreviousPlace
    ]
);

/// A shortcut with the platform's main key: cmd on a Mac, ctrl elsewhere.
macro_rules! main_key {
    ($key:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $key) } else { concat!("ctrl-", $key) }
    };
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(main_key!("shift-p"), OpenPalette, None),
        KeyBinding::new(main_key!("k"), OpenPalette, None),
        KeyBinding::new(main_key!(","), OpenSettings, None),
        KeyBinding::new(main_key!("n"), NewSession, None),
        KeyBinding::new(main_key!("b"), ToggleSessions, None),
        KeyBinding::new(main_key!("j"), ToggleChat, None),
        KeyBinding::new(main_key!("shift-t"), ToggleTimeline, None),
        KeyBinding::new(main_key!("1"), ShowGrove, None),
        KeyBinding::new(main_key!("2"), ShowMap, None),
        KeyBinding::new(main_key!("3"), ShowFleet, None),
        KeyBinding::new(main_key!("4"), ShowReview, None),
        KeyBinding::new(main_key!("5"), ShowTerminal, None),
        KeyBinding::new(main_key!("."), StopAgent, None),
        KeyBinding::new(main_key!("l"), GoLive, None),
        KeyBinding::new("f6", NextPlace, None),
        KeyBinding::new("shift-f6", PreviousPlace, None),
    ]);
}

/// The parts of the window that F6 goes through, in the order they are drawn: id, landmark and name.
const PLACES: [(&str, Role, &str); 4] = [
    ("sessions-place", Role::Navigation, "Sessions"),
    ("stage-place", Role::Main, "Stage"),
    ("time-place", Role::Region, "Time bar"),
    ("chat-place", Role::Complementary, "Chat"),
];
const SESSIONS: usize = 0;
const STAGE: usize = 1;
const TIME: usize = 2;
const CHAT: usize = 3;

struct Place {
    focus: FocusHandle,
    /// What had the focus when F6 left, to come back to.
    last: Option<WeakFocusHandle>,
}

/// The next shown place. Without one to start from, F6 begins at the first and Shift-F6 at the last.
fn next_place(now: Option<usize>, back: bool, shown: [bool; PLACES.len()]) -> usize {
    let len = shown.len();
    let from = now.unwrap_or(if back { 0 } else { len - 1 });
    (1..=len).map(|by| if back { from + len - by } else { from + by } % len).find(|ix| shown[*ix]).unwrap_or(STAGE)
}

pub struct Shell {
    state: Entity<AppState>,
    focus: FocusHandle,
    places: [Place; PLACES.len()],
    tabs: [FocusHandle; Stage::ALL.len()],
    sessions: Entity<sessions::Sessions>,
    grove: Entity<grove::Grove>,
    map: Entity<map::CodeMap>,
    fleet: Entity<fleet::Fleet>,
    review: Entity<review::Review>,
    terminal: Entity<terminal::Terminal>,
    chat: Entity<chat::Chat>,
    timeline: Entity<timeline::TimelineBar>,
    alerts: Alerts,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.subscribe_in(&state, window, |shell, _, signal, window, cx| match signal {
                Signal::Notice(text) => window.push_notification(Notification::warning(text.clone()), cx),
                Signal::Store(Change::Sessions | Change::Session(_) | Change::Permissions | Change::Forms) => {
                    shell.alert(window, cx);
                }
                _ => {}
            }),
            cx.observe_global_in::<Settings>(window, |_, window, cx| theme::install(window, cx)),
            // Hiding a panel takes the focus away with it, and without a focus no shortcut arrives here.
            cx.on_focus_lost(window, |shell, window, cx| {
                if !window.has_active_dialog(cx) {
                    shell.focus.focus(window, cx);
                }
            }),
        ];
        // Clicking a notification brings the window back with that session open.
        let (weak, handle) = (state.downgrade(), window.window_handle());
        cx.on_system_notification_response(move |response, cx| {
            let id = Id::from(response.tag.as_ref());
            weak.update(cx, |state, cx| state.open(id, cx)).ok();
            handle.update(cx, |_, window, _| window.activate_window()).ok();
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            focus,
            places: PLACES.map(|_| Place { focus: cx.focus_handle(), last: None }),
            tabs: Stage::ALL.map(|_| cx.focus_handle()),
            sessions: cx.new(|cx| sessions::Sessions::new(state.clone(), window, cx)),
            grove: cx.new(|cx| grove::Grove::new(state.clone(), window, cx)),
            map: cx.new(|cx| map::CodeMap::new(state.clone(), window, cx)),
            fleet: cx.new(|cx| fleet::Fleet::new(state.clone(), window, cx)),
            review: cx.new(|cx| review::Review::new(state.clone(), window, cx)),
            terminal: cx.new(|cx| terminal::Terminal::new(state.clone(), window, cx)),
            chat: cx.new(|cx| chat::Chat::new(state.clone(), window, cx)),
            timeline: cx.new(|cx| timeline::TimelineBar::new(state.clone(), window, cx)),
            state,
            alerts: Alerts::default(),
            _subscriptions: subscriptions,
        }
    }

    /// Tells the user what they would miss while another window is in front.
    fn alert(&mut self, window: &Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        // Everything already running or waiting at connect is old news.
        let alerts = self.alerts.next(&state.store);
        if window.is_window_active() || !Settings::get(cx).notifications {
            return;
        }
        for alert in alerts {
            cx.show_system_notification(SystemNotification {
                tag: alert.session.to_string().into(),
                title: alert.title.into(),
                body: alert.body.into(),
                actions: Vec::new(),
            });
        }
    }

    fn show(&mut self, stage: Stage, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.show(stage, cx));
    }

    /// Moves the focus to another part of the window: to where it was there before, or to the first control.
    fn jump(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let settings = Settings::get(cx);
        let mut shown = [true; PLACES.len()];
        shown[SESSIONS] = settings.show_sessions;
        shown[TIME] = settings.show_timeline;
        shown[CHAT] = settings.show_chat;
        let now = self.places.iter().position(|place| place.focus.contains_focused(window, cx));
        if let Some(now) = now {
            self.places[now].last = window.focused(cx).map(|focus| focus.downgrade());
        }
        let place = &self.places[next_place(now, back, shown)];
        let last = place.last.as_ref().and_then(WeakFocusHandle::upgrade);
        if let Some(last) = last.filter(|last| *last != place.focus && place.focus.contains(last, window)) {
            return last.focus(window, cx);
        }
        place.focus.focus(window, cx);
        window.focus_next(cx);
        if !place.focus.contains_focused(window, cx) {
            place.focus.focus(window, cx);
        }
    }

    /// A part of the window that a screen reader lists and F6 reaches.
    fn place(&self, ix: usize, content: AnyElement, p: Palette, window: &Window) -> impl IntoElement + Styled + use<> {
        let (id, landmark, name) = PLACES[ix];
        let focus = &self.places[ix].focus;
        let focused = focus.is_focused(window) && window.last_input_was_keyboard();
        div()
            .id(id)
            .test_support()
            .track_focus(focus)
            .says(landmark, name)
            .relative()
            .child(content)
            .when(focused, |place| place.child(access::ring(p)))
    }

    fn tab_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.tabs.iter().position(|tab| tab.is_focused(window)) else { return };
        let Some(next) = access::step(&event.keystroke, at, self.tabs.len()) else { return };
        cx.stop_propagation();
        // Only the focus moves. Showing a stage can take the focus into it, so that waits for Enter.
        self.tabs[next].focus(window, cx);
    }

    fn title_bar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = Settings::get(cx).clone();
        let state = self.state.read(cx);
        let session = state.active.as_ref().and_then(|id| state.store.session(id));
        let title: SharedString = session
            .and_then(|session| session.info.title.clone())
            .unwrap_or_else(|| if session.is_some() { "Untitled session" } else { "New session" }.to_owned())
            .into();
        let family = state.family();
        let sessions = || family.iter().filter_map(|id| state.store.session(id));
        let working = sessions().filter(|session| session.run.is_live()).count();
        let cost: f64 = sessions().map(|session| session.info.cost).sum();
        let run = session.map_or(RunState::Idle, |session| session.run);
        let (note, tone) = match &state.connection {
            Connection::Live | Connection::Demo if working > 0 => (format!("{working} working"), p.lime),
            Connection::Live => ("Ready".to_owned(), p.moss),
            Connection::Demo => ("Demo".to_owned(), p.moss),
            Connection::Starting(step) => (step.to_string(), p.amber),
            Connection::Lost(_) => ("Reconnecting".to_owned(), p.amber),
            Connection::Failed(_) => ("Not connected".to_owned(), p.coral),
        };
        let context = state.shown().and_then(|id| state.store.context_used(id));
        TitleBar::new().h(px(44.)).bg(Palette::sheer(p.raised, cx)).border_color(p.line).child(
            h_flex()
                .w_full()
                .pr_2()
                .gap_3()
                .child(
                    Button::new("toggle-sessions")
                        .ghost()
                        .small()
                        .icon(IconName::PanelLeft)
                        .selected(settings.show_sessions)
                        .tooltip("Sessions")
                        .on_click(|_, _, cx| Settings::change(cx, |s| s.show_sessions = !s.show_sessions)),
                )
                .child(
                    div()
                        .id("run-state")
                        .test_support()
                        .says(Role::Image, words::run(run))
                        .size(px(8.))
                        .rounded_full()
                        .bg(p.run(run)),
                )
                .child(
                    div()
                        .id("session-title")
                        .test_support()
                        .says(Role::Heading, title.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_medium()
                        .child(title),
                )
                .child(
                    h_flex()
                        .id("status")
                        .test_support()
                        .says(Role::Status, note.clone())
                        .announced(false)
                        .gap_2()
                        .text_sm()
                        .text_color(tone)
                        .child(note),
                )
                .when(cost > 0.0, |bar| {
                    let cost = format!("${cost:.2}");
                    let said = div().id("cost").test_support().says(Role::Label, format!("Cost {cost}"));
                    bar.child(said.text_sm().text_color(p.muted).child(cost))
                })
                .when_some(context, |bar, used| {
                    let used = format!("{:.0}% of context", used * 100.0);
                    let said = div().id("context").test_support().says(Role::Label, used.clone());
                    bar.child(said.text_sm().text_color(p.muted).child(used))
                })
                .child(
                    Button::new("open-palette")
                        .ghost()
                        .small()
                        .icon(IconName::Search)
                        .tooltip("Search commands, sessions and files")
                        .on_click(cx.listener(|this, _, window, cx| palette::open(this.state.clone(), window, cx))),
                )
                .child(
                    Button::new("open-settings")
                        .ghost()
                        .small()
                        .icon(IconName::Settings)
                        .tooltip("Settings")
                        .on_click(cx.listener(|this, _, window, cx| settings::open(this.state.clone(), window, cx))),
                )
                .child(
                    Button::new("toggle-chat")
                        .ghost()
                        .small()
                        .icon(IconName::PanelRight)
                        .selected(settings.show_chat)
                        .tooltip("Chat")
                        .on_click(|_, _, cx| Settings::change(cx, |s| s.show_chat = !s.show_chat)),
                ),
        )
    }

    /// Tells the user in words when the service is away, with a way back.
    fn connection(&self, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (tone, text, retry): (_, SharedString, _) = match &self.state.read(cx).connection {
            Connection::Live | Connection::Demo => return None,
            Connection::Starting(step) => (p.muted, step.clone(), false),
            Connection::Lost(_) => {
                (p.amber, "The connection to BanyanCode dropped. Trying again on its own.".into(), true)
            }
            Connection::Failed(reason) => (p.coral, format!("BanyanCode did not start: {reason}").into(), true),
        };
        Some(
            h_flex()
                .id("connection")
                .test_support()
                .says(if retry { Role::Alert } else { Role::Status }, text.clone())
                .announced(retry)
                .flex_none()
                .min_h(px(36.))
                .px_4()
                .py_1()
                .gap_3()
                .border_b_1()
                .border_color(p.line)
                .bg(p.lifted)
                .text_sm()
                .child(div().size(px(7.)).flex_none().rounded_full().bg(tone))
                .child(div().flex_1().min_w_0().child(text))
                .when(retry, |bar| {
                    bar.child(
                        Button::new("retry-connection").small().label("Try again").on_click(
                            cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.connect(cx))),
                        ),
                    )
                }),
        )
    }

    fn stage(&self, p: Palette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let current = self.state.read(cx).stage;
        let shown = Stage::ALL.iter().position(|(stage, _)| *stage == current).unwrap_or_default();
        let tabs = Stage::ALL.iter().enumerate().map(|(ix, &(stage, label))| {
            let active = stage == current;
            let main = if cfg!(target_os = "macos") { "Meta" } else { "Control" };
            div()
                .id(label)
                .test_support()
                // The row is one tab stop, the shown tab; arrow keys go along it.
                .track_focus(&self.tabs[ix].clone().tab_index(0).tab_stop(active))
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(active)
                .aria_position_in_set(ix + 1)
                .aria_size_of_set(Stage::ALL.len())
                .aria_keyshortcuts(format!("{main}+{}", ix + 1))
                .border_2()
                .border_color(gpui_kit::transparent_black())
                .focus_border(p)
                .px(px(10.))
                .h(px(30.))
                .flex()
                .items_center()
                .rounded(px(7.))
                .text_sm()
                .cursor_pointer()
                .text_color(if active { p.text } else { p.muted })
                .when(active, |tab| tab.bg(p.bg))
                .hover(|tab| tab.text_color(p.text))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.show(stage, cx)))
        });
        let view = match current {
            Stage::Grove => panel(&self.grove).into_any_element(),
            Stage::Map => panel(&self.map).into_any_element(),
            Stage::Fleet => panel(&self.fleet).into_any_element(),
            Stage::Review => panel(&self.review).into_any_element(),
            Stage::Terminal => panel(&self.terminal).into_any_element(),
        };
        let main = v_flex()
            .size_full()
            .child(
                h_flex().h(px(48.)).px_3().flex_none().child(
                    h_flex()
                        .id("stages")
                        .test_support()
                        .says(Role::TabList, "Stage")
                        .on_key_down(cx.listener(Self::tab_key))
                        .p(px(3.))
                        .gap(px(2.))
                        .rounded(px(10.))
                        .bg(Palette::sheer(p.lifted, cx))
                        .border_1()
                        .border_color(p.line_strong)
                        .children(tabs),
                ),
            )
            .child(
                div()
                    .id("stage-view")
                    .test_support()
                    .says(Role::TabPanel, Stage::ALL[shown].1)
                    .flex_1()
                    .min_h_0()
                    .child(view),
            );
        v_flex()
            .size_full()
            .min_w_0()
            .when(!Settings::get(cx).window.see_stage, |stage| stage.bg(p.bg))
            .child(self.place(STAGE, main.into_any_element(), p, window).flex_1().min_h_0())
            .when(Settings::get(cx).show_timeline, |stage| {
                stage.child(
                    self.place(TIME, panel(&self.timeline).into_any_element(), p, window)
                        .h(px(116.))
                        .flex_none()
                        .border_t_1()
                        .border_color(p.line)
                        .bg(Palette::sheer(p.raised, cx)),
                )
            })
    }
}

/// A panel that keeps its last picture until something it shows changes, so the
/// moving tree does not redraw the chat.
fn panel<V: Render>(view: &Entity<V>) -> impl IntoElement + use<V> {
    view.clone().cached(StyleRefinement::default().size_full())
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let settings = Settings::get(cx).clone();
        let stage = self.stage(p, window, cx).into_any_element();
        v_flex()
            .id("shell")
            .track_focus(&self.focus)
            .size_full()
            .bg(Palette::sheer(p.bg, cx))
            .text_color(p.text)
            .on_action(cx.listener(|this, _: &NextPlace, window, cx| this.jump(false, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousPlace, window, cx| this.jump(true, window, cx)))
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| palette::open(this.state.clone(), window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| settings::open(this.state.clone(), window, cx)))
            .on_action(cx.listener(|this, _: &NewSession, _, cx| this.state.update(cx, |state, cx| state.close(cx))))
            .on_action(|_: &ToggleSessions, _, cx| Settings::change(cx, |s| s.show_sessions = !s.show_sessions))
            .on_action(|_: &ToggleChat, _, cx| Settings::change(cx, |s| s.show_chat = !s.show_chat))
            .on_action(|_: &ToggleTimeline, _, cx| Settings::change(cx, |s| s.show_timeline = !s.show_timeline))
            .on_action(cx.listener(|this, _: &ShowGrove, _, cx| this.show(Stage::Grove, cx)))
            .on_action(cx.listener(|this, _: &ShowMap, _, cx| this.show(Stage::Map, cx)))
            .on_action(cx.listener(|this, _: &ShowFleet, _, cx| this.show(Stage::Fleet, cx)))
            .on_action(cx.listener(|this, _: &ShowReview, _, cx| this.show(Stage::Review, cx)))
            .on_action(cx.listener(|this, _: &ShowTerminal, _, cx| this.show(Stage::Terminal, cx)))
            .on_action(cx.listener(|this, _: &GoLive, _, cx| this.state.update(cx, |state, cx| state.seek(None, cx))))
            .on_action(cx.listener(|this, _: &StopAgent, _, cx| {
                this.state.update(cx, |state, cx| {
                    if let Some(id) = state.shown().cloned() {
                        state.interrupt(&id, cx);
                    }
                })
            }))
            .child(self.title_bar(p, cx))
            .children(self.connection(p, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(settings.show_sessions, |row| {
                        row.child(
                            self.place(SESSIONS, panel(&self.sessions).into_any_element(), p, window)
                                .w(px(250.))
                                .flex_none()
                                .border_r_1()
                                .border_color(p.line)
                                .bg(if settings.window.see_sidebars { Palette::sheer(p.raised, cx) } else { p.raised }),
                        )
                    })
                    // Without a zero minimum the split keeps its own width and runs off a small window.
                    .child(div().flex_1().min_w_0().child(if settings.show_chat {
                        h_resizable("main")
                            .child(resizable_panel().size_range(px(280.)..px(4000.)).child(stage))
                            .child(
                                resizable_panel().size(px(settings.chat_width)).size_range(px(320.)..px(900.)).child(
                                    self.place(CHAT, panel(&self.chat).into_any_element(), p, window)
                                        .size_full()
                                        .when(!settings.window.see_chat, |chat| chat.bg(p.bg)),
                                ),
                            )
                            .into_any_element()
                    } else {
                        stage
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f6_goes_around_the_shown_places() {
        let all = [true; PLACES.len()];
        assert_eq!(next_place(Some(SESSIONS), false, all), STAGE);
        assert_eq!(next_place(Some(CHAT), false, all), SESSIONS);
        assert_eq!(next_place(Some(SESSIONS), true, all), CHAT);
        assert_eq!(next_place(None, false, all), SESSIONS);
        assert_eq!(next_place(None, true, all), CHAT);
    }

    #[test]
    fn f6_skips_hidden_places() {
        let bare = [false, true, false, false];
        assert_eq!(next_place(Some(STAGE), false, bare), STAGE);
        assert_eq!(next_place(None, true, bare), STAGE);
        assert_eq!(next_place(Some(STAGE), false, [true, true, false, true]), CHAT);
    }
}
