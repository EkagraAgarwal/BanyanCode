//! The window: title bar, session list, stage, chat and time machine.

use banyan_client::{Change, Id, RunState};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::{HandleEdge, h_resizable, resizable_panel, resize_handle};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ElementExt, Icon, IconName, Selectable, Sizable, StyledExt, TitleBar, WindowExt, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, App, Axis, Context, Div, DragMoveEvent, Empty, Entity, FocusHandle, KeyBinding, KeyDownEvent,
    ModifiersChangedEvent, Role, SharedString, StyleRefinement, Subscription, SystemNotification, TestSupportExt,
    Window, actions, div, px, relative,
};

use crate::alerts::Alerts;
use crate::held::Held;
use crate::own;
use crate::settings::{SaveProblem, Settings};
use crate::state::{AppState, Connection, Signal, Stage};
use crate::strip::Strip;
use crate::theme::{self, Palette};
use crate::views::chat::prompts::{self, NextPrompt, PreviousPrompt};
use crate::views::{
    chat, context_panel, find, fleet, follow, forest, grove, insight, look, map, palette, plan, review, sessions,
    settings, spend_panel, terminal, timeline, update,
};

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
        ShowPlan,
        ShowMap,
        ShowFleet,
        ShowReview,
        ShowTerminal,
        ShowInsight,
        ShowFollow,
        ShowForest,
        StopAgent,
        GoLive
    ]
);

/// The top edge of the timeline while it is dragged.
#[derive(Clone)]
struct TimelineEdge;

const TIMELINE_ROW: f32 = 44.0;
const TIMELINE_LEAST: f32 = 108.0;
const TIMELINE_MOST: f32 = 520.0;

/// A shortcut with the platform's main key: cmd on a Mac, ctrl elsewhere.
macro_rules! main_key {
    ($key:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $key) } else { concat!("ctrl-", $key) }
    };
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(main_key!("k"), OpenPalette, None),
        KeyBinding::new(main_key!("shift-p"), OpenPalette, None),
        KeyBinding::new(main_key!(","), OpenSettings, None),
        KeyBinding::new(main_key!("n"), NewSession, None),
        KeyBinding::new(main_key!("b"), ToggleSessions, None),
        KeyBinding::new(main_key!("j"), ToggleChat, None),
        KeyBinding::new(main_key!("shift-t"), ToggleTimeline, None),
        KeyBinding::new(main_key!("1"), ShowGrove, None),
        KeyBinding::new(main_key!("2"), ShowPlan, None),
        KeyBinding::new(main_key!("3"), ShowMap, None),
        KeyBinding::new(main_key!("4"), ShowFleet, None),
        KeyBinding::new(main_key!("5"), ShowReview, None),
        KeyBinding::new(main_key!("6"), ShowTerminal, None),
        KeyBinding::new(main_key!("7"), ShowInsight, None),
        KeyBinding::new(main_key!("8"), ShowFollow, None),
        KeyBinding::new(main_key!("0"), ShowForest, None),
        KeyBinding::new(main_key!("."), StopAgent, None),
        KeyBinding::new(main_key!("l"), GoLive, None),
    ]);
    prompts::bind_keys(cx);
    find::bind_keys(cx);
}

