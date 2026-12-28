//! The bar at the top, with the items and the order the user wants.

use banyan_client::RunState;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Selectable, Sizable, StyledExt, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, Entity, Role, SharedString, TestSupportExt, Window, div, px};
use serde::{Deserialize, Serialize};

use super::arrange::{self, Board, Columns, Thing};
use super::{Command, Feature};
use crate::settings::Settings;
use crate::state::{AppState, Connection, Stage};
use crate::theme::Palette;
use crate::views::{palette, settings};

const KEY: &str = "topbar";

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Top bar",
    line: "Choose what the bar at the top shows and in what order, and make it lower.",
    commands: &[Command { id: "topbar.arrange", label: "Arrange the top bar", run: open }],
    open: Some(open),
    ..Feature::EMPTY
};

const THINGS: &[Thing] = &[
    Thing { id: "sessions", name: "Sessions button", line: "Shows or hides the list of sessions." },
    Thing { id: "dot", name: "State dot", line: "The colour of what the open agent is doing." },
    Thing {
        id: "title",
        name: "Session title",
        line: "The name of the open session. On the left it takes all free room.",
    },
    Thing { id: "state", name: "State in words", line: "How many agents work, or whether the service answers." },
    Thing { id: "cost", name: "Cost", line: "What this session and its agents cost so far." },
    Thing { id: "context", name: "Context used", line: "How full the model's memory was after the last step." },
    Thing { id: "search", name: "Search button", line: "Opens the command palette." },
    Thing { id: "settings", name: "Settings button", line: "Opens the settings." },
    Thing { id: "chat", name: "Chat button", line: "Shows or hides the chat." },
    Thing { id: "new", name: "New session button", line: "Starts an empty session." },
    Thing { id: "stop", name: "Stop button", line: "Stops the open agent. Shows only while it runs." },
    Thing {
        id: "stages",
        name: "View switcher",
        line: "Goes to the grove, the code map, agents, review or the terminal.",
    },
    Thing { id: "timeline", name: "Timeline button", line: "Shows or hides the timeline." },
    Thing { id: "model", name: "Model", line: "Which model answers." },
    Thing { id: "folder", name: "Project folder", line: "The folder agents work in." },
];

/// What stays longest when the window gets narrow, first to last.
const KEEP: &[&str] = &[
    "settings", "sessions", "chat", "stop", "title", "dot", "search", "state", "new", "timeline", "context", "cost",
    "stages", "model", "folder",
];

const TITLES: &[&str] = &["Left", "Middle", "Right", "Hidden"];

/// The room a title needs before other items give way to it, and the most it takes away from the left.
const TITLE: (f32, f32) = (120., 320.);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    left: Vec<String>,
    middle: Vec<String>,
    right: Vec<String>,
    compact: bool,
}

impl Default for Options {
    fn default() -> Self {
        let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
        Self {
            left: ids(&["sessions", "dot", "title"]),
            middle: Vec::new(),
            right: ids(&["state", "cost", "context", "search", "settings", "chat"]),
            compact: false,
        }
    }
}

impl Options {
    fn of(settings: &Settings) -> Self {
        super::options(settings, KEY)
    }

    fn height(&self) -> f32 {
        if self.compact { 34. } else { 44. }
    }
}

fn read(settings: &Settings) -> Columns {
    let options = Options::of(settings);
    vec![options.left, options.middle, options.right, Vec::new()]
}

fn write(settings: &mut Settings, columns: Columns) {
    let compact = Options::of(settings).compact;
    let mut columns = columns.into_iter();
    let mut next = || columns.next().unwrap_or_default();
    super::set_options(settings, KEY, &Options { left: next(), middle: next(), right: next(), compact });
}

/// Settings can be out of reach otherwise: the bar may hold no button and the user may not know the key.
fn lost_settings(columns: &Columns) -> bool {
    arrange::find(columns, "settings").is_none_or(|(column, _)| column + 1 == columns.len())
}

/// The user's own bar while the feature is on, and the standard one otherwise.
pub fn or(standard: impl IntoElement, state: &Entity<AppState>, cx: &App) -> AnyElement {
    if !super::is_on(Settings::get(cx), KEY) {
        return standard.into_any_element();
    }
    Bar { state: state.clone() }.into_any_element()
}

