//! Names and colours for agents and projects, shown wherever a view asks for a badge.

use std::collections::BTreeMap;

use banyan_client::Id;
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, Hsla, Role, SharedString, Stateful, Subscription, Window, div, px,
};
use serde::{Deserialize, Serialize};

use super::{Command, Feature};
use crate::settings::Settings;
use crate::state::{AppState, Stage};
use crate::theme::Palette;

const KEY: &str = "people";

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Names and colours",
    line: "Give agents and projects your own name, a badge and a colour, so you can tell them apart at a glance.",
    commands: &[
        Command { id: "people.open", label: "Name and colour the agents", run: open },
        Command { id: "people.key", label: "Show or hide who is who", run: |_, _, cx| flip_legend(cx) },
    ],
    open: Some(open),
    overlay: Some(legend),
    ..Feature::EMPTY
};

/// Roles to choose from. Red is left out: it always means that something failed.
const COLOURS: &[(&str, &str)] = &[
    ("leaf", "Green"),
    ("lime", "Active colour"),
    ("sky", "Blue"),
    ("violet", "Violet"),
    ("amber", "Amber"),
    ("bark", "Brown"),
    ("muted", "Grey"),
    ("text", "Text"),
];
/// Handed out by name until the user picks one. Amber waits for a person to choose it, because it
/// also means that an agent needs an answer.
const AUTOMATIC: &[&str] = &["leaf", "sky", "violet", "bark", "lime", "muted"];

const ICONS: &[&str] = &[
    "bot",
    "hammer",
    "wrench",
    "search",
    "telescope",
    "microscope",
    "compass",
    "map",
    "brain",
    "lightbulb",
    "pencil",
    "palette",
    "ruler",
    "scissors",
    "book-open",
    "scroll",
    "shield",
    "lock",
    "bug",
    "flask-conical",
    "rocket",
    "package",
    "database",
    "server",
    "terminal",
    "globe",
    "git-branch",
    "code",
    "eye",
    "flag",
    "star",
    "heart",
    "zap",
    "leaf",
    "sprout",
    "mountain",
    "sun",
    "moon",
    "anchor",
    "bird",
    "cat",
    "dog",
    "fish",
    "crown",
    "puzzle",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    /// By agent name. A `*` stands for anything, so `test-*` covers a whole crew.
    agents: BTreeMap<String, Person>,
    /// By project folder.
    projects: BTreeMap<String, Person>,
    legend: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { agents: BTreeMap::new(), projects: BTreeMap::new(), legend: true }
    }
}

/// What the user chose. An empty part is worked out from the name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Person {
    name: String,
    letters: String,
    icon: String,
    color: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Agent,
    Project,
}

impl Options {
    fn of(&self, kind: Kind) -> &BTreeMap<String, Person> {
        match kind {
            Kind::Agent => &self.agents,
            Kind::Project => &self.projects,
        }
    }

    /// Edits one entry, and forgets it when nothing is left of it.
    fn edit(&mut self, kind: Kind, key: &str, edit: impl FnOnce(&mut Person)) {
        let list = match kind {
            Kind::Agent => &mut self.agents,
            Kind::Project => &mut self.projects,
        };
        let mut person = list.get(key).cloned().unwrap_or_default();
        edit(&mut person);
        // A rule with a star stays: nothing else would list it.
        if person == Person::default() && !key.contains('*') {
            list.remove(key);
            return;
        }
        list.insert(key.to_owned(), person);
    }
}

/// How an agent or project is shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub name: String,
    pub letters: String,
    /// Path of a bundled icon, shown instead of the letters.
    pub icon: Option<String>,
    role: &'static str,
}

impl Shown {
    pub fn color(&self, p: Palette) -> Hsla {
        p.get(self.role).unwrap_or(p.muted)
    }
}

