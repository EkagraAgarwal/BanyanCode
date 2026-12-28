//! Named sets of settings, for example for a laptop and for a big screen.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, FontWeight, KeyBinding, PathPromptOptions, Role,
    SharedString, Subscription, Window, actions, div, px,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::knobs::{self, Change, KNOBS};
use super::{Command, Feature, controls};
use crate::settings::{CustomScheme, Settings};
use crate::state::AppState;
use crate::theme::{self, Palette, ROLES, SCHEMES};

pub const FEATURE: Feature = Feature {
    key: "profiles",
    name: "Profiles",
    line: "Named sets of settings to switch between, such as one for a laptop and one for a big screen.",
    commands: &[
        Command { id: "profiles.switch", label: "Switch profile", run: pick },
        Command { id: "profiles.next", label: "Next profile", run: next },
        Command { id: "profiles.open", label: "Profiles", run: open },
    ],
    open: Some(open),
    start: Some(start),
    ..Feature::EMPTY
};

/// Settings a profile never holds and an exported file never contains: folder names, session names
/// and whatever the optional features keep. Saved schemes stay shared by all profiles, and a file
/// takes along only the one its profile uses.
pub const LEFT_OUT: &[&str] = &["recent", "palette_recent", "extras", "custom_schemes"];

const MOST_BYTES: u64 = 1024 * 1024;
const MARK: &str = "banyancode-profile";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Profile {
    name: String,
    settings: Value,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
struct Profiles {
    list: Vec<Profile>,
    /// The one switched to last.
    current: String,
}

fn read(settings: &Settings) -> Profiles {
    let options = settings.extras.get(FEATURE.key);
    let list = options.and_then(|options| options.get("list")).and_then(Value::as_array).into_iter().flatten();
    let mut read = Profiles::default();
    for profile in list.filter_map(|item| Profile::deserialize(item).ok()) {
        let fresh = !profile.name.trim().is_empty() && read.list.iter().all(|known| known.name != profile.name);
        if fresh && profile.settings.is_object() {
            read.list.push(profile);
        }
    }
    let current = options.and_then(|options| options.get("current")).and_then(Value::as_str);
    read.current = current.unwrap_or_default().to_owned();
    read
}

fn write(settings: &mut Settings, profiles: &Profiles) {
    super::set_options(settings, FEATURE.key, profiles);
}

/// The part of the settings a profile holds.
fn kept(settings: &Settings) -> Value {
    let mut tree = knobs::tree(settings);
    if let Some(fields) = tree.as_object_mut() {
        fields.retain(|key, _| !LEFT_OUT.contains(&key.as_str()));
    }
    tree
}

/// The settings with a profile's values. What a profile does not have, or what no longer fits,
/// stays as it is.
fn applied(settings: &Settings, profile: &Value) -> Settings {
    let mut next = settings.clone();
    let colors = ["dark_colors", "light_colors"];
    for path in KNOBS.iter().map(|knob| knob.path).chain(colors) {
        if let Some(value) = knobs::at(profile, path) {
            knobs::put(&mut next, path, value.clone());
        }
    }
    next
}

fn use_profile(settings: &mut Settings, name: &str) {
    let mut profiles = read(settings);
    let Some(profile) = profiles.list.iter().find(|profile| profile.name == name) else { return };
    let next = applied(settings, &profile.settings);
    profiles.current = name.to_owned();
    *settings = next;
    write(settings, &profiles);
}

/// Saves the settings in use under a name, new or known.
fn save(settings: &mut Settings, name: &str) {
    let mut profiles = read(settings);
    let now = kept(settings);
    match profiles.list.iter_mut().find(|profile| profile.name == name) {
        Some(profile) => profile.settings = now,
        None => profiles.list.push(Profile { name: name.to_owned(), settings: now }),
    }
    profiles.current = name.to_owned();
    write(settings, &profiles);
}

fn delete(settings: &mut Settings, name: &str) {
    let mut profiles = read(settings);
    profiles.list.retain(|profile| profile.name != name);
    if profiles.current == name {
        profiles.current.clear();
    }
    write(settings, &profiles);
}

fn rename(settings: &mut Settings, old: &str, new: &str) {
    let mut profiles = read(settings);
    if let Some(profile) = profiles.list.iter_mut().find(|profile| profile.name == old) {
        profile.name = new.to_owned();
    }
    if profiles.current == old {
        profiles.current = new.to_owned();
    }
    write(settings, &profiles);
}

/// How a profile differs from the settings in use, or from another profile.
fn differences(settings: &Settings, one: &Value, other: Option<&Value>) -> Vec<Change> {
    let other = other.map_or_else(|| settings.clone(), |other| applied(settings, other));
    knobs::changes(&applied(settings, one), &other)
}

/// Ready-made ones to begin with. Each changes only what its name is about.
const IDEAS: [(&str, &str, fn(&mut Settings)); 3] = [
    ("Laptop", "Compact rows, smaller text, no sessions list or timeline.", |settings| {
        settings.density = crate::settings::Density::Compact;
        settings.font_size = 13.0;
        settings.code_font_size = 12.0;
        settings.show_sessions = false;
        settings.show_timeline = false;
    }),
    ("Big screen", "Roomy rows, larger text, everything in view.", |settings| {
        settings.density = crate::settings::Density::Comfortable;
        settings.font_size = 15.0;
        settings.code_font_size = 13.5;
        settings.chat_width = 560.0;
        settings.show_sessions = true;
        settings.show_chat = true;
        settings.show_timeline = true;
    }),
    ("Low power", "Nothing moves and the window is solid.", |settings| {
        settings.effects.motion = false;
        settings.effects.three_d = false;
        settings.effects.scenery = false;
        settings.window.backdrop = crate::settings::Backdrop::Off;
    }),
];

fn add_idea(settings: &mut Settings, idea: usize) {
    let Some((name, _, shape)) = IDEAS.get(idea) else { return };
    let mut shaped = settings.clone();
    shape(&mut shaped);
    let mut profiles = read(settings);
    if profiles.list.iter().any(|profile| profile.name == *name) {
        return;
    }
    profiles.list.push(Profile { name: (*name).to_owned(), settings: kept(&shaped) });
    write(settings, &profiles);
}

fn export(settings: &Settings, profile: &Profile) -> String {
    let id = profile.settings.get("scheme").and_then(Value::as_str).unwrap_or_default();
    let own = settings.custom_schemes.iter().find(|own| own.id() == id);
    // Rebuilt from what a profile may hold, so nothing else can slip into the file.
    let held = kept(&applied(&Settings::default(), &profile.settings));
    let mut file = json!({ "kind": MARK, "version": 1, "name": profile.name, "settings": held });
    if let Some(own) = own {
        file["own_scheme"] = serde_json::to_value(own).unwrap_or_default();
    }
    serde_json::to_string_pretty(&file).unwrap_or_default()
}

fn free_name(wanted: &str, taken: impl Fn(&str) -> bool) -> String {
    let wanted: String = wanted.trim().chars().take(60).collect();
    let wanted = if wanted.is_empty() { "Imported".to_owned() } else { wanted };
    std::iter::once(wanted.clone())
        .chain((2..).map(|n| format!("{wanted} {n}")))
        .find(|name| !taken(name))
        .unwrap_or(wanted)
}

/// Adds a profile from a file and gives its name. Only settings this version knows are taken, and a
/// scheme of the user's own is never replaced.
fn import(settings: &mut Settings, text: &str) -> Result<String, &'static str> {
    let file: Value = serde_json::from_str(text).map_err(|_| "That file is not a profile.")?;
    if file.get("kind").and_then(Value::as_str) != Some(MARK) {
        return Err("That file is not a profile.");
    }
    let held = file.get("settings").filter(|held| held.is_object()).ok_or("That profile has no settings in it.")?;
    let mut values = applied(&Settings::default(), held);
    let known = |role: &String, hex: &mut String| {
        ROLES.iter().any(|(known, _)| known == role) && theme::parse_hex(hex).is_some()
    };
    values.dark_colors.retain(known);
    values.light_colors.retain(known);
    if let Some(mut own) = file.get("own_scheme").and_then(|own| CustomScheme::deserialize(own).ok()) {
        own.dark.retain(known);
        own.light.retain(known);
        let used = values.scheme == own.id();
        if !settings.custom_schemes.contains(&own) {
            own.name = free_name(&own.name, |name| settings.custom_schemes.iter().any(|known| known.name == name));
            settings.custom_schemes.push(own.clone());
        }
        if used {
            values.scheme = own.id();
        }
    }
    let there = SCHEMES.iter().any(|scheme| scheme.id == values.scheme)
        || settings.custom_schemes.iter().any(|own| own.id() == values.scheme);
    if !there {
        values.scheme = Settings::default().scheme;
    }
    let mut profiles = read(settings);
    let name = free_name(file.get("name").and_then(Value::as_str).unwrap_or_default(), |name| {
        profiles.list.iter().any(|profile| profile.name == name)
    });
    let mut keeps = kept(&values);
    // A value the file does not have stays open, so that using the profile leaves it alone.
    if let (Some(keeps), Some(held)) = (keeps.as_object_mut(), held.as_object()) {
        keep_known(keeps, held);
    }
    profiles.list.push(Profile { name: name.clone(), settings: keeps });
    write(settings, &profiles);
    Ok(name)
}

