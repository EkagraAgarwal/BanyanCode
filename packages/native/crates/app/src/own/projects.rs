//! Settings a project folder has of its own, on top of the usual ones. They live in the user's own
//! settings file, never in the project.
//!
//! Every view reads the [`Settings`] global, so inside a project the global holds the project's
//! values. The usual values wait in `_usual` and go back when the project is left, when the feature
//! is turned off, and always before the file is written.

use std::collections::BTreeMap;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, FontWeight, SharedString, Subscription, Window, div, px};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::controls::{self, Controls};
use super::knobs::{self, KNOBS, Knob};
use super::{Command, Feature};
use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::Palette;

pub const FEATURE: Feature = Feature {
    key: "projects",
    name: "Project settings",
    line: "Give a project its own colours, text size and layout.",
    commands: &[
        Command { id: "projects.open", label: "Settings for this project", run: open },
        Command { id: "projects.only", label: "Keep changes only for this project, on or off", run: flip },
    ],
    open: Some(open),
    start: Some(start),
    ..Feature::EMPTY
};

/// What may differ per project. The rest is about the person or the whole app: the list of recent
/// folders, saved schemes, how the sessions list is grouped, and the optional features.
const PER_PROJECT: &[&str] = &[
    "appearance",
    "scheme",
    "dark_colors",
    "light_colors",
    "window.backdrop",
    "window.translucency",
    "window.see_stage",
    "window.see_chat",
    "window.see_sidebars",
    "font_size",
    "code_font_size",
    "font",
    "code_font",
    "radius",
    "density",
    "effects.motion",
    "effects.three_d",
    "effects.scenery",
    "expand_reasoning",
    "notifications",
    "show_sessions",
    "show_chat",
    "show_timeline",
];

