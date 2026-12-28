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
use crate::settings::Settings;
use crate::state::{AppState, Connection, Signal, Stage};
use crate::theme::{self, Palette};
use crate::views::{chat, fleet, grove, map, palette, performance, review, sessions, settings, terminal, timeline};

actions!(
    banyan,
    [
        OpenPalette,
        OpenSettings,
        NewSession,
        ToggleSessions,
        ToggleChat,
        ToggleTimeline,
        TogglePerformance,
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
        KeyBinding::new(main_key!("shift-f12"), TogglePerformance, None),
        KeyBinding::new(main_key!("1"), ShowGrove, None),
        KeyBinding::new(main_key!("2"), ShowMap, None),
        KeyBinding::new(main_key!("3"), ShowFleet, None),
        KeyBinding::new(main_key!("4"), ShowReview, None),
        KeyBinding::new(main_key!("5"), ShowTerminal, None),
        KeyBinding::new(main_key!("."), StopAgent, None),
        KeyBinding::new(main_key!("l"), GoLive, None),
    ]);
}

/// What the window itself shows of the state, so an event that changes none of it draws no frame.
#[derive(Clone, PartialEq)]
struct Outline {
    title: SharedString,
    run: RunState,
    working: usize,
    cost: SharedString,
    context: Option<SharedString>,
    connection: Connection,
    stage: Stage,
}

impl Outline {
    fn of(state: &AppState) -> Self {
        let session = state.active.as_ref().and_then(|id| state.store.session(id));
        let family = state.family();
        let sessions = || family.iter().filter_map(|id| state.store.session(id));
        let cost: f64 = sessions().map(|session| session.info.cost).sum();
        let used = state.shown().and_then(|id| state.store.context_used(id));
        Self {
            title: session
                .and_then(|session| session.info.title.clone())
                .unwrap_or_else(|| if session.is_some() { "Untitled session" } else { "New session" }.to_owned())
                .into(),
            run: session.map_or(RunState::Idle, |session| session.run),
            working: sessions().filter(|session| session.run.is_live()).count(),
            cost: if cost > 0.0 { format!("${cost:.2}") } else { String::new() }.into(),
            context: used.map(|used| format!("{:.0}% of context", used * 100.0).into()),
            connection: state.connection.clone(),
            stage: state.stage,
        }
    }
}