fn keep_known(keeps: &mut Map<String, Value>, held: &Map<String, Value>) {
    keeps.retain(|key, value| match (value, held.get(key)) {
        (_, None) => false,
        (Value::Object(value), Some(Value::Object(held))) if !key.ends_with("_colors") => {
            keep_known(value, held);
            true
        }
        _ => true,
    });
}

fn file_name(name: &str) -> String {
    let safe: String =
        name.chars().map(|letter| if letter.is_alphanumeric() { letter.to_ascii_lowercase() } else { '-' }).collect();
    format!("{}.banyan-profile.json", safe.trim_matches('-'))
}

fn next(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let profiles = read(Settings::get(cx));
    let at = profiles.list.iter().position(|profile| profile.name == profiles.current).map_or(0, |at| at + 1);
    let Some(profile) = profiles.list.get(at % profiles.list.len().max(1)) else {
        return open(state, window, cx);
    };
    switch_to(&profile.name, window, cx);
}

/// Marks the note about a switch, so a new one replaces the last.
struct Switched;

fn switch_to(name: &str, window: &mut Window, cx: &mut App) {
    Settings::change(cx, |settings| use_profile(settings, name));
    window.push_notification(Notification::info(format!("Using the profile \"{name}\".")).id::<Switched>(), cx);
}