type Values = BTreeMap<String, Value>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Project {
    /// Changes made while in the project stay in it.
    only_here: bool,
    values: Values,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Projects {
    folders: BTreeMap<String, Project>,
    /// The project whose values show now. Never written to the file.
    #[serde(rename = "_folder", skip_serializing_if = "Option::is_none")]
    folder: Option<String>,
    /// The usual values while a project shows. Never written to the file.
    #[serde(rename = "_usual", skip_serializing_if = "BTreeMap::is_empty")]
    usual: Values,
}

fn read(settings: &Settings) -> Projects {
    super::options(settings, FEATURE.key)
}

fn write(settings: &mut Settings, projects: &Projects) {
    super::set_options(settings, FEATURE.key, projects);
}

fn values(settings: &Settings) -> Values {
    let tree = knobs::tree(settings);
    PER_PROJECT.iter().filter_map(|path| Some(((*path).to_owned(), knobs::at(&tree, path)?.clone()))).collect()
}

/// Two folders are the same whatever slash ends them.
fn key(directory: &str) -> &str {
    let short = directory.trim_end_matches(['/', '\\']);
    if short.is_empty() { directory } else { short }
}

/// Gives each value changed since the last look its place: the project when it keeps its own
/// changes, the usual settings when not. A usual change to something the project had its own value
/// for drops that value, so what the user just chose is always what they see.
fn absorb(settings: &Settings, projects: &mut Projects) {
    let Some(folder) = &projects.folder else { return };
    let mut project = projects.folders.remove(folder).unwrap_or_default();
    for (path, now) in values(settings) {
        let usual = projects.usual.get(&path).cloned().unwrap_or(Value::Null);
        if *project.values.get(&path).unwrap_or(&usual) == now {
            continue;
        }
        project.values.remove(&path);
        if !project.only_here {
            projects.usual.insert(path, now);
        } else if usual != now {
            project.values.insert(path, now);
        }
    }
    if project != Project::default() {
        projects.folders.insert(folder.clone(), project);
    }
}

/// Puts the usual values back.
fn leave(settings: &mut Settings, projects: &mut Projects) {
    if projects.folder.take().is_none() {
        return;
    }
    for (path, value) in std::mem::take(&mut projects.usual) {
        if PER_PROJECT.contains(&path.as_str()) {
            knobs::put(settings, &path, value);
        }
    }
}

fn enter(settings: &mut Settings, projects: &mut Projects, folder: &str) {
    projects.usual = values(settings);
    projects.folder = Some(folder.to_owned());
    let Some(project) = projects.folders.get_mut(folder) else { return };
    // A value that no longer fits, or that may not differ, is dropped.
    project.values.retain(|path, value| {
        PER_PROJECT.contains(&path.as_str()) && knobs::put(settings, path, value.clone())
    });
    // Read back, because the app may store a number a little differently than the file has it.
    let now = values(settings);
    for (path, value) in &mut project.values {
        if let Some(now) = now.get(path) {
            *value = now.clone();
        }
    }
}

/// Brings the settings in line with the project that is open. Doing it twice changes nothing.
fn settle(settings: &mut Settings, directory: &str) {
    let on = super::is_on(settings, FEATURE.key);
    let mut projects = read(settings);
    if !on && projects.folder.is_none() {
        return;
    }
    absorb(settings, &mut projects);
    let folder = Some(key(directory)).filter(|folder| on && !folder.is_empty());
    if projects.folder.as_deref() != folder {
        leave(settings, &mut projects);
        if let Some(folder) = folder {
            enter(settings, &mut projects, folder);
        }
    }
    write(settings, &projects);
}

/// The settings as they belong in the file: the usual values, and each project's own beside them.
pub fn for_file(settings: &Settings) -> Settings {
    let mut projects = read(settings);
    if projects.folder.is_none() {
        return settings.clone();
    }
    let mut stored = settings.clone();
    absorb(settings, &mut projects);
    leave(&mut stored, &mut projects);
    write(&mut stored, &projects);
    stored
}

/// Lets the usual value show again.
fn forget(settings: &mut Settings, path: &str) {
    let mut projects = read(settings);
    absorb(settings, &mut projects);
    let Some(folder) = projects.folder.clone() else { return };
    let Some(project) = projects.folders.get_mut(&folder) else { return };
    if project.values.remove(path).is_none() {
        return;
    }
    if *project == Project::default() {
        projects.folders.remove(&folder);
    }
    if let Some(usual) = projects.usual.get(path) {
        knobs::put(settings, path, usual.clone());
    }
    write(settings, &projects);
}

fn forget_folder(settings: &mut Settings, folder: &str) {
    let mut projects = read(settings);
    absorb(settings, &mut projects);
    let here = projects.folder.as_deref() == Some(folder);
    if here {
        leave(settings, &mut projects);
    }
    projects.folders.remove(folder);
    if here {
        enter(settings, &mut projects, folder);
    }
    write(settings, &projects);
}

fn keep_here(settings: &mut Settings, on: bool) {
    let mut projects = read(settings);
    absorb(settings, &mut projects);
    let Some(folder) = projects.folder.clone() else { return };
    let project = projects.folders.entry(folder.clone()).or_default();
    project.only_here = on;
    if *project == Project::default() {
        projects.folders.remove(&folder);
    }
    write(settings, &projects);
}

fn start(state: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    follow(state, cx);
    cx.observe(state, |state, cx| {
        let shown = Settings::get(cx).extras.get(FEATURE.key).and_then(|options| options.get("_folder"));
        // The state changes many times a second while an agent works. The folder rarely does.
        if shown.and_then(Value::as_str) != Some(key(&state.read(cx).directory)) {
            follow(&state, cx);
        }
    })
    .detach();
    let state = state.downgrade();
    cx.observe_global::<Settings>(move |cx| {
        if let Some(state) = state.upgrade() {
            follow(&state, cx);
        }
    })
    .detach();
}

fn follow(state: &Entity<AppState>, cx: &mut App) {
    let settings = Settings::get(cx);
    let Some(options) = settings.extras.get(FEATURE.key) else { return };
    if !super::is_on(settings, FEATURE.key) && options.get("_folder").is_none() {
        return;
    }
    let directory = state.read(cx).directory.clone();
    let mut next = settings.clone();
    settle(&mut next, &directory);
    if next != *settings {
        Settings::change(cx, |settings| *settings = next);
    }
}

fn flip(_: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    Settings::change(cx, |settings| {
        let projects = read(settings);
        let on = projects.folder.as_ref().and_then(|folder| projects.folders.get(folder)).is_some_and(|p| p.only_here);
        keep_here(settings, !on);
    });
}

fn open(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ProjectSettings {
        controls: Controls::new(window, cx),
        _subscription: cx.observe_global_in::<Settings>(window, |this: &mut ProjectSettings, window, cx| {
            this.controls.sync(window, cx);
            cx.notify();
        }),
    });
    controls::show("Project settings", 740., 600., view, window, cx);
}