#[derive(IntoElement)]
struct Bar {
    state: Entity<AppState>,
}

/// The window buttons, and the space the bar keeps on its left.
const CONTROLS: f32 = 34. * 3. + 12.;

impl RenderOnce for Bar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = Palette::of(cx);
        let height = Options::of(Settings::get(cx)).height();
        let room = f32::from(window.viewport_size().width) - CONTROLS;
        TitleBar::new().h(px(height)).bg(Palette::sheer(p.raised, cx)).border_color(p.line).child(row(
            &self.state,
            room,
            window,
            cx,
        ))
    }
}

struct Item {
    id: &'static str,
    width: f32,
    draw: AnyElement,
}

fn row(state: &Entity<AppState>, room: f32, window: &mut Window, cx: &mut App) -> Div {
    let p = Palette::of(cx);
    let columns = arrange::tidy(read(Settings::get(cx)), THINGS);
    let small = arrange::measure(f32::from(window.rem_size()) * 0.875, window);
    let mut items: Vec<(usize, Item)> = Vec::new();
    for (side, ids) in columns.iter().take(3).enumerate() {
        items.extend(ids.iter().filter_map(|id| Some((side, draw(id, side, state, &small, p, cx)?))));
    }
    const GAP: f32 = 12.;
    let widths: Vec<(&str, f32)> = items.iter().map(|(_, item)| (item.id, item.width + GAP)).collect();
    let kept = arrange::fit(&widths, KEEP, room);
    let mut sides: [Vec<AnyElement>; 3] = Default::default();
    for ((side, item), kept) in items.into_iter().zip(kept) {
        if kept {
            sides[side].push(item.draw);
        }
    }
    let [left, middle, right] = sides;
    let centred = !middle.is_empty();
    h_flex()
        .w_full()
        .pr_2()
        .gap_3()
        .child(h_flex().flex_1().min_w_0().gap_3().children(left))
        .when(centred, |row| row.child(h_flex().flex_none().gap_3().children(middle)))
        .child(h_flex().flex_none().gap_3().justify_end().when(centred, |side| side.flex_1()).children(right))
}