pub struct Shell {
    state: Entity<AppState>,
    focus: FocusHandle,
    updates: Entity<update::Updates>,
    tab_focus: [FocusHandle; Stage::ALL.len()],
    strip: Strip,
    pub(crate) held: Held,
    /// The overview of all sessions, while it is open.
    forest: Option<(Entity<forest::Forest>, Subscription)>,
    sessions: Entity<sessions::Sessions>,
    grove: Entity<grove::Grove>,
    plan: Entity<plan::PlanView>,
    map: Entity<map::CodeMap>,
    fleet: Entity<fleet::Fleet>,
    review: Entity<review::Review>,
    terminal: Entity<terminal::Terminal>,
    insight: Entity<insight::Desk>,
    follow: Entity<follow::FollowView>,
    chat: Entity<chat::Chat>,
    context: Entity<context_panel::ContextPanel>,
    spend: Entity<spend_panel::SpendPanel>,
    timeline: Entity<timeline::TimelineBar>,
    alerts: Alerts,
    look: Entity<look::Look>,
    pub(crate) settings: Entity<settings::Panel>,
    find: find::Layers,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.subscribe_in(&state, window, |shell, _, signal, window, cx| match signal {
                Signal::Done(text) => {
                    window.push_notification(Notification::success(text.clone()).shadow(Vec::new()), cx);
                }
                Signal::Notice(text) => {
                    window.push_notification(Notification::warning(text.clone()).shadow(Vec::new()), cx);
                }
                Signal::Store(Change::Sessions | Change::Session(_) | Change::Permissions | Change::Forms) => {
                    shell.alert(window, cx);
                }
                _ => {}
            }),
            cx.observe_global_in::<Settings>(window, |_, window, cx| theme::install(window, cx)),
            cx.observe_global_in::<SaveProblem>(window, |_, window, cx| {
                if let Some(text) = cx.global::<SaveProblem>().0.clone() {
                    window.push_notification(Notification::warning(text), cx);
                }
            }),
            // Sees shortcuts too, which never reach a key listener.
            cx.observe_keystrokes(|shell, _, _, cx| Held::end(shell, cx)),
            // A key let go in another window is not seen here.
            cx.observe_window_activation(window, |shell, window, cx| {
                Held::end(shell, cx);
                shell.look.update(cx, |look, cx| look.follow(window.modifiers(), window, cx));
            }),
            // Shortcuts start at the focused element, so hiding a panel that had the focus must not lose it.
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
        let updates = cx.new(|cx| update::Updates::new(state.clone(), cx));
        cx.observe(&updates, |_, _, cx| cx.notify()).detach();
        cx.set_global(update::UpdatesGlobal(updates.clone()));
        let focus = cx.focus_handle();
        let panel = cx.new(|cx| settings::Panel::new(focus.clone(), cx));
        own::attach(&state, window, cx);
        let map = cx.new(|cx| map::CodeMap::new(state.clone(), window, cx));
        let chat = cx.new(|cx| chat::Chat::new(state.clone(), window, cx));
        let shell = Self {
            settings: panel,
            look: cx.new(|cx| look::Look::new(state.clone(), window, cx)),
            find: find::Layers::new(state.clone(), chat.clone(), map.clone()),
            focus,
            updates,
            tab_focus: std::array::from_fn(|_| cx.focus_handle()),
            strip: Strip::default(),
            held: Held::default(),
            forest: None,
            sessions: cx.new(|cx| sessions::Sessions::new(state.clone(), window, cx)),
            grove: cx.new(|cx| grove::Grove::new(state.clone(), window, cx)),
            plan: cx.new(|cx| plan::PlanView::new(state.clone(), window, cx)),
            map,
            fleet: cx.new(|cx| fleet::Fleet::new(state.clone(), window, cx)),
            review: cx.new(|cx| review::Review::new(state.clone(), window, cx)),
            terminal: cx.new(|cx| terminal::Terminal::new(state.clone(), window, cx)),
            insight: cx.new(|cx| insight::Desk::new(state.clone(), window, cx)),
            follow: cx.new(|cx| follow::FollowView::new(state.clone(), None, cx)),
            chat,
            context: cx.new(|cx| context_panel::ContextPanel::new(state.clone(), cx)),
            spend: cx.new(|cx| spend_panel::SpendPanel::new(state.clone(), cx)),
            timeline: cx.new(|cx| timeline::TimelineBar::new(state.clone(), window, cx)),
            state,
            alerts: Alerts::default(),
            _subscriptions: subscriptions,
        };
        if !Settings::get(cx).show_chat {
            shell.focus.focus(window, cx);
        }
        shell
    }

    /// Tells the user what they would miss while another window is in front.
    fn alert(&mut self, window: &Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        // Everything already running or waiting at connect is old news.
        let alerts = self.alerts.next(&state.store, &state.found);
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

    /// Opens the overview of all sessions, or goes back from it.
    fn toggle_forest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.forest.is_some() {
            return self.leave_forest(window, cx);
        }
        let forest = cx.new(|cx| forest::Forest::new(self.state.clone(), window, cx));
        let subscription = cx.subscribe_in(&forest, window, |this, _, left: &forest::Left, window, cx| {
            if let forest::Left::For(id) = left {
                this.state.update(cx, |state, cx| {
                    state.open(id.clone(), cx);
                    state.show(Stage::Grove, cx);
                });
            }
            this.leave_forest(window, cx);
        });
        self.forest = Some((forest, subscription));
    }

    fn leave_forest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.forest = None;
        self.strip.reveal();
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn title_bar(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = Settings::get(cx).clone();
        let state = self.state.read(cx);
        let session = state.active.as_ref().and_then(|id| state.store.session(id));
        let title: SharedString = session
            .and_then(|session| session.info.title.clone())
            .unwrap_or_else(|| if session.is_some() { "Untitled session" } else { "New session" }.to_owned())
            .into();
        let badge = |action: &dyn Action| self.held.badge(action, p, cx);
        let (sessions_key, forest_key) = (badge(&ToggleSessions), badge(&ShowForest));
        let (palette_key, settings_key, chat_key) = (badge(&OpenPalette), badge(&OpenSettings), badge(&ToggleChat));
        let family = state.family();
        let sessions = || family.iter().filter_map(|id| state.store.session(id));
        let waiting = state.active.as_ref().and_then(|root| state.spend(root)).map(|spend| spend.waiting.as_slice());
        let held = |id: &Id| waiting.is_some_and(|waiting| waiting.contains(id));
        let paused = family.iter().filter(|id| held(id)).count();
        let working = sessions().filter(|session| session.run.is_live() && !held(&session.info.id)).count();
        let run = session.map_or(RunState::Idle, |session| session.run);
        let (note, tone) = match &state.connection {
            Connection::Live | Connection::Demo if paused > 0 && working > 0 => {
                (format!("{working} working, {paused} paused"), p.amber)
            }
            Connection::Live | Connection::Demo if paused > 0 => (format!("{paused} paused at the limit"), p.amber),
            Connection::Live | Connection::Demo if working > 0 => (format!("{working} working"), p.lime),
            Connection::Live => ("Ready".to_owned(), p.leaf),
            Connection::Demo => ("Demo".to_owned(), p.leaf),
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
                    clickable(
                        Button::new("toggle-sessions")
                            .ghost()
                            .small()
                            .icon(IconName::PanelLeft)
                            .selected(settings.show_sessions)
                            .tooltip("Sessions")
                            .on_click(|_, _, cx| Settings::change(cx, |s| s.show_sessions = !s.show_sessions)),
                    )
                    .children(sessions_key),
                )
                .child(
                    clickable(
                        Button::new("open-forest")
                            .ghost()
                            .small()
                            .icon(own::split::icon(Stage::Grove))
                            .selected(self.forest.is_some())
                            .tooltip("All sessions")
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_forest(window, cx))),
                    )
                    .children(forest_key),
                )
                .child(div().size(px(8.)).rounded_full().bg(p.run(run)))
                .child(div().flex_1().min_w_0().truncate().font_medium().child(title))
                .child(h_flex().gap_2().text_sm().text_color(tone).child(note))
                .children(self.updates.update(cx, |updates, cx| updates.button("title-update", cx)).map(clickable))
                .child(clickable(self.spend.clone()))
                .child(clickable(self.context.clone()))
                .children(own::titlebars(&self.state, window, cx).into_iter().map(clickable))
                .child(
                    clickable(
                        Button::new("open-palette")
                            .ghost()
                            .small()
                            .icon(IconName::Search)
                            .tooltip("Search commands, sessions and files")
                            .on_click(cx.listener(|this, _, window, cx| palette::open(this.state.clone(), window, cx))),
                    )
                    .children(palette_key),
                )
                .child(
                    clickable(
                        Button::new("open-settings")
                            .ghost()
                            .small()
                            .icon(IconName::Settings)
                            .tooltip("Settings")
                            .on_click(
                                cx.listener(|this, _, window, cx| settings::open(this.state.clone(), window, cx)),
                            ),
                    )
                    .children(settings_key),
                )
                .child(
                    clickable(
                        Button::new("toggle-chat")
                            .ghost()
                            .small()
                            .icon(IconName::PanelRight)
                            .selected(settings.show_chat)
                            .tooltip("Chat")
                            .on_click(|_, _, cx| Settings::change(cx, |s| s.show_chat = !s.show_chat)),
                    )
                    .children(chat_key),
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

    fn stage(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = own::split::main_stage(self.state.read(cx).stage, cx);
        let insight_on = insight::any_on(cx);
        let motion = Settings::get(cx).effects.motion;
        let agents = self.state.read(cx).family().len();
        let timeline_room = timeline_height(Settings::get(cx), agents);
        let visible: Vec<usize> = Stage::ALL
            .iter()
            .enumerate()
            .filter(|(_, (stage, _))| *stage != Stage::Insight || insight_on)
            .map(|(ix, _)| ix)
            .collect();
        // Tabs never wrap or run out of sight: without room for every name, only the open one keeps its own.
        let room = self.strip.wide();
        let names = 58.0 * visible.len() as f32;
        let (narrow, short) = (room > 0.0 && room < names + 60.0, room > 0.0 && room < names);
        let current_visible = visible.iter().any(|&ix| Stage::ALL[ix].0 == current);
        let handles: Vec<FocusHandle> = self.tab_focus.to_vec();
        let tabs = visible.iter().enumerate().map(|(pos, &ix)| {
            let (stage, label) = Stage::ALL[ix];
            let active = stage == current;
            // One tab stop for the whole list, on the selected tab. Arrows move
            // focus between tabs; Enter or Space chooses the focused one.
            // When the selected stage has no tab, the first tab keeps the stop.
            self.tab_focus[ix].clone().tab_stop(active || (pos == 0 && !current_visible));
            let handles = handles.clone();
            let visible = visible.clone();
            div()
                .on_prepaint({
                    let place = self.strip.tab(ix);
                    move |bounds, _, _| place(bounds)
                })
                .id(label)
                .test_support()
                .track_focus(&self.tab_focus[ix])
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(active)
                .aria_position_in_set(pos + 1)
                .aria_size_of_set(visible.len())
                .px(px(if narrow { 6. } else { 11. }))
                .h(px(40.))
                .flex()
                .flex_none()
                .items_center()
                .relative()
                .text_sm()
                .cursor_pointer()
                .text_color(if active { p.text } else { p.muted })
                .hover(|tab| tab.text_color(p.text))
                .children(self.held.badge(shows(stage).as_ref(), p, cx).map(|badge| badge.top(px(3.))))
                .focus_visible(|tab| tab.bg(p.lifted).text_color(p.text))
                .map(|tab| match short && !active {
                    true => tab
                        .child(Icon::new(own::split::icon(stage)).size(px(15.)))
                        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx)),
                    false => tab.child(label),
                })
                .on_key_down(cx.listener(move |_, event: &KeyDownEvent, window, cx| {
                    let focus = match event.keystroke.key.as_str() {
                        "left" | "up" => Some(visible[(pos + visible.len() - 1) % visible.len()]),
                        "right" | "down" => Some(visible[(pos + 1) % visible.len()]),
                        "home" => visible.first().copied(),
                        "end" => visible.last().copied(),
                        _ => None,
                    };
                    if let Some(next) = focus {
                        handles[next].focus(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| this.show(stage, cx)))
        });
        let veil = self.strip.veil(current, motion, p);
        let veil = std::cell::RefCell::new(veil.map(IntoElement::into_any_element));
        let under = self.grove.read(cx).under();
        let view = |stage| match stage {
            Stage::Grove => {
                let under = under.clone().map(|under| under.cached(StyleRefinement::default().absolute().size_full()));
                // Close up, the tree reaches past its pane.
                div()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .children(under)
                    .child(panel(&self.grove))
                    .into_any_element()
            }
            Stage::Plan => panel(&self.plan).into_any_element(),
            Stage::Map => panel(&self.map).into_any_element(),
            Stage::Fleet => panel(&self.fleet).into_any_element(),
            Stage::Review => panel(&self.review).into_any_element(),
            Stage::Terminal => panel(&self.terminal).into_any_element(),
            Stage::Insight => panel(&self.insight).into_any_element(),
            Stage::Follow => panel(&self.follow).into_any_element(),
        };
        let view = |stage| {
            let veil = (stage == current).then(|| veil.take()).flatten();
            div().relative().size_full().child(view(stage)).children(veil)
        };
        let view = |stage| view(stage).into_any_element();
        let active = visible.iter().copied().find(|&ix| Stage::ALL[ix].0 == current);
        let row = h_flex().relative().w_full().h(px(40.)).px_1().flex_none().overflow_hidden();
        let row = row
            .child(h_flex().id("stage-tabs").role(Role::TabList).min_w_0().children(tabs))
            .child(self.strip.line(active, motion, p));
        let body = own::split::around(&self.state, current, row.into_any_element(), view, window, cx);
        let change = |cx: &mut App, to: f32| {
            Settings::change(cx, |settings| {
                // Dragged below the least height it folds, and dragged up from there it opens again.
                settings.timeline_folded = to < TIMELINE_LEAST * 0.8;
                if !settings.timeline_folded {
                    settings.timeline_height = to.clamp(TIMELINE_LEAST, TIMELINE_MOST).round();
                }
            });
        };
        let handle = resize_handle::<TimelineEdge, Empty>("timeline-edge", Axis::Vertical)
            .inside(HandleEdge::Leading)
            .tab_index(0)
            .role(Role::Splitter)
            .aria_label("Height of the timeline")
            .focus_visible(|handle| handle.bg(p.lifted))
            .on_drag(TimelineEdge, |_, _, _, cx| cx.new(|_| Empty))
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                let settings = Settings::get(cx);
                let now = timeline_height(settings, agents);
                let to = match event.keystroke.key.as_str() {
                    "up" if settings.timeline_folded => TIMELINE_LEAST,
                    "up" => now + 24.0,
                    "down" if now <= TIMELINE_LEAST => 0.0,
                    "down" => (now - 24.0).max(TIMELINE_LEAST),
                    _ => return,
                };
                cx.stop_propagation();
                change(cx, to);
            })
            .on_click(|event, _, cx| {
                if event.click_count() == 2 {
                    Settings::change(cx, |settings| settings.timeline_folded = !settings.timeline_folded);
                }
            });
        v_flex()
            .id("stage")
            .size_full()
            .min_w_0()
            .on_drag_move(move |event: &DragMoveEvent<TimelineEdge>, _, cx| {
                let bounds = event.bounds;
                let most = f32::from(bounds.size.height) * 0.6;
                let to = f32::from(bounds.bottom() - event.event.position.y).min(most.max(TIMELINE_LEAST));
                if to.is_finite() {
                    change(cx, to);
                }
            })
            .bg(if Settings::get(cx).window.see_stage { Palette::sheer(p.bg, cx) } else { p.bg })
            .child(div().flex_1().min_h_0().child(body))
            .when(timeline_room > 0.0, |stage| {
                stage.child(
                    div()
                        .h(px(timeline_room))
                        .max_h(relative(0.6))
                        .flex_none()
                        .relative()
                        .border_t_1()
                        .border_color(p.line)
                        .bg(Palette::sheer(p.raised, cx))
                        .child(panel(&self.timeline))
                        .child(handle),
                )
            })
    }
}