struct ProjectSettings {
    controls: Controls,
    _subscription: Subscription,
}

fn short(folder: &str) -> SharedString {
    folder.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(folder).to_owned().into()
}

fn count(project: &Project) -> String {
    match project.values.len() {
        0 => "Nothing different yet".to_owned(),
        1 => "1 setting of its own".to_owned(),
        count => format!("{count} settings of its own"),
    }
}

impl ProjectSettings {
    fn row(&self, knob: &'static Knob, projects: &Projects, settings: &Settings, p: Palette) -> AnyElement {
        let own = projects.folder.as_ref().and_then(|folder| projects.folders.get(folder));
        let own = own.is_some_and(|project| project.values.contains_key(knob.path));
        let usual = projects.usual.get(knob.path).map(|value| knob.kind.show(value)).unwrap_or_default();
        let path = knob.path;
        h_flex()
            .min_h(px(44.))
            .w_full()
            .px_2()
            .py_1()
            .gap_3()
            .border_b_1()
            .border_color(p.line)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().min_w_0().truncate().text_sm().child(knob.label))
                            .when(own, |row| row.child(div().size(px(6.)).flex_none().rounded_full().bg(p.lime))),
                    )
                    .when(own, |row| {
                        row.child(
                            div().truncate().text_xs().text_color(p.faint).child(format!("Everywhere else: {usual}")),
                        )
                    }),
            )
            .child(div().flex_none().child(self.controls.control(knob, settings, p)))
            .child(div().w(px(28.)).flex_none().when(own, |slot| {
                slot.child(
                    Button::new(SharedString::from(format!("project-back-{path}")))
                        .ghost()
                        .small()
                        .icon(IconName::Undo2)
                        .tooltip(format!("Use the same as everywhere: {usual}"))
                        .accessibility_label(SharedString::from(format!("Use the usual {}", knob.label)))
                        .on_click(move |_, _, cx| Settings::change(cx, |settings| forget(settings, path))),
                )
            }))
            .into_any_element()
    }

    fn colors(&self, dark: bool, projects: &Projects, p: Palette) -> Option<AnyElement> {
        let path = if dark { "dark_colors" } else { "light_colors" };
        let project = projects.folder.as_ref().and_then(|folder| projects.folders.get(folder))?;
        let edited = project.values.get(path)?.as_object()?.len();
        Some(
            h_flex()
                .min_h(px(44.))
                .px_2()
                .gap_3()
                .border_b_1()
                .border_color(p.line)
                .child(div().flex_1().text_sm().child(format!(
                    "Edited colours in {} mode: {edited}",
                    if dark { "dark" } else { "light" }
                )))
                .child(
                    Button::new(path)
                        .ghost()
                        .small()
                        .label("Use the usual ones")
                        .accessibility_label(SharedString::from(format!(
                            "Use the usual colours in {} mode",
                            if dark { "dark" } else { "light" }
                        )))
                        .on_click(move |_, _, cx| Settings::change(cx, |settings| forget(settings, path))),
                )
                .into_any_element(),
        )
    }
}

fn heading(text: impl Into<SharedString>, p: Palette) -> gpui_kit::Div {
    div().px_2().pt_4().pb_1().text_xs().font_weight(FontWeight::MEDIUM).text_color(p.faint).child(text.into())
}