/// The user's choice for a name: its own entry first, then the rule with the most letters.
fn find<'a>(list: &'a BTreeMap<String, Person>, name: &str) -> Option<&'a Person> {
    let fits = |rule: &str| rule.contains('*') && matches(&rule.to_lowercase(), &name.to_lowercase());
    list.get(name).or_else(|| list.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, one)| one)).or_else(
        || {
            let rules = list.iter().filter(|(rule, _)| fits(rule));
            rules.max_by_key(|(rule, _)| rule.chars().filter(|c| *c != '*').count()).map(|(_, one)| one)
        },
    )
}

/// `*` stands for any run of letters, also none.
fn matches(rule: &str, name: &str) -> bool {
    let mut parts = rule.split('*');
    let Some(mut rest) = parts.next().and_then(|first| name.strip_prefix(first)) else { return false };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else { return rest.is_empty() };
    for part in parts {
        let Some(at) = rest.find(part) else { return false };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

fn shown(list: &BTreeMap<String, Person>, key: &str, label: &str) -> Shown {
    let person = find(list, key).cloned().unwrap_or_default();
    let name = if person.name.trim().is_empty() { label.to_owned() } else { person.name.trim().to_owned() };
    let letters = if person.letters.trim().is_empty() { initials(&name) } else { person.letters.trim().to_owned() };
    let icon = ICONS.iter().find(|icon| **icon == person.icon).map(|icon| format!("icons/{icon}.svg"));
    let chosen = COLOURS.iter().find(|(role, _)| *role == person.color).map(|(role, _)| *role);
    Shown { letters, icon, role: chosen.unwrap_or_else(|| automatic(key)), name }
}

/// Two letters that stand for a name: one from each of two words, or the first two of one.
fn initials(name: &str) -> String {
    let mut words = name.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
    let (Some(first), second) = (words.next(), words.next()) else { return "?".into() };
    let letters: String = match second {
        Some(second) => first.chars().take(1).chain(second.chars().take(1)).collect(),
        None => first.chars().take(2).collect(),
    };
    letters.to_uppercase().chars().take(2).collect()
}

/// Always the same colour for the same name, on every computer.
fn automatic(key: &str) -> &'static str {
    let hash = key
        .to_lowercase()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    AUTOMATIC[((hash ^ (hash >> 32)) % AUTOMATIC.len() as u64) as usize]
}

fn options(cx: &App) -> Options {
    super::options(Settings::get(cx), KEY)
}

fn change(cx: &mut App, edit: impl FnOnce(&mut Options)) {
    Settings::change(cx, |s| {
        let mut options: Options = super::options(s, KEY);
        edit(&mut options);
        super::set_options(s, KEY, &options);
    });
}

fn flip_legend(cx: &mut App) {
    change(cx, |options| options.legend = !options.legend);
}

/// How to show an agent, or nothing while the feature is off.
pub fn agent(agent: &str, cx: &App) -> Option<Shown> {
    super::is_on(Settings::get(cx), KEY).then(|| shown(&options(cx).agents, agent, agent))
}

/// How to show the project of a folder, or nothing while the feature is off.
pub fn project(folder: &str, label: &str, cx: &App) -> Option<Shown> {
    super::is_on(Settings::get(cx), KEY).then(|| shown(&options(cx).projects, folder, label))
}

/// The agent's badge for a row or a label: `.children(own::people::badge(name, cx))`.
pub fn badge(name: &str, cx: &App) -> Option<AnyElement> {
    Some(mark(&agent(name, cx)?, 16., Palette::of(cx)).into_any_element())
}

/// The user's colour for an agent, for a stripe or a dot.
#[allow(dead_code)]
pub fn color_for(name: &str, cx: &App) -> Option<Hsla> {
    Some(agent(name, cx)?.color(Palette::of(cx)))
}

fn mark(shown: &Shown, size: f32, p: Palette) -> Div {
    let color = shown.color(p);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(size))
        .min_w(px(size))
        .px(px(size * 0.14))
        .rounded(px(size * 0.28))
        .border_1()
        .border_color(color)
        .bg(p.bg)
        .text_color(color)
        .map(|mark| match &shown.icon {
            Some(icon) => mark.child(Icon::empty().path(icon.clone()).size(px(size * 0.66)).text_color(color)),
            None => {
                mark.text_size(px(size * 0.56)).line_height(px(size * 0.7)).font_semibold().child(shown.letters.clone())
            }
        })
}

