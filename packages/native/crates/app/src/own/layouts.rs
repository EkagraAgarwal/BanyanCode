//! Layouts: arrangements of the window saved under a name and brought back with alt-1 to alt-9.

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::ResizableState;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, Entity, FontWeight, Global, KeyBinding, Keystroke, NoAction, Role,
    SharedString, Subscription, Window, div, px, relative,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::own::{self, Command, FEATURES, Feature, RunCommand};
use crate::settings::{Density, Settings};
use crate::state::{AppState, Stage};
use crate::theme::{self, Palette, SCHEMES};

const KEY: &str = "layouts";
/// Where Split view keeps its options. They are stored and put back as they are.
const SPLIT: &str = "split";

macro_rules! numbered {
    ($($id:literal $label:literal $ix:literal),*) => {
        &[
            Command { id: "layouts", label: "Layouts", run: open },
            Command { id: "layout-save", label: "Save this layout", run: save_here },
            Command { id: "layout-back", label: "Back to the layout before", run: back },
            $(Command { id: $id, label: $label, run: |state, _, cx| go(state, $ix, cx) },)*
        ]
    };
}

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Layouts",
    line: "Save how the window is arranged under a name, and switch with alt-1 to alt-9.",
    commands: numbered!(
        "layout-1" "Use layout 1" 0,
        "layout-2" "Use layout 2" 1,
        "layout-3" "Use layout 3" 2,
        "layout-4" "Use layout 4" 3,
        "layout-5" "Use layout 5" 4,
        "layout-6" "Use layout 6" 5,
        "layout-7" "Use layout 7" 6,
        "layout-8" "Use layout 8" 7,
        "layout-9" "Use layout 9" 8
    ),
    open: Some(open),
    start: Some(start),
    ..Feature::EMPTY
};

const CHAT: std::ops::RangeInclusive<f32> = 320.0..=900.0;
const KEYS: [&str; 9] = ["alt-1", "alt-2", "alt-3", "alt-4", "alt-5", "alt-6", "alt-7", "alt-8", "alt-9"];
const NAME_LENGTH: usize = 40;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Layout {
    name: String,
    stage: String,
    split: Option<Value>,
    sessions: bool,
    chat: bool,
    timeline: bool,
    chat_width: f32,
    density: Density,
    /// Only kept when the user asks for it.
    scheme: Option<String>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            name: String::new(),
            stage: key(Stage::Grove).into(),
            split: None,
            sessions: true,
            chat: true,
            timeline: true,
            chat_width: 440.0,
            density: Density::Comfortable,
            scheme: None,
        }
    }
}

fn key(stage: Stage) -> &'static str {
    match stage {
        Stage::Grove => "grove",
        Stage::Map => "map",
        Stage::Fleet => "agents",
        Stage::Review => "review",
        Stage::Terminal => "terminal",
    }
}

fn find(name: &str) -> Option<(Stage, &'static str)> {
    Stage::ALL.into_iter().find(|(stage, _)| key(*stage) == name)
}

fn icon(stage: Stage) -> IconName {
    match stage {
        Stage::Grove => IconName::TreePine,
        Stage::Map => IconName::Building2,
        Stage::Fleet => IconName::Bot,
        Stage::Review => IconName::FileDiff,
        Stage::Terminal => IconName::SquareTerminal,
    }
}

/// What a stored split means, as far as a layout needs to know.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Beside {
    stage: Stage,
    down: bool,
    ratio: f32,
}

impl Layout {
    fn stage(&self) -> Stage {
        find(&self.stage).map_or(Stage::Grove, |(stage, _)| stage)
    }

    fn beside(&self) -> Option<Beside> {
        let split = self.split.as_ref()?;
        let (stage, _) = find(split.get("other")?.as_str()?)?;
        let ratio = split.get("ratio").and_then(Value::as_f64).unwrap_or(0.5) as f32;
        let down = split.get("down").and_then(Value::as_bool).unwrap_or(false);
        (stage != self.stage()).then(|| Beside { stage, down, ratio: ratio.clamp(0.15, 0.85) })
    }

