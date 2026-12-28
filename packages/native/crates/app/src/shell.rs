//! The window: title bar, session list, stage, chat and time machine.

use banyan_client::{Change, Id, RunState};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::{IconName, Selectable, Sizable, StyledExt, TitleBar, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, FocusHandle, KeyBinding, Role, SharedString, StyleRefinement, Subscription,
    SystemNotification, Window, actions, div, px,
};

use crate::alerts::Alerts;
use crate::polish::motion::{self, Drawer, Side};
use crate::settings::Settings;
use crate::state::{AppState, Connection, Signal, Stage};
use crate::theme::{self, Palette};
use crate::views::{chat, fleet, grove, map, palette, review, sessions, settings, terminal, timeline};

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
        GoLive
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
    ]);
}

pub struct Shell {
    state: Entity<AppState>,
    focus: FocusHandle,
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
            // Hiding the panel that has the keyboard would leave every shortcut dead.
            cx.on_focus_lost(window, |shell, window, cx| shell.focus.focus(window, cx)),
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

    fn title_bar(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let dot = SharedString::from(state.active.as_ref().map(Id::to_string).unwrap_or_default());
        let dot = motion::dot(dot, 8., run, |run| p.run(run), window, cx);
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
                .child(dot)
                .child(div().flex_1().min_w_0().truncate().font_medium().child(title))
                .child(h_flex().gap_2().text_sm().text_color(tone).child(note))
                .when(cost > 0.0, |bar| bar.child(div().text_sm().text_color(p.muted).child(format!("${cost:.2}"))))
                .when_some(context, |bar, used| {
                    bar.child(div().text_sm().text_color(p.muted).child(format!("{:.0}% of context", used * 100.0)))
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
    fn connection(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let known = self.state.read(cx).connection.clone();
        let known = motion::keep("connection", known, |known| !known.is_up(), window, cx);
        let (tone, text, retry) = match &known {
            Connection::Live | Connection::Demo => return None,
            Connection::Starting(step) => (p.muted, step.clone(), false),
            Connection::Lost(_) => {
                (p.amber, "The connection to BanyanCode dropped. Trying again on its own.".into(), true)
            }
            Connection::Failed(reason) => (p.coral, format!("BanyanCode did not start: {reason}").into(), true),
        };
        Some(
            h_flex()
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

    fn stage(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let current = self.state.read(cx).stage;
        let (sliding, strip) = motion::strip(current as usize, Stage::ALL.len(), window, cx);
        let show_timeline = Settings::get(cx).show_timeline;
        let bar = Drawer::new("timeline", Side::Bottom, show_timeline, 116., window, cx);
        let tabs = Stage::ALL.map(|(stage, label)| {
            let active = stage == current;
            div()
                .id(label)
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(active)
                .px_3()
                .h(px(30.))
                .flex()
                .items_center()
                .rounded(px(7.))
                .text_sm()
                .cursor_pointer()
                .text_color(if active { p.text } else { p.muted })
                .when(active && !sliding, |tab| tab.bg(p.bg))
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
        v_flex()
            .size_full()
            .min_w_0()
            .when(!Settings::get(cx).window.see_stage, |stage| stage.bg(p.bg))
            .child(
                h_flex().h(px(48.)).px_3().flex_none().child(
                    strip(h_flex(), p)
                        .p(px(3.))
                        .gap(px(2.))
                        .rounded(px(10.))
                        .bg(Palette::sheer(p.lifted, cx))
                        .border_1()
                        .border_color(p.line_strong)
                        .children(tabs),
                ),
            )
            .child(motion::enter(current as usize, view, window, cx))
            .when(show_timeline, |stage| stage.child(bar.slot(self.time_bar(p, cx))))
            .children(bar.over(self.time_bar(p, cx)))
    }

    fn time_bar(&self, p: Palette, cx: &App) -> impl IntoElement + use<> {
        div()
            .h(px(116.))
            .flex_none()
            .border_t_1()
            .border_color(p.line)
            .bg(Palette::sheer(p.raised, cx))
            .child(panel(&self.timeline))
    }
}

/// A panel that keeps its last picture until something it shows changes, so the
/// moving tree does not redraw the chat.
fn panel<V: Render>(view: &Entity<V>) -> impl IntoElement + use<V> {
    view.clone().cached(StyleRefinement::default().size_full())
}

impl Shell {
    fn session_list(&self, p: Palette, cx: &App) -> impl IntoElement + use<> {
        div()
            .w(px(250.))
            .flex_none()
            .border_r_1()
            .border_color(p.line)
            .bg(if Settings::get(cx).window.see_sidebars { Palette::sheer(p.raised, cx) } else { p.raised })
            .child(panel(&self.sessions))
    }

    fn side_chat(&self, p: Palette, cx: &App) -> impl IntoElement + use<> {
        div().size_full().when(!Settings::get(cx).window.see_chat, |chat| chat.bg(p.bg)).child(panel(&self.chat))
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let settings = Settings::get(cx).clone();
        let stage = self.stage(p, window, cx).into_any_element();
        let away = !self.state.read(cx).connection.is_up();
        let notice = Drawer::new("connection", Side::Top, away, 36., window, cx);
        let (notice, leaving) = match self.connection(p, window, cx) {
            Some(bar) if away => (Some(notice.slot(bar)), None),
            Some(bar) => (None, notice.over(bar)),
            None => (None, None),
        };
        let list = Drawer::new("sessions", Side::Left, settings.show_sessions, 250., window, cx);
        let chat = Drawer::new("chat", Side::Right, settings.show_chat, settings.chat_width, window, cx);
        v_flex()
            .id("shell")
            .track_focus(&self.focus)
            .size_full()
            .bg(Palette::sheer(p.bg, cx))
            .text_color(p.text)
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
            .child(self.title_bar(p, window, cx))
            .children(notice)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(settings.show_sessions, |row| row.child(list.slot(self.session_list(p, cx))))
                    // Without a zero minimum the split keeps its own width and runs off a small window.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(if settings.show_chat {
                                h_resizable("main")
                                    .child(resizable_panel().size_range(px(280.)..px(4000.)).child(stage))
                                    .child(
                                        resizable_panel()
                                            .size(px(settings.chat_width))
                                            .size_range(px(320.)..px(900.))
                                            .child(chat.slot(self.side_chat(p, cx))),
                                    )
                                    .into_any_element()
                            } else {
                                stage
                            })
                            .children(chat.over(self.side_chat(p, cx))),
                    )
                    .children(list.over(self.session_list(p, cx))),
            )
            // Right below the title bar.
            .children(leaving.map(|bar| div().absolute().top(px(44.)).left_0().right_0().child(bar)))
    }
}