/// One line of the key over the grove: an agent name and the sessions it runs in the open tree.
struct Entry {
    agent: String,
    sessions: Vec<Id>,
    working: usize,
}

fn crew(state: &AppState) -> Vec<Entry> {
    let mut crew: Vec<Entry> = Vec::new();
    for id in state.family() {
        let Some(session) = state.store.session(&id) else { continue };
        let Some(agent) = session.info.agent.clone().filter(|agent| !agent.is_empty()) else { continue };
        let working = usize::from(session.run.is_live());
        match crew.iter_mut().find(|entry| entry.agent == agent) {
            Some(entry) => {
                entry.sessions.push(id);
                entry.working += working;
            }
            None => crew.push(Entry { agent, sessions: vec![id], working }),
        }
    }
    crew
}

/// The session to pick out next when a line is clicked again and again, or none after the last.
fn after(sessions: &[Id], focus: Option<&Id>) -> Option<Id> {
    let at = focus.and_then(|focus| sessions.iter().position(|id| id == focus));
    sessions.get(at.map_or(0, |at| at + 1)).cloned()
}

fn legend(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    const MOST: usize = 8;
    let options = options(cx);
    let shared = state.read(cx);
    if !options.legend || shared.stage != Stage::Grove {
        return None;
    }
    let settings = Settings::get(cx);
    // Labels need the room more than the key does.
    if window.viewport_size().height < px(620.) || window.viewport_size().width < px(1000.) {
        return None;
    }
    let crew = crew(shared);
    if crew.is_empty() {
        return None;
    }
    let p = Palette::of(cx);
    let root = shared.active.as_ref().and_then(|id| shared.store.session(id));
    let project = root.and_then(|root| shared.store.projects.iter().find(|one| one.id == root.info.project));
    let title = project.map(|one| {
        let shown = shown(&options.projects, &one.canonical, one.label());
        h_flex()
            .h(px(24.))
            .px_1()
            .gap_2()
            .child(mark(&shown, 16., p))
            .child(div().min_w_0().truncate().text_xs().text_color(p.muted).child(shown.name))
    });
    let focus = shared.focus.clone();
    let more = crew.len().saturating_sub(MOST);
    let rows = crew.into_iter().take(MOST).map(|entry| {
        let shown = shown(&options.agents, &entry.agent, &entry.agent);
        let selected = focus.as_ref().is_some_and(|focus| entry.sessions.contains(focus));
        let count = entry.sessions.len();
        let said = match (entry.working, count) {
            (0, 1) => String::new(),
            (0, count) => format!("{count}"),
            (working, count) if working == count => format!("{working} working"),
            (working, count) => format!("{working} of {count} working"),
        };
        let state = state.clone();
        h_flex()
            .id(SharedString::from(format!("who-{}", entry.agent)))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Pick out {}", shown.name)))
            .h(px(26.))
            .px_1()
            .gap_2()
            .rounded(px(6.))
            .cursor_pointer()
            .when(selected, |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.lifted))
            .child(mark(&shown, 16., p))
            .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).child(shown.name))
            .child(div().flex_none().text_xs().text_color(if entry.working > 0 { p.lime } else { p.faint }).child(said))
            .on_click(move |_, _, cx| {
                state.update(cx, |state, cx| {
                    let next = after(&entry.sessions, state.focus.as_ref());
                    state.focus_on(next, cx);
                })
            })
    });
    let left = if settings.show_sessions { 250. } else { 0. };
    let bottom = if settings.show_timeline { 116. } else { 0. };
    Some(
        v_flex()
            .id("who-is-who")
            .absolute()
            .left(px(left + 12.))
            .bottom(px(bottom + 12.))
            .w(px(210.))
            .p_1()
            .rounded(px(8.))
            .border_1()
            .border_color(p.line)
            .bg(p.raised)
            .occlude()
            .children(title)
            .children(rows)
            .when(more > 0, |list| {
                list.child(div().px_1().text_xs().text_color(p.faint).child(format!("and {more} more")))
            })
            .into_any_element(),
    )
}