    /// The arrangement the window has now.
    fn capture(settings: &Settings, stage: Stage) -> Self {
        let mut split = settings.extras.get(SPLIT).filter(|_| own::is_on(settings, SPLIT)).cloned();
        if let Some(split) = split.as_mut().and_then(Value::as_object_mut) {
            split.remove("on");
        }
        let mut layout = Self {
            name: String::new(),
            stage: key(stage).into(),
            split,
            sessions: settings.show_sessions,
            chat: settings.show_chat,
            timeline: settings.show_timeline,
            chat_width: settings.chat_width,
            density: settings.density,
            scheme: Some(settings.scheme.clone()),
        };
        if layout.beside().is_none() {
            layout.split = None;
        }
        layout
    }

    /// Everything but the stage, which is not a setting.
    fn arrange(&self, settings: &mut Settings) {
        settings.show_sessions = self.sessions;
        settings.show_chat = self.chat;
        settings.show_timeline = self.timeline;
        settings.density = self.density;
        if self.chat && self.chat_width.is_finite() {
            settings.chat_width = self.chat_width.clamp(*CHAT.start(), *CHAT.end());
        }
        if let Some(scheme) = self.scheme.as_ref().filter(|id| scheme_name(settings, id).is_some()) {
            settings.scheme = scheme.clone();
        }
        let on = own::is_on(settings, SPLIT);
        if self.split.is_none() && !settings.extras.contains_key(SPLIT) {
            return;
        }
        let split = self.split.clone().filter(Value::is_object).unwrap_or_else(|| json!({ "other": null }));
        own::set_options(settings, SPLIT, &split);
        own::switch(settings, SPLIT, on);
    }

    /// Whether the window looks like this layout. Small differences in size do not count.
    fn matches(&self, now: &Self, split_works: bool) -> bool {
        let same_split = match (self.beside(), now.beside()) {
            (Some(a), Some(b)) => a.stage == b.stage && a.down == b.down && (a.ratio - b.ratio).abs() < 0.03,
            (None, None) => true,
            _ => !split_works,
        };
        same_split
            && self.stage() == now.stage()
            && (self.sessions, self.chat, self.timeline, self.density)
                == (now.sessions, now.chat, now.timeline, now.density)
            && (!self.chat || (self.chat_width - now.chat_width).abs() < 8.0)
            && self.scheme.as_ref().is_none_or(|scheme| Some(scheme) == now.scheme.as_ref())
    }