actions!(own_profiles, [UsePicked]);

fn start(_: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", UsePicked, Some("ProfilePicker")),
        KeyBinding::new("up", MoveUp, Some("ProfilePicker")),
        KeyBinding::new("down", MoveDown, Some("ProfilePicker")),
        KeyBinding::new("escape", Escape, Some("ProfilePicker")),
    ]);
}

/// A few words on what a profile is like.
fn summary(settings: &Settings, profile: &Value) -> String {
    let differences = differences(settings, profile, None);
    if differences.is_empty() {
        return "Same as now".to_owned();
    }
    let names: Vec<String> = differences.iter().take(3).map(|change| format!("{} {}", change.name(), change.was())).collect();
    let more = differences.len().saturating_sub(names.len());
    let list = names.join(", ");
    if more == 0 { list } else { format!("{list}, and {more} more") }
}

/// The small picker: arrows, enter, done.
struct Picker {
    focus: FocusHandle,
    selected: usize,
}

fn pick(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let profiles = read(Settings::get(cx));
    if profiles.list.is_empty() {
        return open(state, window, cx);
    }
    let selected = profiles.list.iter().position(|profile| profile.name == profiles.current).unwrap_or(0);
    let view = cx.new(|cx| Picker { focus: cx.focus_handle(), selected });
    let focus = view.read(cx).focus.clone();
    let tall = (profiles.list.len() as f32 * 52.0 + 30.0).min(420.0);
    controls::show("Switch profile", 460., tall, view, window, cx);
    window.defer(cx, move |window, cx| focus.focus(window, cx));
}