pub fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let state = state.clone();
    let view = cx.new(|cx| People::new(state, window, cx));
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(150.)).clamp(px(300.), px(560.));
        dialog
            .title("Names and colours")
            .w((size.width - px(48.)).min(px(820.)))
            .margin_top(((size.height - height - px(90.)) / 2.).max(px(12.)))
            .child(div().h(height).child(view.clone()))
    });
}

struct People {
    state: Entity<AppState>,
    kind: Kind,
    /// Key of the agent or project being edited.
    chosen: Option<String>,
    name: Entity<InputState>,
    letters: Entity<InputState>,
    rule: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

/// Something to choose in the list: its key and the name it has without the user's.
struct Known {
    key: String,
    label: String,
}

impl People {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let letters = cx.new(|cx| InputState::new(window, cx));
        let rule = cx.new(|cx| InputState::new(window, cx).placeholder("Agent name or test-*"));
        let subscriptions = vec![
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            cx.subscribe(&name, |this, input, event: &InputEvent, cx| {
                let InputEvent::Change = event else { return };
                let typed = input.read(cx).value().chars().take(40).collect();
                this.edit(cx, |person| person.name = typed);
            }),
            cx.subscribe(&letters, |this, input, event: &InputEvent, cx| {
                let InputEvent::Change = event else { return };
                let typed: String = input.read(cx).value().trim().chars().take(2).collect();
                this.edit(cx, |person| {
                    // Letters typed by hand are wanted more than the icon chosen before.
                    if !typed.is_empty() {
                        person.icon.clear();
                    }
                    person.letters = typed;
                });
            }),
            cx.subscribe_in(&rule, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.add_rule(window, cx);
                }
            }),
        ];
        let mut this =
            Self { state, kind: Kind::Agent, chosen: None, name, letters, rule, _subscriptions: subscriptions };
        this.turn(Kind::Agent, window, cx);
        this
    }

    fn edit(&self, cx: &mut App, edit: impl FnOnce(&mut Person)) {
        let (Some(key), kind) = (self.chosen.clone(), self.kind) else { return };
        change(cx, |options| options.edit(kind, &key, edit));
    }

    fn known(&self, kind: Kind, cx: &App) -> Vec<Known> {
        let state = self.state.read(cx);
        let mut known: Vec<Known> = match kind {
            Kind::Agent => {
                let listed = state.store.agents.iter().filter(|agent| !agent.hidden).map(|agent| agent.id.clone());
                let open = crew(state).into_iter().map(|entry| entry.agent);
                open.chain(listed).map(|key| Known { label: key.clone(), key }).collect()
            }
            Kind::Project => state
                .store
                .projects
                .iter()
                .map(|project| Known { key: project.canonical.clone(), label: project.label().to_owned() })
                .collect(),
        };
        let saved = options(cx);
        known.extend(saved.of(kind).keys().map(|key| {
            let label = if kind == Kind::Agent { key } else { key.rsplit(['/', '\\']).next().unwrap_or(key) };
            Known { key: key.clone(), label: label.to_owned() }
        }));
        let mut seen = Vec::new();
        known.retain(|one| {
            let fresh = !seen.contains(&one.key);
            seen.push(one.key.clone());
            fresh
        });
        known
    }

    fn turn(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.kind = kind;
        let first = self.known(kind, cx).into_iter().next().map(|one| one.key);
        self.choose(first, window, cx);
    }

    fn choose(&mut self, key: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        // The fields are filled while nothing is chosen, so that filling them edits nobody.
        self.chosen = None;
        let person = key.as_ref().and_then(|key| options(cx).of(self.kind).get(key).cloned()).unwrap_or_default();
        self.name.update(cx, |input, cx| input.set_value(person.name, window, cx));
        self.letters.update(cx, |input, cx| input.set_value(person.letters, window, cx));
        self.chosen = key;
        cx.notify();
    }

    fn add_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed: String = self.rule.read(cx).value().trim().chars().take(60).collect();
        if typed.is_empty() {
            return;
        }
        let automatic = automatic(&typed);
        change(cx, |options| {
            options.edit(Kind::Agent, &typed, |person| {
                if person.color.is_empty() {
                    person.color = automatic.into();
                }
            });
        });
        self.rule.update(cx, |input, cx| input.set_value("", window, cx));
        self.choose(Some(typed), window, cx);
    }

    fn list(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let options = options(cx);
        let tabs = [(Kind::Agent, "Agents"), (Kind::Project, "Projects")].map(|(kind, label)| {
            let button = Button::new(label)
                .small()
                .label(label)
                .selected(self.kind == kind)
                .on_click(cx.listener(move |this, _, window, cx| this.turn(kind, window, cx)));
            if self.kind == kind { button } else { gpui_kit::component::button::ButtonVariants::ghost(button) }
        });
        let known = self.known(self.kind, cx);
        let empty = known.is_empty();
        let rows = known.into_iter().enumerate().map(|(ix, one)| {
            let shown = shown(options.of(self.kind), &one.key, &one.label);
            let selected = self.chosen.as_ref() == Some(&one.key);
            let renamed = shown.name != one.label;
            let key = one.key.clone();
            h_flex()
                .id(("person", ix))
                .role(Role::Button)
                .aria_label(shown.name.clone())
                .tab_index(0)
                .h(px(34.))
                .flex_none()
                .px_2()
                .gap_2()
                .rounded(px(7.))
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .focus_visible(|row| row.border_color(p.lime))
                .cursor_pointer()
                .when(selected, |row| row.bg(p.lifted))
                .hover(|row| row.bg(p.lifted))
                .child(mark(&shown, 20., p))
                .child(div().min_w_0().truncate().text_sm().child(shown.name))
                .when(renamed, |row| {
                    row.child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.faint).child(one.label))
                })
                .on_click(cx.listener(move |this, _, window, cx| this.choose(Some(key.clone()), window, cx)))
        });
        v_flex()
            .w(px(260.))
            .flex_none()
            .h_full()
            .gap_2()
            .pr_3()
            .border_r_1()
            .border_color(p.line)
            .child(h_flex().gap_1().children(tabs))
            .child(
                v_flex().id("people-list").flex_1().min_h_0().overflow_y_scroll().gap(px(2.)).children(rows).when(
                    empty,
                    |list| {
                        list.child(div().text_sm().text_color(p.muted).child("Nothing here yet. Open a session first."))
                    },
                ),
            )
            .when(self.kind == Kind::Agent, |list| {
                list.child(
                    h_flex().gap_2().child(div().flex_1().min_w_0().child(Input::new(&self.rule).small())).child(
                        Button::new("add-rule")
                            .small()
                            .label("Add")
                            .tooltip("Add an agent by name. A star stands for anything.")
                            .on_click(cx.listener(|this, _, window, cx| this.add_rule(window, cx))),
                    ),
                )
            })
    }

    fn editor(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let key = self.chosen.clone()?;
        let options = options(cx);
        let person = options.of(self.kind).get(&key).cloned().unwrap_or_default();
        let label = self.known(self.kind, cx).into_iter().find(|one| one.key == key).map(|one| one.label)?;
        let shown = shown(options.of(self.kind), &key, &label);
        let heading = |text: &'static str| div().pt_1().text_sm().font_medium().child(text);
        let colours = COLOURS.iter().map(|&(role, name)| {
            let color = p.get(role).unwrap_or(p.text);
            let active = person.color == role;
            div()
                .id(role)
                .role(Role::Button)
                .aria_label(name)
                .tab_index(0)
                .size(px(26.))
                .p(px(3.))
                .rounded_full()
                .border_1()
                .border_color(if active { p.text } else { p.line })
                .cursor_pointer()
                .hover(|dot| dot.border_color(p.line_strong))
                .focus_visible(|dot| dot.border_color(p.lime))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(name).build(window, cx))
                .child(div().size_full().rounded_full().bg(color))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // Clicking the chosen one again goes back to the automatic colour.
                    this.edit(cx, |person| person.color = if active { String::new() } else { role.into() });
                }))
        });
        let icons = ICONS.iter().map(|&icon| {
            let active = person.icon == icon;
            let name: SharedString = icon.replace('-', " ").into();
            div()
                .id(icon)
                .role(Role::Button)
                .aria_label(name)
                .tab_index(0)
                .size(px(30.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.))
                .border_1()
                .border_color(if active { p.text } else { gpui_kit::transparent_black() })
                .cursor_pointer()
                .hover(|cell| cell.bg(p.lifted))
                .focus_visible(|cell| cell.border_color(p.lime))
                .child(Icon::empty().path(format!("icons/{icon}.svg")).size(px(16.)).text_color(if active {
                    shown.color(p)
                } else {
                    p.muted
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit(cx, |person| person.icon = if active { String::new() } else { icon.into() });
                }))
        });
        let own = options.of(self.kind).contains_key(&key);
        let subtitle = if key.contains('*') { format!("Every agent that fits {key}") } else { key.clone() };
        Some(
            v_flex()
                .id("person-editor")
                .flex_1()
                .min_w_0()
                .min_h_0()
                .h_full()
                .overflow_y_scroll()
                .gap_2()
                .child(
                    h_flex()
                        .gap_3()
                        .child(mark(&shown, 36., p))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().font_medium().child(shown.name.clone()))
                                .child(div().truncate().text_xs().text_color(p.muted).child(subtitle)),
                        )
                        .child(Button::new("reset-person").small().label("Reset").disabled(!own).on_click(
                            cx.listener(move |this, _, window, cx| {
                                let (Some(key), kind) = (this.chosen.clone(), this.kind) else { return };
                                change(cx, |options| {
                                    match kind {
                                        Kind::Agent => options.agents.remove(&key),
                                        Kind::Project => options.projects.remove(&key),
                                    };
                                });
                                let next = Some(key).filter(|key| !key.contains('*'));
                                this.choose(next, window, cx);
                            }),
                        )),
                )
                .child(
                    h_flex()
                        .gap_3()
                        .items_start()
                        .child(
                            v_flex()
                                .gap_1()
                                .child(heading("Name"))
                                .child(div().w(px(230.)).child(Input::new(&self.name).small().aria_label("Name"))),
                        )
                        .child(v_flex().gap_1().child(heading("Letters")).child(
                            div().w(px(80.)).child(Input::new(&self.letters).small().aria_label("Badge letters")),
                        )),
                )
                .child(heading("Colour"))
                .child(h_flex().gap_2().flex_wrap().children(colours))
                .child(
                    div()
                        .text_xs()
                        .text_color(p.muted)
                        .child("Colours follow your scheme. Click the chosen one again to let the app pick."),
                )
                .child(heading("Icon instead of letters"))
                .child(h_flex().flex_wrap().gap(px(2.)).children(icons)),
        )
    }
}