pub struct Shell {
    state: Entity<AppState>,
    outline: Outline,
    /// The next look at the store for alerts is already on its way.
    alerting: bool,
    focus: FocusHandle,
    sessions: Entity<sessions::Sessions>,
    grove: Entity<grove::Grove>,
    map: Entity<map::CodeMap>,
    fleet: Entity<fleet::Fleet>,
    review: Entity<review::Review>,
    terminal: Entity<terminal::Terminal>,
    chat: Entity<chat::Chat>,
    timeline: Entity<timeline::TimelineBar>,
    performance: Entity<performance::Performance>,
    alerts: Alerts,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |shell, state, cx| {
                let outline = Outline::of(state.read(cx));
                if shell.outline != outline {
                    shell.outline = outline;
                    cx.notify();
                }
            }),
            cx.subscribe_in(&state, window, |shell, _, signal, window, cx| match signal {
                Signal::Notice(text) => window.push_notification(Notification::warning(text.clone()), cx),
                Signal::Store(Change::Sessions | Change::Session(_) | Change::Permissions | Change::Forms) => {
                    // One look tells everything that changed, however many sessions did.
                    if !std::mem::replace(&mut shell.alerting, true) {
                        cx.defer_in(window, |shell, window, cx| {
                            shell.alerting = false;
                            shell.alert(window, cx);
                        });
                    }
                }
                _ => {}
            }),
            cx.observe_global_in::<Settings>(window, |_, window, cx| theme::install(window, cx)),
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
            performance: cx.new(|cx| performance::Performance::new(state.clone(), window, cx)),
            outline: Outline::of(state.read(cx)),
            alerting: false,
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

    fn title_bar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = Settings::get(cx);
        let (show_sessions, show_chat) = (settings.show_sessions, settings.show_chat);
        let Outline { title, run, working, cost, context, connection, .. } = self.outline.clone();
        let (note, tone) = match &connection {
            Connection::Live | Connection::Demo if working > 0 => (format!("{working} working"), p.lime),
            Connection::Live => ("Ready".to_owned(), p.moss),
            Connection::Demo => ("Demo".to_owned(), p.moss),
            Connection::Starting(step) => (step.to_string(), p.amber),
            Connection::Lost(_) => ("Reconnecting".to_owned(), p.amber),
            Connection::Failed(_) => ("Not connected".to_owned(), p.coral),
        };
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
                        .selected(show_sessions)
                        .tooltip("Sessions")
                        .on_click(|_, _, cx| Settings::change(cx, |s| s.show_sessions = !s.show_sessions)),
                )
                .child(div().size(px(8.)).rounded_full().bg(p.run(run)))
                .child(div().flex_1().min_w_0().truncate().font_medium().child(title))
                .child(h_flex().gap_2().text_sm().text_color(tone).child(note))
                .when(!cost.is_empty(), |bar| bar.child(div().text_sm().text_color(p.muted).child(cost)))
                .when_some(context, |bar, used| bar.child(div().text_sm().text_color(p.muted).child(used)))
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
                        .selected(show_chat)
                        .tooltip("Chat")
                        .on_click(|_, _, cx| Settings::change(cx, |s| s.show_chat = !s.show_chat)),
                ),
        )
    }

    /// Tells the user in words when the service is away, with a way back.
    fn connection(&self, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (tone, text, retry) = match &self.state.read(cx).connection {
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

    fn stage(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.state.read(cx).stage;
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
        v_flex()
            .size_full()
            .min_w_0()
            .when(!Settings::get(cx).window.see_stage, |stage| stage.bg(p.bg))
            .child(
                h_flex().h(px(48.)).px_3().flex_none().child(
                    h_flex()
                        .p(px(3.))
                        .gap(px(2.))
                        .rounded(px(10.))
                        .bg(Palette::sheer(p.lifted, cx))
                        .border_1()
                        .border_color(p.line_strong)
                        .children(tabs),
                ),
            )
            .child(div().flex_1().min_h_0().child(view))
            .when(Settings::get(cx).show_timeline, |stage| {
                stage.child(
                    div()
                        .h(px(116.))
                        .flex_none()
                        .border_t_1()
                        .border_color(p.line)
                        .bg(Palette::sheer(p.raised, cx))
                        .child(panel(&self.timeline)),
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let settings = Settings::get(cx);
        let (show_sessions, show_chat, chat_width) = (settings.show_sessions, settings.show_chat, settings.chat_width);
        let (see_sidebars, see_chat) = (settings.window.see_sidebars, settings.window.see_chat);
        let performance = settings.show_performance.then(|| self.performance.clone());
        if let Some(panel) = &performance {
            panel.read(cx).begin();
        }
        let stage = self.stage(p, cx).into_any_element();
        v_flex()
            .id("shell")
            .relative()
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
            .on_action(|_: &TogglePerformance, _, cx| {
                Settings::change(cx, |s| s.show_performance = !s.show_performance)
            })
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
                    .when(show_sessions, |row| {
                        row.child(
                            div()
                                .w(px(250.))
                                .flex_none()
                                .border_r_1()
                                .border_color(p.line)
                                .bg(if see_sidebars { Palette::sheer(p.raised, cx) } else { p.raised })
                                .child(panel(&self.sessions)),
                        )
                    })
                    // Without a zero minimum the split keeps its own width and runs off a small window.
                    .child(div().flex_1().min_w_0().child(if show_chat {
                        h_resizable("main")
                            .child(resizable_panel().size_range(px(280.)..px(4000.)).child(stage))
                            .child(resizable_panel().size(px(chat_width)).size_range(px(320.)..px(900.)).child(
                                div().size_full().when(!see_chat, |chat| chat.bg(p.bg)).child(panel(&self.chat)),
                            ))
                            .into_any_element()
                    } else {
                        stage
                    })),
            )
            .children(performance)
    }
}

#[cfg(all(test, feature = "driver"))]
mod tests {
    use std::sync::Arc;

    use banyan_client::Event;
    use gpui_kit::TestAppContext;
    use serde_json::{Value, json};

    use super::*;
    use crate::state::{Source, now};

    #[gpui_kit::test]
    fn words_of_an_answer_leave_the_outline_alone(cx: &mut TestAppContext) {
        let state = cx.update(|cx| cx.new(|cx| AppState::new(Source::Demo, cx)));
        let id = state.read_with(cx, |state, _| state.active.clone()).unwrap();
        let mut tell = |kind: &str, more: Value| {
            let mut data = json!({ "sessionID": id, "assistantMessageID": "msg_t", "ordinal": 0 });
            data.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            let (id, kind) = ("evt_t".into(), kind.into());
            let event = Event { id, kind, created: now(), data: Arc::new(data), location: None };
            state.update(cx, |state, cx| state.apply(&event, cx));
            state.read_with(cx, |state, _| Outline::of(state))
        };
        tell("session.step.started", json!({ "agent": "build" }));
        let before = tell("session.text.started", json!({}));
        assert_eq!((before.run, before.working), (RunState::Writing, before.working.max(1)));
        assert!(before == tell("session.text.delta", json!({ "delta": "words" })));
        let renamed = tell("session.renamed", json!({ "title": "Another name" }));
        assert_eq!(renamed.title, "Another name");
        assert!(before != renamed);
    }
}