impl Picker {
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = read(Settings::get(cx)).list.len().max(1) as isize;
        self.selected = (self.selected as isize + by).rem_euclid(count) as usize;
        cx.notify();
    }

    fn take(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = read(Settings::get(cx)).list.get(ix).map(|profile| profile.name.clone()) else { return };
        window.close_dialog(cx);
        switch_to(&name, window, cx);
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let settings = Settings::get(cx);
        let profiles = read(settings);
        let rows: Vec<AnyElement> = profiles
            .list
            .iter()
            .enumerate()
            .map(|(ix, profile)| {
                h_flex()
                    .id(("profile-pick", ix))
                    .role(Role::Button)
                    .aria_label(SharedString::from(profile.name.clone()))
                    .h(px(50.))
                    .px_2()
                    .gap_3()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(ix == self.selected, |row| row.bg(p.lifted))
                    .hover(|row| row.bg(p.lifted))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_sm().child(profile.name.clone()))
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(p.faint)
                                    .child(summary(settings, &profile.settings)),
                            ),
                    )
                    .when(profile.name == profiles.current, |row| {
                        row.child(div().flex_none().text_xs().text_color(p.muted).child("In use"))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| this.take(ix, window, cx)))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .id("profile-picker")
            .key_context("ProfilePicker")
            .track_focus(&self.focus)
            .size_full()
            .gap(px(2.))
            .overflow_y_scroll()
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &UsePicked, window, cx| this.take(this.selected, window, cx)))
            .on_action(cx.listener(|_, _: &Escape, window, cx| window.close_dialog(cx)))
            .children(rows)
    }
}

struct ProfilesView {
    name: Entity<InputState>,
    /// The profile shown on the right.
    shown: Option<String>,
    /// Compared with this one instead of the settings in use.
    with: Option<String>,
    note: Option<SharedString>,
    sure: bool,
    _subscriptions: Vec<Subscription>,
}

fn open(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name for a new profile"));
        let profiles = read(Settings::get(cx));
        let shown = profiles.list.iter().find(|profile| profile.name == profiles.current).or(profiles.list.first());
        ProfilesView {
            shown: shown.map(|profile| profile.name.clone()),
            with: None,
            note: None,
            sure: false,
            _subscriptions: vec![
                cx.observe_global::<Settings>(|_, cx| cx.notify()),
                cx.subscribe_in(&name, window, |this: &mut ProfilesView, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.create(window, cx);
                    }
                }),
            ],
            name,
        }
    });
    controls::show("Profiles", 820., 560., view, window, cx);
}