impl Render for People {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let legend = options(cx).legend;
        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap_4()
                    .child(self.list(p, cx))
                    .children(self.editor(p, cx)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .pt_3()
                    .gap_3()
                    .border_t_1()
                    .border_color(p.line)
                    .child(
                        Switch::new("people-legend")
                            .checked(legend)
                            .accessibility_label("Show who is who over the grove")
                            .on_click(|_, _, cx| flip_legend(cx)),
                    )
                    .child(div().text_sm().child("Show who is who over the grove"))
                    .child(div().text_sm().text_color(p.muted).child("Click a line there to pick that agent out.")),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn people(list: &[(&str, &str)]) -> BTreeMap<String, Person> {
        list.iter().map(|(key, name)| ((*key).into(), Person { name: (*name).into(), ..Person::default() })).collect()
    }

    #[test]
    fn letters_come_from_any_name() {
        for (name, letters) in [
            ("coder", "CO"),
            ("code-reviewer", "CR"),
            ("Ada Lovelace Byron", "AL"),
            ("x", "X"),
            ("", "?"),
            ("--", "?"),
            ("शोध कर्ता", "शक"),
            ("ßtraße", "SS"),
            ("  scout_two", "ST"),
        ] {
            assert_eq!(initials(name), letters, "{name}");
        }
    }

    #[test]
    fn the_closest_rule_wins() {
        let list = people(&[("coder", "Kai"), ("code*", "Coders"), ("*", "Anyone"), ("test-*-fast", "Quick")]);
        let named = |name: &str| find(&list, name).map(|one| one.name.as_str());
        assert_eq!(named("coder"), Some("Kai"));
        assert_eq!(named("Coder"), Some("Kai"));
        assert_eq!(named("code-two"), Some("Coders"));
        assert_eq!(named("test-ui-fast"), Some("Quick"));
        assert_eq!(named("test-ui"), Some("Anyone"));
        assert!(find(&people(&[("coder", "Kai")]), "scout").is_none());
    }

    #[test]
    fn stars_match_like_file_names() {
        for (rule, name) in [("*", ""), ("a*", "a"), ("*b", "ab"), ("a*c", "abc"), ("a*b*c", "aXbYc"), ("**", "x")] {
            assert!(matches(rule, name), "{rule} {name}");
        }
        for (rule, name) in [("a*", "ba"), ("*b", "bc"), ("a*a", "a"), ("a*b*c", "acb"), ("ab", "abc")] {
            assert!(!matches(rule, name), "{rule} {name}");
        }
    }

    #[test]
    fn without_a_choice_a_name_keeps_one_colour() {
        let none = BTreeMap::new();
        assert_eq!(shown(&none, "coder", "coder"), shown(&none, "coder", "coder"));
        assert_eq!(automatic("Coder"), automatic("coder"));
        let used: std::collections::HashSet<_> = [
            "coder",
            "scout",
            "reviewer",
            "writer",
            "planner",
            "tester",
            "general",
            "explore",
            "build",
            "orchestrator",
        ]
        .map(automatic)
        .into_iter()
        .collect();
        assert!(used.len() >= 4, "{used:?}");
    }

    #[test]
    fn unknown_icons_and_colours_fall_back() {
        let mut list = people(&[("coder", "  ")]);
        let person = list.get_mut("coder").unwrap();
        (person.icon, person.color, person.letters) = ("../../x".into(), "#ff0000".into(), " K ".into());
        let shown = shown(&list, "coder", "coder");
        assert_eq!((shown.name.as_str(), shown.letters.as_str(), &shown.icon), ("coder", "K", &None));
        assert_eq!(shown.role, automatic("coder"));
    }

    #[test]
    fn an_entry_without_choices_is_forgotten() {
        let mut options = Options::default();
        options.edit(Kind::Agent, "coder", |person| person.name = "Kai".into());
        assert_eq!(options.agents.len(), 1);
        options.edit(Kind::Agent, "coder", |person| person.name.clear());
        assert!(options.agents.is_empty());
        options.edit(Kind::Agent, "test-*", |_| {});
        assert_eq!(options.agents.len(), 1);
    }

    #[test]
    fn every_colour_is_a_role_that_reads_on_its_badge() {
        for scheme in crate::theme::SCHEMES {
            for dark in [true, false] {
                let p = scheme.palette(dark);
                for (role, _) in COLOURS {
                    let color = p.get(role).unwrap();
                    assert!(crate::theme::contrast(color, p.bg) >= 4.5, "{} {role} dark={dark}", scheme.id);
                }
            }
        }
        assert!(AUTOMATIC.iter().all(|role| COLOURS.iter().any(|(known, _)| known == role)));
    }

    #[test]
    fn clicking_on_goes_through_the_sessions_and_then_lets_go() {
        let ids: Vec<Id> = ["a", "b"].map(Id::from).to_vec();
        assert_eq!(after(&ids, None), Some("a".into()));
        assert_eq!(after(&ids, Some(&"a".into())), Some("b".into()));
        assert_eq!(after(&ids, Some(&"b".into())), None);
        assert_eq!(after(&ids, Some(&"other".into())), Some("a".into()));
    }
}
