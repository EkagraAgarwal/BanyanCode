//! Optional ways to make the app your own. Each one is a [`Feature`] with a switch under
//! Settings, Make it yours. All of them are off until the user turns them on.

pub mod gallery;
mod gallery_data;
pub mod hub;
// Shared by the scheme features.
pub mod arrange;
pub mod keys;
pub mod mini;
pub mod split;
pub mod status;
pub mod studio;
#[allow(dead_code)]
pub mod tint;
#[allow(dead_code)]
pub mod trial;
pub mod watch;

use gpui_kit::{Action, AnyElement, AnyWindowHandle, App, Entity, Global, SharedString, Window};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::settings::Settings;
use crate::state::AppState;

/// One optional feature. Its options live under `extras.<key>` in the settings file.
#[derive(Clone, Copy)]
pub struct Feature {
    pub key: &'static str,
    pub name: &'static str,
    /// One plain sentence for the settings page.
    pub line: &'static str,
    /// Offered in the command palette, and to shortcuts, while the feature is on.
    pub commands: &'static [Command],
    /// Its own screen, opened from the settings page.
    pub open: Option<Run>,
    /// Runs once when the window opens, on or off. Observe [`Settings`] here to follow the switch.
    pub start: Option<Run>,
    /// Drawn over the whole window while the feature is on.
    pub overlay: Option<Slot>,
    /// Drawn as a bar under everything while the feature is on.
    pub footer: Option<Slot>,
    /// Drawn in the title bar, beside the context meter, while the feature is on.
    pub titlebar: Option<Slot>,
}

pub type Run = fn(&Entity<AppState>, &mut Window, &mut App);
pub type Slot = fn(&Entity<AppState>, &mut Window, &mut App) -> Option<AnyElement>;

#[derive(Clone, Copy)]
pub struct Command {
    /// Stable, because shortcuts are saved by it.
    pub id: &'static str,
    pub label: &'static str,
    pub run: Run,
}

impl Feature {
    #[allow(dead_code)]
    pub const EMPTY: Self = Self {
        key: "",
        name: "",
        line: "",
        commands: &[],
        open: None,
        start: None,
        overlay: None,
        footer: None,
        titlebar: None,
    };
}

pub const FEATURES: &[Feature] = &[
    // Colour studio
    studio::FEATURE,
    // Scheme gallery
    gallery::FEATURE,
    // Schemes by time of day
    // Editor themes
    // Shortcuts
    keys::FEATURE,
    // Shortcut hints
    // Layouts
    // Split view
    split::FEATURE,
    // Focus mode
    // Status bar
    status::FEATURE,
    // Stuck agents
    watch::PULSE,
    // Usage forecast
    watch::FUEL,
    // Agents in sight
    mini::FEATURE,
    // Top bar
    // Settings history
    // Settings search
    // Profiles
    // Project settings
    // Tree look
    // Whole looks
    // Names and colours
    // Layout rules
    // Macros
];

/// Runs a feature's command by its id, so a shortcut can be bound to it.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = own, no_json)]
pub struct RunCommand(pub SharedString);

struct Host {
    state: Entity<AppState>,
    window: AnyWindowHandle,
}

impl Global for Host {}

/// Called once by the shell when its window opens.
pub fn attach(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    cx.set_global(Host { state: state.clone(), window: window.window_handle() });
    cx.on_action(|action: &RunCommand, cx| {
        let id = action.0.clone();
        cx.defer(move |cx| {
            let Some(host) = cx.try_global::<Host>() else { return };
            let (state, window) = (host.state.clone(), host.window);
            window.update(cx, |_, window, cx| run(&id, &state, window, cx)).ok();
        });
    });
    for start in FEATURES.iter().filter_map(|feature| feature.start) {
        start(state, window, cx);
    }
}

/// The app's own window, while it is open.
pub fn main_window(cx: &App) -> Option<AnyWindowHandle> {
    let window = cx.try_global::<Host>()?.window;
    cx.windows().contains(&window).then_some(window)
}