    /// "Grove and Review side by side, with chat and time bar".
    fn describe(&self) -> String {
        let name = |stage: Stage| find(key(stage)).map_or("", |(_, label)| label);
        let stages = match self.beside() {
            Some(other) if other.down => format!("{} above {}", name(self.stage()), name(other.stage)),
            Some(other) => format!("{} beside {}", name(self.stage()), name(other.stage)),
            None => name(self.stage()).to_owned(),
        };
        let panels: Vec<&str> = [(self.sessions, "sessions"), (self.chat, "chat"), (self.timeline, "time bar")]
            .into_iter()
            .filter_map(|(shown, name)| shown.then_some(name))
            .collect();
        let panels = match panels.as_slice() {
            [] => "nothing else".to_owned(),
            [only] => (*only).to_owned(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        };
        let compact = if self.density == Density::Compact { ", compact" } else { "" };
        format!("{stages}, with {panels}{compact}")
    }
}

fn scheme_name(settings: &Settings, id: &str) -> Option<String> {
    let known = SCHEMES.iter().find(|scheme| scheme.id == id).map(|scheme| scheme.name.to_owned());
    known.or_else(|| settings.custom_schemes.iter().find(|own| own.id() == id).map(|own| own.name.clone()))
}

fn starting() -> Vec<Layout> {
    let beside = |other: Stage, down: bool, ratio: f32| Some(json!({ "other": key(other), "down": down, "ratio": ratio }));
    let plain = |name: &str, stage: Stage| Layout { name: name.into(), stage: key(stage).into(), ..Layout::default() };
    vec![
        Layout { sessions: false, ..plain("Watch", Stage::Grove) },
        Layout { sessions: false, chat: false, timeline: false, ..plain("Review", Stage::Review) },
        Layout {
            sessions: false,
            timeline: false,
            chat_width: 540.0,
            split: beside(Stage::Terminal, true, 0.65),
            ..plain("Pair", Stage::Review)
        },
        Layout { split: beside(Stage::Review, false, 0.5), ..plain("Everything", Stage::Grove) },
        Layout {
            sessions: false,
            timeline: false,
            chat_width: 340.0,
            density: Density::Compact,
            ..plain("Small screen", Stage::Grove)
        },
    ]
}

/// The saved layouts. A damaged one is left out, the others stay.
fn saved(settings: &Settings) -> Vec<Layout> {
    let Some(items) = settings.extras.get(KEY).and_then(|options| options.get("items")).and_then(Value::as_array)
    else {
        return starting();
    };
    items
        .iter()
        .filter_map(|item| serde_json::from_value::<Layout>(item.clone()).ok())
        .filter(|layout| !layout.name.trim().is_empty())
        .collect()
}

fn store(settings: &mut Settings, layouts: &[Layout]) {
    own::set_options(settings, KEY, &json!({ "items": layouts }));
}

/// The wanted name, with a number when another layout has it.
fn free_name(layouts: &[Layout], wanted: &str) -> String {
    let wanted: String = wanted.trim().chars().take(NAME_LENGTH).collect();
    let wanted = if wanted.is_empty() { "My layout".to_owned() } else { wanted };
    let taken = |name: &str| layouts.iter().any(|layout| layout.name.eq_ignore_ascii_case(name));
    std::iter::once(wanted.clone())
        .chain((2..).map(|n| format!("{wanted} {n}")))
        .find(|name| !taken(name))
        .unwrap_or(wanted)
}

#[derive(Default)]
struct Session {
    /// How things were before the last switch.
    before: Option<Layout>,
    /// Goes up when a layout sets the chat width, so the row takes it over.
    epoch: usize,
    bound: bool,
}

impl Global for Session {}

/// The id of the shell's stage and chat row. A new one makes it read the chat width again.
pub fn row_id(cx: &App) -> ElementId {
    match cx.try_global::<Session>().map_or(0, |session| session.epoch) {
        0 => "main".into(),
        epoch => ("main", epoch).into(),
    }
}

/// Remembers the width the user drags the chat to, so a layout can hold it.
pub fn row_resized(row: &Entity<ResizableState>, _: &mut Window, cx: &mut App) {
    if !own::is_on(Settings::get(cx), KEY) {
        return;
    }
    let Some(&width) = row.read(cx).sizes().get(1) else { return };
    let width = f32::from(width).round();
    if CHAT.contains(&width) {
        Settings::change(cx, |settings| settings.chat_width = width);
    }
}

fn start(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    cx.set_global(Session::default());
    bind(cx);
    window.observe_global::<Settings>(cx, |_, cx| bind(cx)).detach();
}

/// Alt and a number belong to the layouts only while the feature is on.
fn bind(cx: &mut App) {
    let on = own::is_on(Settings::get(cx), KEY);
    if cx.global::<Session>().bound == on {
        return;
    }
    cx.global_mut::<Session>().bound = on;
    cx.bind_keys(KEYS.into_iter().enumerate().map(|(ix, keys)| {
        if on {
            KeyBinding::new(keys, RunCommand(format!("layout-{}", ix + 1).into()), None)
        } else {
            KeyBinding::new(keys, NoAction {}, None)
        }
    }));
    // Written down from the start, so other features can offer the layouts by name.
    if on && Settings::get(cx).extras.get(KEY).is_none_or(|options| options.get("items").is_none()) {
        Settings::change(cx, |settings| store(settings, &starting()));
    }
}

fn here(state: &Entity<AppState>, cx: &App) -> Layout {
    Layout::capture(Settings::get(cx), state.read(cx).stage)
}

fn go(state: &Entity<AppState>, ix: usize, cx: &mut App) {
    if let Some(layout) = saved(Settings::get(cx)).get(ix) {
        apply(state, layout, cx);
    }
}

fn apply(state: &Entity<AppState>, layout: &Layout, cx: &mut App) {
    let before = here(state, cx);
    let session = cx.global_mut::<Session>();
    session.before = Some(before);
    session.epoch += 1;
    Settings::change(cx, |settings| layout.arrange(settings));
    let stage = layout.stage();
    if state.read(cx).stage != stage {
        state.update(cx, |state, cx| state.show(stage, cx));
    }
}

fn back(state: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    if let Some(before) = cx.global::<Session>().before.clone() {
        apply(state, &before, cx);
    }
}

fn save(state: &Entity<AppState>, name: &str, cx: &mut App) -> usize {
    let mut layouts = saved(Settings::get(cx));
    let name = free_name(&layouts, name);
    layouts.push(Layout { name, scheme: None, ..here(state, cx) });
    Settings::change(cx, |settings| store(settings, &layouts));
    layouts.len() - 1
}

fn save_here(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let at = save(state, "", cx);
    let Some(name) = saved(Settings::get(cx)).get(at).map(|layout| layout.name.clone()) else { return };
    let text = if at < 9 { format!("Saved as {name}. Press alt-{} for it.", at + 1) } else { format!("Saved as {name}.") };
    window.push_notification(Notification::info(text), cx);
}

/// One area of the window in a diagram, in shares of its width and height.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    part: Part,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Sessions,
    Stage(Stage),
    Chat,
    Timeline,
}