fn draw(
    id: &str,
    side: usize,
    state: &Entity<AppState>,
    width: &dyn Fn(&SharedString) -> f32,
    p: Palette,
    cx: &App,
) -> Option<Item> {
    const BUTTON: f32 = 26.;
    let settings = Settings::get(cx);
    let shared = state;
    let state = shared.read(cx);
    let session = state.active.as_ref().and_then(|id| state.store.session(id));
    let family = || state.family().into_iter().filter_map(|id| state.store.session(&id));
    let button = |id, icon: IconName, tip| Button::new(id).ghost().small().icon(icon).tooltip(tip);
    let item = |id, width, draw: AnyElement| Some(Item { id, width, draw });
    let words = |id, text: SharedString, tone| {
        let width = width(&text);
        item(id, width, div().flex_none().whitespace_nowrap().text_sm().text_color(tone).child(text).into_any_element())
    };
    match id {
        "sessions" => {
            let toggle = button("toggle-sessions", IconName::PanelLeft, "Sessions")
                .selected(settings.show_sessions)
                .on_click(|_, _, cx| Settings::change(cx, |s| s.show_sessions = !s.show_sessions));
            item("sessions", BUTTON, toggle.into_any_element())
        }
        "dot" => {
            let run = session.map_or(RunState::Idle, |session| session.run);
            item("dot", 8., div().size(px(8.)).flex_none().rounded_full().bg(p.run(run)).into_any_element())
        }
        "title" => {
            let named = session.and_then(|session| session.info.title.clone());
            let title =
                named.unwrap_or_else(|| if session.is_some() { "Untitled session" } else { "New session" }.to_owned());
            let text = div().min_w_0().truncate().font_medium().child(title);
            let text = if side == 0 { text.flex_1() } else { text.max_w(px(TITLE.1)) };
            item("title", TITLE.0, text.into_any_element())
        }
        "state" => {
            let working = family().filter(|session| session.run.is_live()).count();
            let (text, tone) = state_words(&state.connection, working, p);
            words("state", text, tone)
        }
        "cost" => {
            let cost: f64 = family().map(|session| session.info.cost).sum();
            (cost > 0.).then(|| words("cost", format!("${cost:.2}").into(), p.muted)).flatten()
        }
        "context" => {
            let used = state.store.context_used(state.shown()?)?;
            words("context", format!("{:.0}% of context", used * 100.).into(), p.muted)
        }
        "model" => {
            let reference = match session {
                Some(session) => session.info.model.clone(),
                None => state.new_model.clone(),
            }?;
            let name = state.store.model(&reference).map(|model| model.name.clone()).filter(|name| !name.is_empty());
            words("model", name.unwrap_or(reference.id).into(), p.muted)
        }
        "folder" => {
            let name = state.directory.rsplit(['/', '\\']).find(|part| !part.is_empty())?;
            words("folder", name.to_owned().into(), p.muted)
        }
        "search" => {
            let state = shared.clone();
            let search = button("open-palette", IconName::Search, "Search commands, sessions and files")
                .on_click(move |_, window, cx| palette::open(state.clone(), window, cx));
            item("search", BUTTON, search.into_any_element())
        }
        "settings" => {
            let state = shared.clone();
            let open = button("open-settings", IconName::Settings, "Settings")
                .on_click(move |_, window, cx| settings::open(state.clone(), window, cx));
            item("settings", BUTTON, open.into_any_element())
        }
        "chat" => {
            let toggle = button("toggle-chat", IconName::PanelRight, "Chat")
                .selected(settings.show_chat)
                .on_click(|_, _, cx| Settings::change(cx, |s| s.show_chat = !s.show_chat));
            item("chat", BUTTON, toggle.into_any_element())
        }
        "timeline" => {
            let toggle = button("toggle-timeline", IconName::PanelBottom, "Timeline")
                .selected(settings.show_timeline)
                .on_click(|_, _, cx| Settings::change(cx, |s| s.show_timeline = !s.show_timeline));
            item("timeline", BUTTON, toggle.into_any_element())
        }
        "new" => {
            let state = shared.clone();
            let new = button("start-session", IconName::Plus, "New session")
                .on_click(move |_, _, cx| state.update(cx, |state, cx| state.close(cx)));
            item("new", BUTTON, new.into_any_element())
        }
        "stop" => {
            let id = state.shown()?.clone();
            if !state.store.session(&id)?.run.is_live() {
                return None;
            }
            let state = shared.clone();
            let stop = Button::new("stop-agent")
                .small()
                .label("Stop")
                .tooltip("Stop the open agent")
                .on_click(move |_, _, cx| state.update(cx, |state, cx| state.interrupt(&id, cx)));
            item("stop", 52., stop.into_any_element())
        }
        "stages" => {
            let names = Stage::ALL.iter().map(|(_, name)| width(&(*name).into()) + 18.).sum::<f32>();
            item("stages", names + 6., stages(shared, state.stage, p).into_any_element())
        }
        _ => None,
    }
}

fn stages(state: &Entity<AppState>, current: Stage, p: Palette) -> Div {
    h_flex()
        .flex_none()
        .h(px(26.))
        .p(px(2.))
        .gap(px(1.))
        .rounded(px(7.))
        .border_1()
        .border_color(p.line)
        .bg(p.lifted)
        .children(Stage::ALL.map(|(stage, name)| {
            let state = state.clone();
            let active = stage == current;
            div()
                .id(SharedString::from(format!("top-{name}")))
                .test_support()
                .role(Role::Tab)
                .aria_label(SharedString::from(format!("Go to {name}")))
                .aria_selected(active)
                .tab_index(0)
                .h_full()
                .px_2()
                .flex()
                .items_center()
                .rounded(px(5.))
                .text_sm()
                .cursor_pointer()
                .text_color(if active { p.text } else { p.muted })
                .when(active, |tab| tab.bg(p.bg))
                .hover(|tab| tab.text_color(p.text))
                .focus_visible(|tab| tab.text_color(p.text).bg(p.line))
                .child(name)
                .on_click(move |_, _, cx| state.update(cx, |state, cx| state.show(stage, cx)))
        }))
}

fn state_words(connection: &Connection, working: usize, p: Palette) -> (SharedString, gpui_kit::Hsla) {
    match connection {
        Connection::Live | Connection::Demo if working > 0 => (format!("{working} working").into(), p.lime),
        Connection::Live => ("Ready".into(), p.moss),
        Connection::Demo => ("Demo".into(), p.moss),
        Connection::Starting(step) => (step.clone(), p.amber),
        Connection::Lost(_) => ("Reconnecting".into(), p.amber),
        Connection::Failed(_) => ("Not connected".into(), p.coral),
    }
}