fn run(id: &str, state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let Some(command) = commands(Settings::get(cx)).find(|command| command.id == id) else { return };
    (command.run)(state, window, cx);
}

/// The commands of every feature that is on.
pub fn commands(settings: &Settings) -> impl Iterator<Item = &'static Command> {
    FEATURES.iter().filter(|feature| is_on(settings, feature.key)).flat_map(|feature| feature.commands)
}

pub fn overlays(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
    slots(|feature| feature.overlay, state, window, cx)
}

pub fn footers(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
    slots(|feature| feature.footer, state, window, cx)
}

pub fn titlebars(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
    slots(|feature| feature.titlebar, state, window, cx)
}

fn slots(
    pick: fn(&Feature) -> Option<Slot>,
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let on: Vec<Slot> =
        FEATURES.iter().filter(|feature| is_on(Settings::get(cx), feature.key)).filter_map(pick).collect();
    on.into_iter().filter_map(|slot| slot(state, window, cx)).collect()
}

pub fn is_on(settings: &Settings, key: &str) -> bool {
    settings.extras.get(key).and_then(|options| options.get("on")).and_then(Value::as_bool).unwrap_or(false)
}

/// A feature's own options. Anything missing or damaged falls back to the default.
#[allow(dead_code)]
pub fn options<T: DeserializeOwned + Default>(settings: &Settings, key: &str) -> T {
    settings.extras.get(key).and_then(|value| serde_json::from_value(value.clone()).ok()).unwrap_or_default()
}

/// Stores a feature's options and leaves its switch as it is.
#[allow(dead_code)]
pub fn set_options<T: Serialize>(settings: &mut Settings, key: &str, options: &T) {
    let on = is_on(settings, key);
    let mut value = serde_json::to_value(options).unwrap_or_default();
    if !value.is_object() {
        value = json!({});
    }
    value["on"] = on.into();
    settings.extras.insert(key.to_owned(), value);
}

pub fn switch(settings: &mut Settings, key: &str, on: bool) {
    let entry = settings.extras.entry(key.to_owned()).or_insert_with(|| json!({}));
    if !entry.is_object() {
        *entry = json!({});
    }
    entry["on"] = on.into();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_survive_the_switch_and_damage_means_defaults() {
        let mut settings = Settings::default();
        assert!(!is_on(&settings, "a"));
        set_options(&mut settings, "a", &json!({ "size": 3 }));
        assert!(!is_on(&settings, "a"));
        switch(&mut settings, "a", true);
        assert!(is_on(&settings, "a"));
        assert_eq!(settings.extras["a"]["size"], 3);
        set_options(&mut settings, "a", &json!({ "size": 4 }));
        assert!(is_on(&settings, "a"));

        settings.extras.insert("a".into(), json!("broken"));
        assert!(!is_on(&settings, "a"));
        assert_eq!(options::<Vec<u8>>(&settings, "a"), Vec::<u8>::new());
        switch(&mut settings, "a", true);
        assert!(is_on(&settings, "a"));
    }

    #[test]
    fn extras_of_any_shape_never_lose_the_rest_of_the_file() {
        let parsed = Settings::parse(r#"{"scheme":"tide","extras":{"a":7,"b":{"on":"yes"}}}"#, false);
        assert_eq!(parsed.scheme, "tide");
        assert!(!is_on(&parsed, "a") && !is_on(&parsed, "b"));
        let parsed = Settings::parse(r#"{"scheme":"tide","extras":[1]}"#, false);
        assert_eq!(parsed.scheme, "tide");
    }

    #[test]
    fn keys_and_command_ids_are_unique() {
        let mut keys: Vec<_> = FEATURES.iter().map(|feature| feature.key).collect();
        let mut ids: Vec<_> = FEATURES.iter().flat_map(|feature| feature.commands).map(|command| command.id).collect();
        for list in [&mut keys, &mut ids] {
            let count = list.len();
            list.sort_unstable();
            list.dedup();
            assert_eq!(list.len(), count);
            assert!(list.iter().all(|name| !name.is_empty()));
        }
    }
}