fn forget_button(id: SharedString, folder: String) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .label("Forget")
        .accessibility_label(SharedString::from(format!("Forget the settings of {}", short(&folder))))
        .tooltip("Drop this project's own settings. The folder is not touched")
        .on_click(move |_, _, cx| Settings::change(cx, |settings| forget_folder(settings, &folder)))
}

impl Render for ProjectSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let settings = Settings::get(cx);
        let projects = read(settings);
        let Some(folder) = projects.folder.clone() else {
            let text = if super::is_on(settings, FEATURE.key) {
                "Open a project first. Its settings show up here."
            } else {
                "Project settings are off. Turn them on under Settings, Make it yours."
            };
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(p.muted)
                .child(text);
        };
        let here = projects.folders.get(&folder).cloned().unwrap_or_default();
        let mut page = "";
        let mut rows: Vec<AnyElement> = Vec::new();
        for knob in KNOBS.iter().filter(|knob| PER_PROJECT.contains(&knob.path)) {
            if knob.page != page {
                page = knob.page;
                rows.push(heading(page, p).into_any_element());
            }
            rows.push(self.row(knob, &projects, settings, p));
            if knob.path == "scheme" {
                rows.extend([true, false].into_iter().filter_map(|dark| self.colors(dark, &projects, p)));
            }
        }
        let others: Vec<AnyElement> = projects
            .folders
            .iter()
            .filter(|(other, _)| **other != folder)
            .map(|(other, project)| {
                h_flex()
                    .min_h(px(44.))
                    .px_2()
                    .gap_3()
                    .border_b_1()
                    .border_color(p.line)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_sm().child(short(other)))
                            .child(div().truncate().text_xs().text_color(p.faint).child(other.clone())),
                    )
                    .child(div().flex_none().text_xs().text_color(p.muted).child(count(project)))
                    .child(forget_button(format!("project-forget-{other}").into(), other.clone()))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .size_full()
            .gap_3()
            .child(
                v_flex()
                    .gap_3()
                    .p_3()
                    .rounded(px(9.))
                    .border_1()
                    .border_color(p.line)
                    .bg(p.raised)
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(short(&folder)))
                                    .child(
                                        div().truncate().text_xs().text_color(p.faint).child(folder.clone()),
                                    ),
                            )
                            .child(div().flex_none().text_xs().text_color(p.muted).child(count(&here)))
                            .when(!here.values.is_empty(), |row| {
                                row.child(forget_button("project-forget-here".into(), folder.clone()))
                            }),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                Switch::new("project-only")
                                    .checked(here.only_here)
                                    .accessibility_label("Only for this project")
                                    .on_click(|&on, _, cx| Settings::change(cx, |s| keep_here(s, on))),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().text_sm().child("Only for this project"))
                                    .child(div().text_sm().text_color(p.muted).child(if here.only_here {
                                        "What you change now, here or anywhere in the app, stays in this project."
                                    } else {
                                        "What you change now applies everywhere, this project included."
                                    })),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .id("project-rows")
                    .flex_1()
                    .min_h_0()
                    .pr_2()
                    .overflow_y_scroll()
                    .children(rows)
                    .when(!others.is_empty(), |list| {
                        list.child(heading("Other projects with settings of their own", p)).children(others)
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use crate::own;
    use crate::settings::{Backdrop, Density};

    fn on() -> Settings {
        let mut settings = Settings::default();
        own::switch(&mut settings, FEATURE.key, true);
        settle(&mut settings, "/a");
        settings
    }

    fn edit(settings: &mut Settings, directory: &str, change: impl FnOnce(&mut Settings)) {
        change(settings);
        settle(settings, directory);
    }

    #[test]
    fn a_project_keeps_its_own_values_and_the_file_the_usual_ones() {
        let mut settings = on();
        keep_here(&mut settings, true);
        edit(&mut settings, "/a", |s| {
            s.scheme = "tide".into();
            s.show_chat = false;
        });
        assert_eq!(read(&settings).folders["/a"].values.len(), 2);
        let stored = for_file(&settings);
        assert_eq!((stored.scheme.as_str(), stored.show_chat), ("neutral", true));
        assert!(stored.extras["projects"].get("_usual").is_none() && stored.extras["projects"].get("_folder").is_none());

        settle(&mut settings, "/b");
        assert_eq!((settings.scheme.as_str(), settings.show_chat), ("neutral", true));
        settle(&mut settings, "/a/");
        assert_eq!((settings.scheme.as_str(), settings.show_chat), ("tide", false));

        let mut again = Settings::parse(&serde_json::to_string(&stored).unwrap(), false);
        settle(&mut again, "/a");
        assert_eq!(again, settings, "the same after a restart");
    }

    #[test]
    fn turning_it_off_restores_the_usual_settings_and_remembers_the_project() {
        let mut settings = on();
        keep_here(&mut settings, true);
        edit(&mut settings, "/a", |s| s.radius = 0.0);
        edit(&mut settings, "/a", |s| own::switch(s, FEATURE.key, false));
        assert_eq!(settings.radius, 8.0);
        assert_eq!(for_file(&settings), settings);
        edit(&mut settings, "/a", |s| s.radius = 5.0);
        edit(&mut settings, "/a", |s| own::switch(s, FEATURE.key, true));
        assert_eq!(settings.radius, 0.0);
        assert_eq!(for_file(&settings).radius, 5.0);
    }

    #[test]
    fn a_usual_change_shows_at_once_even_over_a_project_value() {
        let mut settings = on();
        keep_here(&mut settings, true);
        edit(&mut settings, "/a", |s| s.radius = 0.0);
        keep_here(&mut settings, false);
        edit(&mut settings, "/a", |s| s.radius = 12.0);
        assert_eq!(settings.radius, 12.0);
        assert_eq!(for_file(&settings).radius, 12.0);
        assert!(read(&settings).folders.is_empty());
    }

    #[test]
    fn back_to_the_usual_value_is_no_difference() {
        let mut settings = on();
        keep_here(&mut settings, true);
        edit(&mut settings, "/a", |s| s.density = Density::Compact);
        edit(&mut settings, "/a", |s| s.density = Density::Comfortable);
        assert!(read(&settings).folders["/a"].values.is_empty());
        edit(&mut settings, "/a", |s| s.density = Density::Compact);
        forget(&mut settings, "density");
        assert_eq!(settings.density, Density::Comfortable);
        edit(&mut settings, "/a", |s| s.density = Density::Compact);
        forget_folder(&mut settings, "/a");
        assert_eq!(settings.density, Density::Comfortable);
        assert!(read(&settings).folders.is_empty());
    }

    #[test]
    fn what_may_not_differ_is_the_same_everywhere() {
        let mut settings = on();
        keep_here(&mut settings, true);
        edit(&mut settings, "/a", |s| {
            s.recent.push("/a".into());
            s.group_by_project = true;
        });
        settle(&mut settings, "/b");
        assert!(settings.group_by_project && settings.recent == ["/a"]);
        assert!(read(&settings).folders["/a"].values.is_empty());
        assert!(PER_PROJECT.iter().all(|path| knobs::find(path).is_some() || knobs::LISTS.contains(path)));
    }

    #[test]
    fn a_damaged_project_costs_only_itself() {
        let mut settings = Settings::default();
        settings.extras.insert(
            FEATURE.key.into(),
            json!({ "on": true, "folders": { "/a": { "only_here": true, "values":
                { "radius": "x", "recent": ["/z"], "font_size": 15.3, "scheme": "tide", "nowhere": 1 } } } }),
        );
        settle(&mut settings, "/a");
        assert_eq!((settings.radius, settings.font_size, settings.scheme.as_str()), (8.0, 15.3, "tide"));
        assert!(settings.recent.is_empty());
        let before = settings.clone();
        settle(&mut settings, "/a");
        assert_eq!(settings, before, "a rounded number is no change");
        settings.extras.insert(FEATURE.key.into(), json!({ "on": true, "folders": 7 }));
        settle(&mut settings, "/a");
        assert_eq!(settings.scheme, "tide");
    }

    /// A small repeatable source of edits.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: u64) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) % sides
        }
    }

    /// The same steps done the slow and obvious way: plain maps instead of one shared copy.
    #[derive(Default)]
    struct Model {
        usual: Option<Settings>,
        only_here: BTreeMap<&'static str, bool>,
        own: BTreeMap<(&'static str, String), Value>,
    }

    #[test]
    fn any_order_of_edits_agrees_with_a_plain_model() {
        const FOLDERS: [&str; 3] = ["/a", "/b", "C:\\c"];
        for seed in 0..60 {
            let mut dice = Dice(seed);
            let mut settings = on();
            let mut model = Model { usual: Some(Settings::default()), ..Default::default() };
            let mut folder = "/a";
            for _ in 0..80 {
                match dice.roll(10) {
                    0 | 1 => {
                        folder = FOLDERS[dice.roll(3) as usize];
                        settle(&mut settings, folder);
                    }
                    2 => {
                        let here = dice.roll(2) == 0;
                        keep_here(&mut settings, here);
                        model.only_here.insert(folder, here);
                    }
                    3 => {
                        // Written and read again, as on a restart.
                        let text = serde_json::to_string_pretty(&for_file(&settings)).unwrap();
                        settings = Settings::parse(&text, false);
                        settle(&mut settings, folder);
                    }
                    4 => {
                        settle(&mut settings, folder);
                        let once = settings.clone();
                        settle(&mut settings, folder);
                        assert_eq!(settings, once);
                    }
                    _ => {
                        let (path, value) = match dice.roll(7) {
                            0 => ("radius", json!(dice.roll(16) as f32 + 0.1)),
                            1 => ("window.translucency", json!(dice.roll(70) as f32 / 100.0)),
                            2 => ("scheme", json!(["tide", "dusk", "neutral"][dice.roll(3) as usize])),
                            3 => ("show_chat", json!(dice.roll(2) == 0)),
                            4 => ("window.backdrop", json!(["off", "mica-alt"][dice.roll(2) as usize])),
                            5 => ("dark_colors", json!({ "bg": format!("#00000{}", dice.roll(9)) })),
                            _ => ("effects.motion", json!(dice.roll(2) == 0)),
                        };
                        let old = knobs::at(&knobs::tree(&settings), path).cloned().unwrap();
                        assert!(knobs::put(&mut settings, path, value));
                        settle(&mut settings, folder);
                        let new = knobs::at(&knobs::tree(&settings), path).cloned().unwrap();
                        if old == new {
                            continue;
                        }
                        let usual = model.usual.as_mut().unwrap();
                        model.own.remove(&(folder, path.to_owned()));
                        if !model.only_here.get(folder).copied().unwrap_or(false) {
                            knobs::put(usual, path, new);
                        } else if knobs::at(&knobs::tree(usual), path) != Some(&new) {
                            model.own.insert((folder, path.to_owned()), new);
                        }
                    }
                }
                let usual = model.usual.clone().unwrap();
                let stored = values(&for_file(&settings));
                assert_eq!(stored, values(&usual), "seed {seed}: the file has the usual values");
                let mut shown = usual;
                for ((_, path), value) in model.own.iter().filter(|((owner, _), _)| *owner == folder) {
                    knobs::put(&mut shown, path, value.clone());
                }
                assert_eq!(values(&settings), values(&shown), "seed {seed}: the project's values show");
            }
            own::switch(&mut settings, FEATURE.key, false);
            settle(&mut settings, folder);
            assert_eq!(values(&settings), values(&model.usual.unwrap()));
        }
    }

    #[test]
    fn off_and_never_used_changes_nothing() {
        let mut settings = Settings { scheme: "tide".into(), ..Settings::default() };
        settings.window.backdrop = Backdrop::Mica;
        let before = settings.clone();
        settle(&mut settings, "/a");
        assert_eq!(settings, before);
        assert_eq!(for_file(&settings), before);
    }
}