struct Screen {
    state: Entity<AppState>,
    board: Entity<Board>,
}

fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let state = state.clone();
    let view = cx.new(|cx| {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Screen { state, board: cx.new(|cx| Board::new(TITLES, THINGS, read, write, cx)) }
    });
    arrange::open_screen("Top bar", 560., view, window, cx);
}

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let options = Options::of(Settings::get(cx));
        let changed = options != Options::default();
        let lost = lost_settings(&arrange::tidy(read(Settings::get(cx)), THINGS));
        let room = f32::from(window.viewport_size().width - px(48.)).min(900.) - 70.;
        let height = |id: &'static str, label: &'static str, compact: bool| {
            let active = options.compact == compact;
            let button = Button::new(id).small().label(label).selected(active).on_click(move |_, _, cx| {
                Settings::change(cx, |s| super::set_options(s, KEY, &Options { compact, ..Options::of(s) }));
            });
            if active { button } else { button.ghost() }
        };
        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex()
                    .id("topbar-preview")
                    .flex_none()
                    .h(px(options.height()))
                    .pl_3()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.raised)
                    .overflow_hidden()
                    .child(row(&self.state, room, window, cx)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .min_h(px(28.))
                    .gap_1()
                    .child(div().pr_2().text_sm().child("Height"))
                    .child(height("topbar-normal", "Normal", false))
                    .child(height("topbar-compact", "Compact", true))
                    .child(div().flex_1().min_w_0().px_3().text_sm().text_color(p.muted).child(if lost {
                        format!("Settings stay in reach with {} or the palette.", settings_key())
                    } else {
                        "The preview has less room than your window, so it can show fewer items.".to_owned()
                    }))
                    .when(changed, |row| {
                        row.child(
                            Button::new("topbar-reset")
                                .small()
                                .label("Reset")
                                .tooltip("Back to the standard bar")
                                .on_click(|_, _, cx| {
                                    Settings::change(cx, |s| super::set_options(s, KEY, &Options::default()))
                                }),
                        )
                    }),
            )
            .child(div().flex_1().min_h_0().child(self.board.clone()))
    }
}

fn settings_key() -> &'static str {
    if cfg!(target_os = "macos") { "cmd and comma" } else { "ctrl and comma" }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_item_has_a_place_in_the_order_of_importance() {
        let mut ids: Vec<_> = THINGS.iter().map(|thing| thing.id).collect();
        let mut kept = KEEP.to_vec();
        ids.sort_unstable();
        kept.sort_unstable();
        assert_eq!(ids, kept);
    }

    #[test]
    fn moving_items_keeps_the_height_and_the_switch() {
        let mut settings = Settings::default();
        super::super::switch(&mut settings, KEY, true);
        super::super::set_options(&mut settings, KEY, &Options { compact: true, ..Options::default() });
        let mut columns = arrange::tidy(read(&settings), THINGS);
        arrange::place(&mut columns, "stages", 1, None);
        arrange::place(&mut columns, "settings", 3, None);
        write(&mut settings, columns.clone());
        assert!(super::super::is_on(&settings, KEY));
        let options = Options::of(&settings);
        assert!(options.compact && options.height() < Options::default().height());
        assert_eq!(options.middle, ["stages"]);
        assert!(lost_settings(&columns));
        assert!(!lost_settings(&arrange::tidy(read(&Settings::default()), THINGS)));
    }

    #[test]
    fn damaged_options_mean_the_standard_bar() {
        let mut settings = Settings::default();
        settings.extras.insert(KEY.into(), json!({ "on": true, "compact": "very", "left": 4 }));
        assert_eq!(Options::of(&settings), Options::default());
    }

    #[test]
    fn the_state_reads_as_the_standard_bar_does() {
        let p = crate::theme::SCHEMES[0].palette(true);
        assert_eq!(state_words(&Connection::Live, 2, p).0.as_ref(), "2 working");
        assert_eq!(state_words(&Connection::Live, 0, p).0.as_ref(), "Ready");
        assert_eq!(state_words(&Connection::Lost("x".into()), 2, p).0.as_ref(), "Reconnecting");
    }
}