/// The room the timeline takes: nothing while hidden or with no agent to show,
/// one row while folded, and never more than its lanes fill.
pub fn timeline_height(settings: &Settings, agents: usize) -> f32 {
    if !settings.show_timeline || agents == 0 {
        return 0.0;
    }
    if settings.timeline_folded {
        return TIMELINE_ROW;
    }
    settings.timeline_height.clamp(TIMELINE_LEAST, TIMELINE_MOST).min(timeline::natural_height(agents))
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
        let (footers, overlays) = (own::footers(&self.state, window, cx), own::overlays(&self.state, window, cx));
        let root = v_flex()
            .id("shell")
            .relative()
            .track_focus(&self.focus)
            .size_full()
            .text_color(p.text)
            .on_modifiers_changed(cx.listener(|this, keys: &ModifiersChangedEvent, window, cx| {
                Held::follow(this, keys.modifiers, cx);
                this.look.update(cx, |look, cx| look.follow(keys.modifiers, window, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| palette::open(this.state.clone(), window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| settings::open(this.state.clone(), window, cx)))
            .on_action(cx.listener(|this, _: &NewSession, _, cx| this.state.update(cx, |state, cx| state.close(cx))))
            .on_action(cx.listener(|this, _: &PreviousPrompt, _, cx| {
                this.chat.update(cx, |chat, cx| chat.step_prompt(false, cx))
            }))
            .on_action(
                cx.listener(|this, _: &NextPrompt, _, cx| this.chat.update(cx, |chat, cx| chat.step_prompt(true, cx))),
            )
            .on_action(|_: &ToggleSessions, _, cx| Settings::change(cx, |s| s.show_sessions = !s.show_sessions))
            .on_action(|_: &ToggleChat, _, cx| Settings::change(cx, |s| s.show_chat = !s.show_chat))
            .on_action(|_: &ToggleTimeline, _, cx| Settings::change(cx, |s| s.show_timeline = !s.show_timeline))
            .on_action(cx.listener(|this, _: &ShowGrove, _, cx| this.show(Stage::Grove, cx)))
            .on_action(cx.listener(|this, _: &ShowPlan, _, cx| this.show(Stage::Plan, cx)))
            .on_action(cx.listener(|this, _: &ShowMap, _, cx| this.show(Stage::Map, cx)))
            .on_action(cx.listener(|this, _: &ShowFleet, _, cx| this.show(Stage::Fleet, cx)))
            .on_action(cx.listener(|this, _: &ShowReview, _, cx| this.show(Stage::Review, cx)))
            .on_action(cx.listener(|this, _: &ShowTerminal, _, cx| this.show(Stage::Terminal, cx)))
            .on_action(cx.listener(|this, _: &ShowFollow, _, cx| this.show(Stage::Follow, cx)))
            .on_action(cx.listener(|this, _: &ShowInsight, _, cx| {
                if insight::any_on(cx) {
                    return this.show(Stage::Insight, cx);
                }
                let hint = "Insight has no lens on. Turn one on in Settings, under Behaviour.";
                this.state.update(cx, |state, cx| state.notice(hint, cx));
            }))
            .on_action(cx.listener(|this, _: &ShowForest, window, cx| this.toggle_forest(window, cx)))
            .on_action(cx.listener(|this, _: &GoLive, _, cx| this.state.update(cx, |state, cx| state.seek(None, cx))))
            .on_action(cx.listener(|this, _: &StopAgent, _, cx| {
                this.state.update(cx, |state, cx| {
                    if let Some(id) = state.shown().cloned() {
                        state.interrupt(&id, cx);
                    }
                })
            }))
            .child(self.title_bar(p, window, cx))
            .children(self.connection(p, cx))
            .children(self.updates.update(cx, |updates, cx| updates.mismatch(p, cx)))
            .child(if let Some((forest, _)) = &self.forest {
                div().flex_1().min_h_0().child(forest.clone()).into_any_element()
            } else {
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(settings.show_sessions, |row| {
                        row.child(
                            div()
                                .w(px(250.))
                                .flex_none()
                                .border_r_1()
                                .border_color(p.line)
                                .bg(if settings.window.see_sidebars { Palette::sheer(p.raised, cx) } else { p.raised })
                                .child(panel(&self.sessions)),
                        )
                    })
                    // Without a zero minimum the split keeps its own width and runs off a small window.
                    .child(div().flex_1().min_w_0().child(if settings.show_chat {
                        h_resizable("main")
                            .on_resize(|panels, _, cx| {
                                let Some(width) = panels.read(cx).sizes().get(1).map(|width| f32::from(*width)) else {
                                    return;
                                };
                                Settings::change(cx, |s| s.chat_width = width.round());
                            })
                            .child(resizable_panel().size_range(px(280.)..px(4000.)).child(stage))
                            .child(
                                resizable_panel().size(px(settings.chat_width)).size_range(px(320.)..px(900.)).child(
                                    div()
                                        .size_full()
                                        .bg(if settings.window.see_chat { Palette::sheer(p.bg, cx) } else { p.bg })
                                        .child(panel(&self.chat)),
                                ),
                            )
                            .into_any_element()
                    } else {
                        stage
                    }))
                    .into_any_element()
            })
            .children(footers)
            .children(overlays)
            .child(self.settings.clone())
            .child(self.look.clone());
        self.find.attach(root, window, cx)
    }
}

/// What the shortcut of a tab does.
fn shows(stage: Stage) -> Box<dyn Action> {
    match stage {
        Stage::Grove => Box::new(ShowGrove),
        Stage::Plan => Box::new(ShowPlan),
        Stage::Map => Box::new(ShowMap),
        Stage::Fleet => Box::new(ShowFleet),
        Stage::Review => Box::new(ShowReview),
        Stage::Terminal => Box::new(ShowTerminal),
        Stage::Insight => Box::new(ShowInsight),
        Stage::Follow => Box::new(ShowFollow),
    }
}

/// Keeps a control on the title bar out of the drag area behind it. Windows takes every press there as a
/// window move, so without this a click never reaches the control.
fn clickable(control: impl IntoElement) -> Div {
    div().relative().flex_none().occlude().child(control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timeline_takes_only_the_room_its_lanes_fill() {
        let tall = Settings { timeline_height: 400.0, ..Settings::default() };
        assert_eq!(timeline_height(&tall, 0), 0.0);
        assert!(timeline_height(&tall, 1) < timeline_height(&tall, 4));
        assert_eq!(timeline_height(&tall, 40), 400.0);
        let folded = Settings { timeline_folded: true, ..Settings::default() };
        assert_eq!(timeline_height(&folded, 40), TIMELINE_ROW);
        let hidden = Settings { show_timeline: false, ..Settings::default() };
        assert_eq!(timeline_height(&hidden, 40), 0.0);
    }
}