impl ProfilesView {
    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        cx.notify();
    }

    fn typed(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.say("Type a name first.", cx);
            return None;
        }
        if read(Settings::get(cx)).list.iter().any(|profile| profile.name == name) {
            self.say("You already have a profile with that name.", cx);
            return None;
        }
        Some(name)
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.typed(cx) else { return };
        Settings::change(cx, |settings| save(settings, &name));
        self.name.update(cx, |input, cx| input.set_value("", window, cx));
        self.say(format!("Saved your settings as \"{name}\"."), cx);
        self.show(name, cx);
    }

    fn show(&mut self, name: String, cx: &mut Context<Self>) {
        self.shown = Some(name);
        self.with = None;
        self.sure = false;
        cx.notify();
    }

    fn export(&mut self, profile: &Profile, cx: &mut Context<Self>) {
        let text = export(Settings::get(cx), profile);
        let folder = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
        let chosen = cx.prompt_for_new_path(&folder, Some(&file_name(&profile.name)));
        cx.spawn(async move |this, cx| {
            let said: SharedString = match chosen.await {
                Ok(Ok(Some(path))) => {
                    let file = path.clone();
                    let saved = cx.background_executor().spawn(async move { std::fs::write(file, text) }).await;
                    match saved {
                        Ok(()) => format!("Saved to {}.", path.display()).into(),
                        Err(error) => format!("Could not save the file: {error}").into(),
                    }
                }
                Ok(Ok(None)) => return,
                _ => {
                    // Some Linux desktops have no file window to ask with.
                    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
                    "No file window opened, so the profile is on the clipboard.".into()
                }
            };
            this.update(cx, |this, cx| this.say(said, cx)).ok();
        })
        .detach();
    }

    fn import_file(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            let text = match chosen.await {
                Ok(Ok(Some(paths))) => {
                    let Some(path) = paths.into_iter().next() else { return };
                    let read = cx.background_executor().spawn(async move {
                        let small = std::fs::metadata(&path).is_ok_and(|file| file.len() <= MOST_BYTES);
                        small.then(|| std::fs::read_to_string(&path).ok()).flatten()
                    });
                    read.await
                }
                Ok(Ok(None)) => return,
                _ => cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text())),
            };
            this.update(cx, |this, cx| this.take_in(text.unwrap_or_default().as_str(), cx)).ok();
        })
        .detach();
    }

    fn take_in(&mut self, text: &str, cx: &mut Context<Self>) {
        let mut next = Settings::get(cx).clone();
        match import(&mut next, text) {
            Ok(name) => {
                Settings::change(cx, |settings| *settings = next);
                self.say(format!("Added \"{name}\". Your settings stay as they are until you use it."), cx);
                self.show(name, cx);
            }
            Err(reason) => self.say(reason, cx),
        }
    }

    fn side(&self, profiles: &Profiles, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let settings = Settings::get(cx).clone();
        let rows: Vec<AnyElement> = profiles
            .list
            .iter()
            .enumerate()
            .map(|(ix, profile)| {
                let active = self.shown.as_ref() == Some(&profile.name);
                let name = profile.name.clone();
                let current = profile.name == profiles.current;
                let edited = current && !differences(&settings, &profile.settings, None).is_empty();
                h_flex()
                    .id(("profile-row", ix))
                    .role(Role::Button)
                    .aria_label(SharedString::from(name.clone()))
                    .tab_index(0)
                    .h(px(34.))
                    .px_2()
                    .gap_2()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(active, |row| row.bg(p.lifted))
                    .hover(|row| row.bg(p.lifted))
                    .child(div().flex_1().min_w_0().truncate().text_sm().child(name.clone()))
                    .when(current, |row| {
                        row.child(div().flex_none().text_xs().text_color(p.faint).child(if edited {
                            "Edited"
                        } else {
                            "In use"
                        }))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.show(name.clone(), cx)))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .w(px(220.))
            .flex_none()
            .h_full()
            .pr_3()
            .gap_2()
            .border_r_1()
            .border_color(p.line)
            .child(v_flex().id("profile-rows").flex_1().min_h_0().gap(px(2.)).overflow_y_scroll().children(rows))
            .child(Input::new(&self.name).small())
            .child(
                Button::new("profile-new")
                    .small()
                    .w_full()
                    .label("Save settings as new")
                    .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
            )
            .child(
                Button::new("profile-import")
                    .small()
                    .ghost()
                    .w_full()
                    .label("Import from a file")
                    .on_click(cx.listener(|this, _, _, cx| this.import_file(cx))),
            )
    }

    fn ideas(&self, profiles: &Profiles, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows: Vec<AnyElement> = IDEAS
            .iter()
            .enumerate()
            .filter(|(_, (name, _, _))| profiles.list.iter().all(|profile| profile.name != *name))
            .map(|(ix, (name, line, _))| {
                h_flex()
                    .py_2()
                    .gap_3()
                    .border_b_1()
                    .border_color(p.line)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(*name))
                            .child(div().text_sm().text_color(p.muted).child(*line)),
                    )
                    .child(
                        Button::new(("profile-idea", ix))
                            .small()
                            .label("Add")
                            .accessibility_label(SharedString::from(format!("Add {name}")))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                Settings::change(cx, |settings| add_idea(settings, ix));
                                this.note = None;
                                this.show((*name).to_owned(), cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        v_flex()
            .when(!rows.is_empty(), |list| {
                list.child(
                    div()
                        .pt_4()
                        .pb_1()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.faint)
                        .child("Ready to add, based on your settings now"),
                )
            })
            .children(rows)
    }

    fn detail(&self, profile: &Profile, profiles: &Profiles, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let settings = Settings::get(cx);
        let current = profile.name == profiles.current;
        let other = self.with.as_ref().and_then(|name| profiles.list.iter().find(|profile| profile.name == *name));
        let same_as_now = differences(settings, &profile.settings, None).is_empty();
        let rows = differences(settings, &profile.settings, other.map(|other| &other.settings));
        let facing: SharedString = other.map_or_else(|| "Settings now".into(), |other| other.name.clone().into());
        let status = match (current, same_as_now) {
            (true, true) => "In use.",
            (true, false) => "In use, and you changed settings since.",
            (false, _) => "Not in use.",
        };
        let cell = |text: String| div().w(px(130.)).flex_none().truncate().text_sm().child(text);
        let names: Vec<String> =
            profiles.list.iter().map(|other| other.name.clone()).filter(|name| *name != profile.name).collect();
        let view = cx.entity().downgrade();
        let (using, updating, renaming, deleting) =
            (profile.name.clone(), profile.name.clone(), profile.name.clone(), profile.name.clone());
        let exported = profile.clone();
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_weight(FontWeight::MEDIUM).child(profile.name.clone()))
                            .child(div().text_sm().text_color(p.muted).child(status)),
                    )
                    .child(
                        Button::new("profile-use")
                            .small()
                            .primary()
                            .label(if current && !same_as_now { "Go back to it" } else { "Use" })
                            .disabled(current && same_as_now)
                            .on_click(move |_, window, cx| switch_to(&using, window, cx)),
                    )
                    .child(
                        Button::new("profile-update")
                            .small()
                            .label("Update")
                            .tooltip("Save the settings you have now into this profile")
                            .disabled(same_as_now)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                Settings::change(cx, |settings| save(settings, &updating));
                                this.say(format!("Updated \"{updating}\"."), cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("profile-rename")
                            .small()
                            .ghost()
                            .label("Rename")
                            .tooltip("Uses the name typed on the left")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let Some(name) = this.typed(cx) else { return };
                                Settings::change(cx, |settings| rename(settings, &renaming, &name));
                                this.name.update(cx, |input, cx| input.set_value("", window, cx));
                                this.note = None;
                                this.show(name, cx);
                            })),
                    )
                    .child(
                        Button::new("profile-export")
                            .small()
                            .ghost()
                            .label("Export to a file")
                            .tooltip("Recent projects and options of the extras are left out")
                            .on_click(cx.listener(move |this, _, _, cx| this.export(&exported, cx))),
                    )
                    .child(
                        Button::new("profile-delete")
                            .small()
                            .ghost()
                            .label(if self.sure { "Really delete?" } else { "Delete" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sure = !this.sure;
                                if this.sure {
                                    return cx.notify();
                                }
                                Settings::change(cx, |settings| delete(settings, &deleting));
                                this.shown = read(Settings::get(cx)).list.first().map(|next| next.name.clone());
                                this.note = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .pt_2()
                    .gap_2()
                    .child(div().text_sm().text_color(p.muted).child("Compared with"))
                    .child(
                        Button::new("profile-with")
                            .small()
                            .label(facing.clone())
                            .accessibility_label(SharedString::from(format!("Compared with: {facing}")))
                            .dropdown_caret(true)
                            .dropdown_menu(move |menu, _, _| {
                                let choices = std::iter::once(None).chain(names.iter().cloned().map(Some));
                                choices.fold(menu.min_w(px(160.)), |menu, choice| {
                                    let label = choice.clone().unwrap_or_else(|| "Settings now".to_owned());
                                    let view = view.clone();
                                    menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                                        let choice = choice.clone();
                                        view.update(cx, |this, cx| {
                                            this.with = choice;
                                            cx.notify();
                                        })
                                        .ok();
                                    }))
                                })
                            }),
                    ),
            )
            .child(if rows.is_empty() {
                div().text_sm().text_color(p.muted).child("No difference.").into_any_element()
            } else {
                v_flex()
                    .child(
                        h_flex()
                            .h(px(28.))
                            .gap_3()
                            .border_b_1()
                            .border_color(p.line)
                            .text_color(p.faint)
                            .child(div().flex_1().min_w_0().text_xs().child("Setting"))
                            .child(cell(profile.name.clone()).text_xs())
                            .child(cell(facing.to_string()).text_xs()),
                    )
                    .children(rows.iter().map(|change| {
                        h_flex()
                            .h(px(32.))
                            .gap_3()
                            .border_b_1()
                            .border_color(p.line)
                            .child(div().flex_1().min_w_0().truncate().text_sm().child(change.name()))
                            .child(cell(change.was()))
                            .child(cell(change.is_now()).text_color(p.muted))
                    }))
                    .into_any_element()
            })
            .into_any_element()
    }
}