/// Where everything goes in a window of the usual size.
fn plan(layout: &Layout) -> Vec<Area> {
    const WIDTH: f32 = 1440.0;
    let mut areas = Vec::new();
    let left = if layout.sessions { 250.0 / WIDTH } else { 0.0 };
    let chat = if layout.chat { layout.chat_width.clamp(*CHAT.start(), *CHAT.end()) / WIDTH } else { 0.0 };
    let low = if layout.timeline { 0.15 } else { 0.0 };
    let (wide, high) = (1.0 - left - chat, 1.0 - low);
    if layout.sessions {
        areas.push(Area { part: Part::Sessions, x: 0.0, y: 0.0, w: left, h: 1.0 });
    }
    let main = Part::Stage(layout.stage());
    match layout.beside() {
        None => areas.push(Area { part: main, x: left, y: 0.0, w: wide, h: high }),
        Some(Beside { stage, down: true, ratio }) => {
            areas.push(Area { part: main, x: left, y: 0.0, w: wide, h: high * ratio });
            areas.push(Area { part: Part::Stage(stage), x: left, y: high * ratio, w: wide, h: high * (1.0 - ratio) });
        }
        Some(Beside { stage, down: false, ratio }) => {
            areas.push(Area { part: main, x: left, y: 0.0, w: wide * ratio, h: high });
            let x = left + wide * ratio;
            areas.push(Area { part: Part::Stage(stage), x, y: 0.0, w: wide * (1.0 - ratio), h: high });
        }
    }
    if layout.timeline {
        areas.push(Area { part: Part::Timeline, x: left, y: high, w: wide, h: low });
    }
    if layout.chat {
        areas.push(Area { part: Part::Chat, x: 1.0 - chat, y: 0.0, w: chat, h: 1.0 });
    }
    areas
}

/// The arrangement as flat blocks. With `names`, large enough to label the stages.
fn diagram(layout: &Layout, names: bool, cx: &App) -> Div {
    let settings = Settings::get(cx);
    let shown = Palette::of(cx);
    let p = match layout.scheme.as_ref().filter(|id| scheme_name(settings, id).is_some()) {
        Some(id) => theme::effective(settings, id, shown.dark),
        None => shown,
    };
    let unit = if names { 6.0 } else { 2.0 };
    let bar = |share: f32| div().h(px(unit * 0.75)).w(relative(share)).flex_none().rounded_full().bg(p.line_strong);
    let areas = plan(layout).into_iter().map(|area| {
        let block = div()
            .absolute()
            .left(relative(area.x))
            .top(relative(area.y))
            .w(relative(area.w))
            .h(relative(area.h))
            .overflow_hidden()
            .border_color(p.line_strong);
        match area.part {
            Part::Sessions => block.bg(p.raised).border_r_1().child(
                v_flex().p(px(unit)).gap(px(unit)).children([0.55, 0.85, 0.7, 0.9, 0.6].map(bar)),
            ),
            Part::Chat => block.bg(p.raised).border_l_1().child(
                v_flex()
                    .size_full()
                    .p(px(unit))
                    .gap(px(unit))
                    .children([0.9, 0.75, 0.85, 0.4].map(bar))
                    .child(div().flex_1())
                    .child(div().w_full().h(px(unit * 2.5)).rounded(px(unit * 0.5)).border_1().border_color(p.line_strong)),
            ),
            Part::Timeline => block.bg(p.raised).border_t_1().child(
                h_flex().size_full().px(px(unit)).gap(px(unit)).children(
                    [0.12, 0.2, 0.08, 0.26].map(|share| {
                        div().h(px(unit)).w(relative(share)).flex_none().rounded(px(unit * 0.3)).bg(p.line_strong)
                    }),
                ),
            ),
            Part::Stage(stage) => {
                let name = find(key(stage)).map_or("", |(_, label)| label);
                block
                    .bg(p.bg)
                    .when(area.y > 0.0, |block| block.border_t_1())
                    .when(area.y == 0.0 && layout.beside().is_some() && stage != layout.stage(), |block| block.border_l_1())
                    .child(
                        v_flex()
                            .size_full()
                            .items_center()
                            .justify_center()
                            .gap_1()
                            .text_color(p.muted)
                            .child(Icon::new(icon(stage)).size(px(if names { 22. } else { 11. })))
                            .when(names, |body| body.child(div().text_xs().child(name))),
                    )
            }
        }
    });
    div()
        .relative()
        .flex_none()
        .overflow_hidden()
        .rounded(px(if names { 8. } else { 4. }))
        .border_1()
        .border_color(p.line_strong)
        .bg(p.bg)
        .children(areas)
}

struct LayoutsView {
    state: Entity<AppState>,
    search: Entity<InputState>,
    name: Entity<InputState>,
    renaming: bool,
    /// Index into the saved layouts.
    selected: usize,
    /// The one just deleted and where it was.
    deleted: Option<(usize, Layout)>,
    note: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let state = state.clone();
    let view = cx.new(|cx| LayoutsView::new(state, window, cx));
    let search = view.read(cx).search.clone();
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(130.)).clamp(px(300.), px(450.));
        dialog
            .title("Layouts")
            // Enter saves, renames or uses a layout here. Only the last closes the window.
            .on_ok(|_, _, _| false)
            .w((size.width - px(48.)).min(px(860.)))
            .margin_top(((size.height - height - px(90.)) / 2.).max(px(12.)))
            .child(div().h(height).child(view.clone()))
    });
    // The dialog takes focus as it opens, so the field asks for it afterwards.
    window.defer(cx, move |window, cx| search.update(cx, |search, cx| search.focus(window, cx)));
}

impl LayoutsView {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a layout, or name a new one"));
        let name = cx.new(|cx| InputState::new(window, cx));
        let now = here(&state, cx);
        let split_works = own::is_on(Settings::get(cx), SPLIT);
        let selected =
            saved(Settings::get(cx)).iter().position(|layout| layout.matches(&now, split_works)).unwrap_or(0);
        let subscriptions = vec![
            cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.selected = this.rows(cx).first().copied().unwrap_or(this.selected);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.enter(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&name, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.finish_rename(window, cx);
                }
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
        ];
        Self { state, search, name, renaming: false, selected, deleted: None, note: None, _subscriptions: subscriptions }
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_owned()
    }

    /// The saved layouts that fit the search, by index.
    fn rows(&self, cx: &App) -> Vec<usize> {
        let query = self.query(cx).to_lowercase();
        let layouts = saved(Settings::get(cx));
        (0..layouts.len()).filter(|&ix| layouts[ix].name.to_lowercase().contains(&query)).collect()
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        if rows.is_empty() {
            return;
        }
        let at = rows.iter().position(|&ix| ix == self.selected).unwrap_or(0);
        self.select(rows[(at as isize + by).rem_euclid(rows.len() as isize) as usize], cx);
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = ix;
        self.renaming = false;
        cx.notify();
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rows(cx).contains(&self.selected) {
            return self.use_it(window, cx);
        }
        self.save(window, cx);
    }

    fn use_it(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.clone();
        go(&state, self.selected, cx);
        window.close_dialog(cx);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (state, name) = (self.state.clone(), self.query(cx));
        self.search.update(cx, |search, cx| search.set_value("", window, cx));
        self.selected = save(&state, &name, cx);
        self.deleted = None;
        self.note = saved(Settings::get(cx)).get(self.selected).map(|layout| format!("Saved {}.", layout.name).into());
        cx.notify();
    }

    fn edit(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Vec<Layout>, usize)) {
        let mut layouts = saved(Settings::get(cx));
        if self.selected < layouts.len() {
            edit(&mut layouts, self.selected);
            Settings::change(cx, |settings| store(settings, &layouts));
        }
        cx.notify();
    }

    fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = saved(Settings::get(cx)).get(self.selected).map(|layout| layout.name.clone()) else { return };
        self.renaming = true;
        self.name.update(cx, |input, cx| {
            input.set_value(name, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn finish_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        self.renaming = false;
        if !name.is_empty() {
            self.edit(cx, |layouts, at| {
                let others: Vec<Layout> =
                    layouts.iter().enumerate().filter(|(ix, _)| *ix != at).map(|(_, layout)| layout.clone()).collect();
                layouts[at].name = free_name(&others, &name);
            });
        }
        self.search.update(cx, |search, cx| search.focus(window, cx));
        cx.notify();
    }

    fn update_to_now(&mut self, cx: &mut Context<Self>) {
        let now = here(&self.state, cx);
        self.edit(cx, |layouts, at| {
            let old = &layouts[at];
            let scheme = old.scheme.as_ref().and(now.scheme.clone());
            layouts[at] = Layout { name: old.name.clone(), scheme, ..now };
        });
        self.deleted = None;
        self.note = Some("Updated to how the window looks now.".into());
    }

    fn shift(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(to) = self.selected.checked_add_signed(by) else { return };
        let mut moved = false;
        self.edit(cx, |layouts, at| {
            if to < layouts.len() {
                layouts.swap(at, to);
                moved = true;
            }
        });
        if moved {
            self.selected = to;
        }
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let mut gone = None;
        self.edit(cx, |layouts, at| gone = Some((at, layouts.remove(at))));
        self.note = gone.as_ref().map(|(_, layout)| format!("Deleted {}.", layout.name).into());
        self.deleted = gone;
        self.selected = self.selected.min(saved(Settings::get(cx)).len().saturating_sub(1));
    }

    fn undo_delete(&mut self, cx: &mut Context<Self>) {
        let Some((at, layout)) = self.deleted.take() else { return };
        let mut layouts = saved(Settings::get(cx));
        self.selected = at.min(layouts.len());
        layouts.insert(self.selected, layout);
        Settings::change(cx, |settings| store(settings, &layouts));
        self.note = None;
        cx.notify();
    }

    fn row(&self, ix: usize, layout: &Layout, in_use: bool, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let keys = KEYS.get(ix).and_then(|keys| Keystroke::parse(keys).ok());
        h_flex()
            .id(("layout", ix))
            .role(Role::ListItem)
            .aria_label(layout.name.clone())
            .w_full()
            .p_2()
            .gap_3()
            .rounded(px(8.))
            .cursor_pointer()
            .when(ix == self.selected, |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.lifted))
            .child(diagram(layout, false, cx).w(px(74.)).h(px(46.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_sm().child(layout.name.clone()))
                    .when(in_use, |text| text.child(div().text_xs().text_color(p.lime).child("In use"))),
            )
            .children(keys.map(Kbd::new))
            .on_click(cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                this.select(ix, cx);
                if event.click_count() == 2 {
                    this.use_it(window, cx);
                }
            }))
            .test_support()
    }

    fn detail(&self, layout: &Layout, count: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let settings = Settings::get(cx);
        let has_split = FEATURES.iter().any(|feature| feature.key == SPLIT);
        let needs_split = layout.beside().is_some() && !own::is_on(settings, SPLIT);
        let scheme = layout.scheme.as_ref().and_then(|id| scheme_name(settings, id));
        let icon = |id: &'static str, icon: IconName, tip: &'static str| {
            Button::new(id).ghost().small().icon(Icon::new(icon)).tooltip(tip)
        };
        let title = if self.renaming {
            h_flex()
                .gap_2()
                .child(div().flex_1().child(Input::new(&self.name).small()))
                .child(
                    Button::new("layout-rename-done")
                        .small()
                        .label("Rename")
                        .on_click(cx.listener(|this, _, window, cx| this.finish_rename(window, cx))),
                )
                .into_any_element()
        } else {
            h_flex()
                .gap_1()
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(layout.name.clone()))
                .child(
                    icon("layout-rename", IconName::Pencil, "Rename")
                        .on_click(cx.listener(|this, _, window, cx| this.start_rename(window, cx))),
                )
                .child(
                    icon("layout-up", IconName::ArrowUp, "Move up")
                        .disabled(self.selected == 0)
                        .on_click(cx.listener(|this, _, _, cx| this.shift(-1, cx))),
                )
                .child(
                    icon("layout-down", IconName::ArrowDown, "Move down")
                        .disabled(self.selected + 1 >= count)
                        .on_click(cx.listener(|this, _, _, cx| this.shift(1, cx))),
                )
                .child(
                    icon("layout-delete", IconName::Trash, "Delete")
                        .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                )
                .into_any_element()
        };
        v_flex()
            .gap_3()
            .child(diagram(layout, true, cx).w_full().h(px(250.)))
            .child(v_flex().gap_1().child(title).child(div().text_sm().text_color(p.muted).child(layout.describe())))
            .when(needs_split, |body| {
                body.child(
                    h_flex()
                        .gap_3()
                        .child(div().flex_1().min_w_0().text_sm().text_color(p.amber).child(
                            if has_split {
                                "This one shows two stages. Without Split view you see the first."
                            } else {
                                "This one shows two stages. This version of the app shows the first."
                            },
                        ))
                        .when(has_split, |row| {
                            row.child(Button::new("layout-split-on").small().label("Turn on Split view").on_click(
                                |_, _, cx| Settings::change(cx, |settings| own::switch(settings, SPLIT, true)),
                            ))
                        }),
                )
            })
            .child(
                Switch::new("layout-scheme")
                    .checked(layout.scheme.is_some())
                    .label(match scheme {
                        Some(name) => format!("Also switches to the {name} colours"),
                        None => "Also switches the colour scheme".to_owned(),
                    })
                    .on_click(cx.listener(|this, &on: &bool, _, cx| {
                        let scheme = Settings::get(cx).scheme.clone();
                        this.edit(cx, |layouts, at| layouts[at].scheme = on.then_some(scheme));
                    })),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("layout-use")
                            .primary()
                            .small()
                            .label("Use")
                            .on_click(cx.listener(|this, _, window, cx| this.use_it(window, cx))),
                    )
                    .child(
                        Button::new("layout-update")
                            .small()
                            .label("Update")
                            .tooltip("Make it look like the window does now")
                            .on_click(cx.listener(|this, _, _, cx| this.update_to_now(cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for LayoutsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let layouts = saved(Settings::get(cx));
        let now = here(&self.state, cx);
        let split_works = own::is_on(Settings::get(cx), SPLIT);
        let rows = self.rows(cx);
        let (count, query) = (layouts.len(), self.query(cx));
        let list: Vec<AnyElement> = rows
            .iter()
            .map(|&ix| {
                let in_use = layouts[ix].matches(&now, split_works);
                self.row(ix, &layouts[ix], in_use, p, cx).into_any_element()
            })
            .collect();
        let detail =
            layouts.get(self.selected).filter(|_| rows.contains(&self.selected)).map(|it| self.detail(it, count, p, cx));
        let missing: Vec<Layout> =
            starting().into_iter().filter(|start| layouts.iter().all(|layout| layout.name != start.name)).collect();
        let save_label = if query.is_empty() { "Save this arrangement".to_owned() } else { format!("Save as {query}") };
        h_flex()
            .size_full()
            .items_stretch()
            .gap_4()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
            .child(
                v_flex()
                    .w(px(300.))
                    .flex_none()
                    .gap_2()
                    .child(Input::new(&self.search))
                    .child(
                        v_flex()
                            .id("layout-list")
                            .flex_1()
                            .min_h_0()
                            .gap(px(2.))
                            .overflow_y_scroll()
                            .children(list)
                            .when(rows.is_empty(), |list| {
                                let text = if count == 0 { "No layouts yet." } else { "No layout has that name." };
                                list.child(div().p_2().text_sm().text_color(p.faint).child(text))
                            }),
                    )
                    .child(
                        Button::new("layout-save")
                            .small()
                            .w_full()
                            .icon(Icon::new(IconName::Plus))
                            .label(save_label)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .when(!missing.is_empty(), |side| {
                        side.child(
                            Button::new("layout-restore")
                                .ghost()
                                .small()
                                .w_full()
                                .label("Bring back the starting layouts")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let mut layouts = saved(Settings::get(cx));
                                    layouts.extend(missing.iter().cloned());
                                    Settings::change(cx, |settings| store(settings, &layouts));
                                    this.deleted = None;
                                    this.note = None;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .pl_4()
                    .border_l_1()
                    .border_color(p.line)
                    .child(
                        div().id("layout-detail").flex_1().min_h_0().overflow_y_scroll().children(detail),
                    )
                    .children(self.note.clone().map(|note| {
                        h_flex()
                            .flex_none()
                            .pt_2()
                            .gap_2()
                            .text_sm()
                            .text_color(p.muted)
                            .child(note)
                            .when(self.deleted.is_some(), |line| {
                                line.child(
                                    Button::new("layout-undo")
                                        .small()
                                        .label("Undo")
                                        .on_click(cx.listener(|this, _, _, cx| this.undo_delete(cx))),
                                )
                            })
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_split(on: bool) -> Settings {
        let mut settings = Settings::default();
        settings.extras.insert(SPLIT.into(), json!({ "on": on, "other": "map", "down": true, "ratio": 0.4, "new": 1 }));
        settings
    }

    #[test]
    fn a_saved_arrangement_comes_back_whole() {
        let mut settings = with_split(true);
        settings.show_chat = false;
        settings.density = Density::Compact;
        let kept = Layout { name: "Mine".into(), ..Layout::capture(&settings, Stage::Review) };
        for start in starting() {
            start.arrange(&mut settings);
        }
        assert!(!kept.matches(&Layout::capture(&settings, Stage::Review), true));
        kept.arrange(&mut settings);
        assert!(kept.matches(&Layout::capture(&settings, Stage::Review), true));
        assert_eq!(settings.extras[SPLIT], with_split(true).extras[SPLIT]);
    }

    #[test]
    fn a_layout_never_switches_split_view_on() {
        let mut settings = Settings::default();
        let everything = starting().into_iter().find(|layout| layout.beside().is_some()).unwrap();
        everything.arrange(&mut settings);
        assert!(!own::is_on(&settings, SPLIT));
        let mut plain = Settings::default();
        starting()[0].arrange(&mut plain);
        assert!(!plain.extras.contains_key(SPLIT));
    }

    #[test]
    fn a_layout_without_a_split_closes_it() {
        let mut settings = with_split(true);
        starting()[0].arrange(&mut settings);
        assert!(own::is_on(&settings, SPLIT));
        assert_eq!(Layout::capture(&settings, Stage::Grove).beside(), None);
    }

    #[test]
    fn one_damaged_layout_does_not_cost_the_others() {
        let mut settings = Settings::default();
        assert_eq!(saved(&settings), starting());
        let items = json!([{ "name": "A" }, { "name": "B", "chat": "yes" }, 7, { "stage": "map" }, { "name": "C", "stage": "gone" }]);
        settings.extras.insert(KEY.into(), json!({ "on": true, "items": items }));
        let layouts = saved(&settings);
        assert_eq!(layouts.iter().map(|layout| layout.name.as_str()).collect::<Vec<_>>(), ["A", "C"]);
        assert_eq!(layouts[1].stage(), Stage::Grove);
        store(&mut settings, &[]);
        assert!(saved(&settings).is_empty() && own::is_on(&settings, KEY));
    }

    #[test]
    fn diagrams_fill_the_window_without_gaps() {
        for layout in starting() {
            let area: f32 = plan(&layout).iter().map(|area| area.w * area.h).sum();
            assert!((area - 1.0).abs() < 1e-4, "{}", layout.name);
        }
        let pair = &starting()[2];
        assert_eq!(plan(pair).iter().filter(|area| matches!(area.part, Part::Stage(_))).count(), 2);
    }

    #[test]
    fn names_stay_unique_and_short() {
        let layouts = starting();
        assert_eq!(free_name(&layouts, " watch "), "watch 2");
        assert_eq!(free_name(&layouts, ""), "My layout");
        assert_eq!(free_name(&[], &"x".repeat(99)).len(), NAME_LENGTH);
    }

    #[test]
    fn describes_an_arrangement_in_words() {
        assert_eq!(starting()[2].describe(), "Review above Terminal, with chat");
        assert_eq!(starting()[3].describe(), "Grove beside Review, with sessions, chat and time bar");
        assert_eq!(starting()[1].describe(), "Review, with nothing else");
    }
}