impl Render for ProfilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let profiles = read(Settings::get(cx));
        let shown = profiles.list.iter().find(|profile| Some(&profile.name) == self.shown.as_ref());
        // The shown one may be gone after an undo.
        let shown = shown.or(profiles.list.first());
        let detail = shown.map(|profile| self.detail(profile, &profiles, p, cx));
        let none = profiles.list.is_empty();
        h_flex()
            .size_full()
            .items_stretch()
            .gap_4()
            .child(self.side(&profiles, p, cx))
            .child(
                v_flex()
                    .id("profile-detail")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .pr_2()
                    .overflow_y_scroll()
                    .children(self.note.clone().map(|note| div().pb_3().text_sm().text_color(p.muted).child(note)))
                    .when(none, |page| {
                        page.child(div().font_weight(FontWeight::MEDIUM).child("No profiles yet")).child(
                            div().text_sm().text_color(p.muted).child(
                                "Set the app up the way you like it, then save it here under a name. \
                                 Colours, text, window, motion and layout go into a profile.",
                            ),
                        )
                    })
                    .children(detail)
                    .child(self.ideas(&profiles, p, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Density;

    fn private() -> Settings {
        let mut settings = Settings { scheme: "own:Mine".into(), radius: 3.0, ..Settings::default() };
        settings.recent = vec!["/home/me/secret-client".into()];
        settings.palette_recent = vec!["Sessions:Secret plan".into()];
        settings.extras.insert("macros".into(), json!({ "text": "secret words" }));
        for name in ["Mine", "secret scheme"] {
            let dark = [("bg".to_owned(), "#010101".to_owned())].into();
            settings.custom_schemes.push(CustomScheme { name: name.into(), dark, ..Default::default() });
        }
        settings
    }

    #[test]
    fn saves_and_switches() {
        let mut settings = Settings::default();
        save(&mut settings, "One");
        settings.density = Density::Compact;
        settings.window.translucency = 0.4;
        settings.dark_colors.insert("bg".into(), "#000000".into());
        settings.recent.push("/a".into());
        save(&mut settings, "Two");
        use_profile(&mut settings, "One");
        assert_eq!((settings.density, settings.window.translucency), (Density::Comfortable, 0.25));
        assert!(settings.dark_colors.is_empty());
        assert_eq!(settings.recent, ["/a"], "recent folders are not part of a profile");
        assert_eq!(read(&settings).current, "One");
        use_profile(&mut settings, "Two");
        assert_eq!(settings.density, Density::Compact);
        rename(&mut settings, "Two", "Three");
        assert_eq!(read(&settings).current, "Three");
        delete(&mut settings, "Three");
        assert_eq!((read(&settings).current.as_str(), read(&settings).list.len()), ("", 1));
        let before = settings.clone();
        use_profile(&mut settings, "gone");
        assert_eq!(settings, before);
    }

    #[test]
    fn a_file_holds_nothing_private() {
        let mut settings = private();
        save(&mut settings, "Laptop");
        let profile = read(&settings).list.remove(0);
        let text = export(&settings, &profile);
        assert!(!text.to_lowercase().contains("secret"), "{text}");
        let file: Value = serde_json::from_str(&text).unwrap();
        for key in LEFT_OUT {
            assert!(file["settings"].get(key).is_none(), "{key}");
        }
        assert_eq!(file["own_scheme"]["name"], "Mine");

        // Even when the stored profile was edited by hand.
        let mut odd = profile;
        odd.settings["recent"] = json!(["/secret"]);
        odd.settings["note"] = json!("secret");
        assert!(!export(&settings, &odd).contains("secret"));
    }

    #[test]
    fn a_file_comes_back_as_it_was() {
        let mut settings = private();
        save(&mut settings, "Laptop");
        let text = export(&settings, &read(&settings).list[0]);
        let mut fresh = Settings::default();
        assert_eq!(import(&mut fresh, &text), Ok("Laptop".to_owned()));
        assert_eq!(fresh.radius, 8.0, "importing does not switch");
        assert_eq!(import(&mut fresh, &text), Ok("Laptop 2".to_owned()));
        assert_eq!(fresh.custom_schemes.len(), 1, "the same scheme is not added twice");
        use_profile(&mut fresh, "Laptop 2");
        assert_eq!((fresh.radius, fresh.scheme.as_str()), (3.0, "own:Mine"));
        assert_eq!(kept(&fresh), kept(&settings));
    }

    #[test]
    fn a_scheme_with_a_known_name_is_added_beside_it() {
        let mut settings = private();
        save(&mut settings, "Laptop");
        let text = export(&settings, &read(&settings).list[0]);
        let mut other = Settings::default();
        other.custom_schemes.push(CustomScheme { name: "Mine".into(), ..Default::default() });
        import(&mut other, &text).unwrap();
        use_profile(&mut other, "Laptop");
        assert_eq!(other.scheme, "own:Mine 2");
        assert_eq!(other.custom_schemes.len(), 2);
    }

    #[test]
    fn odd_files_do_no_harm() {
        let before = Settings::default();
        for text in ["", "hello", "[]", "{}", r#"{"kind":"banyancode-profile"}"#, r#"{"kind":"x","settings":{}}"#] {
            let mut settings = before.clone();
            assert!(import(&mut settings, text).is_err(), "{text}");
            assert_eq!(settings, before);
        }
        let mut settings = before.clone();
        let text = r##"{"kind":"banyancode-profile","name":"  ","settings":{"radius":"x","font_size":18,"scheme":"own:Gone",
            "recent":["/x"],"extras":{"a":1},"window":{"see_chat":false},"dark_colors":{"bg":"red","text":"#ffffff","x":"#000000"}},"own_scheme":4}"##;
        assert_eq!(import(&mut settings, text), Ok("Imported".to_owned()));
        settings.show_chat = false;
        settings.window.see_stage = false;
        use_profile(&mut settings, "Imported");
        assert_eq!((settings.font_size, settings.radius, settings.scheme.as_str()), (18.0, 8.0, "neutral"));
        assert!(!settings.window.see_chat && !settings.window.see_stage && !settings.show_chat);
        assert_eq!(settings.dark_colors.keys().collect::<Vec<_>>(), ["text"]);
        assert!(settings.recent.is_empty() && !settings.extras.contains_key("a"));
    }

    #[test]
    fn compares_in_words() {
        let mut settings = Settings::default();
        save(&mut settings, "Mine");
        for idea in 0..IDEAS.len() {
            add_idea(&mut settings, idea);
            add_idea(&mut settings, idea);
        }
        let profiles = read(&settings);
        assert_eq!(profiles.list.len(), 4);
        assert!(differences(&settings, &profiles.list[0].settings, None).is_empty());
        let names: Vec<String> = differences(&settings, &profiles.list[1].settings, Some(&profiles.list[2].settings))
            .iter()
            .map(|change| format!("{}: {}, {}", change.name(), change.was(), change.is_now()))
            .collect();
        assert!(names.contains(&"Density: Compact, Comfortable".to_owned()), "{names:?}");
        assert!(names.contains(&"Show timeline: Off, On".to_owned()));
        settings.radius = 9.0;
        assert_eq!(summary(&settings, &profiles.list[0].settings), "Corner roundness 8 px");
    }

    #[test]
    fn a_damaged_list_keeps_the_good_ones() {
        let mut settings = Settings::default();
        settings.extras.insert(
            FEATURE.key.into(),
            json!({ "list": [4, { "name": "A", "settings": {} }, { "name": "A", "settings": {} }, { "name": "B" },
                { "name": " ", "settings": {} }, { "name": "C", "settings": { "radius": 1 } }], "current": 3 }),
        );
        let names: Vec<String> = read(&settings).list.into_iter().map(|profile| profile.name).collect();
        assert_eq!(names, ["A", "C"]);
        assert_eq!(file_name("Big screen / 2"), "big-screen---2.banyan-profile.json");
    }
}
