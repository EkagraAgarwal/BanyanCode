//! What the user chose, kept in one small JSON file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{App, Global, WindowBackgroundAppearance};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

/// Optional visuals. Each has a still or plain version, so the app stays fast with all of them off.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Effects {
    /// Travelling sap, cubes popping in, sliding panels. Off means nothing moves by itself.
    pub motion: bool,
    /// Dragging turns the tree and the code map. Off keeps them at a fixed angle.
    pub three_d: bool,
    /// Other sessions as small trees beside the open one.
    pub scenery: bool,
}

impl Default for Effects {
    fn default() -> Self {
        Self { motion: true, three_d: true, scenery: true }
    }
}

/// What shows through the window. The Windows 11 materials fall back to solid elsewhere.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Backdrop {
    #[default]
    Off,
    /// Clear glass: the desktop shows through sharply.
    Clear,
    Blur,
    Mica,
    MicaAlt,
}

impl Backdrop {
    pub const ALL: [(Self, &'static str); 5] = [
        (Self::Off, "Off"),
        (Self::Clear, "Clear"),
        (Self::Blur, "Blur"),
        (Self::Mica, "Mica"),
        (Self::MicaAlt, "Mica Alt"),
    ];
}

impl From<Backdrop> for WindowBackgroundAppearance {
    fn from(backdrop: Backdrop) -> Self {
        match backdrop {
            Backdrop::Off => Self::Opaque,
            Backdrop::Clear => Self::Transparent,
            Backdrop::Blur => Self::Blurred,
            Backdrop::Mica => Self::MicaBackdrop,
            Backdrop::MicaAlt => Self::MicaAltBackdrop,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowStyle {
    pub backdrop: Backdrop,
    /// How much of the backdrop shows through, 0 to 0.7. More would make text hard to read.
    pub translucency: f32,
    /// Which areas let the backdrop through.
    pub see_stage: bool,
    pub see_chat: bool,
    pub see_sidebars: bool,
}

impl Default for WindowStyle {
    fn default() -> Self {
        Self { backdrop: Backdrop::Off, translucency: 0.25, see_stage: true, see_chat: true, see_sidebars: true }
    }
}

impl WindowStyle {
    pub fn surface_opacity(self) -> f32 {
        if self.backdrop == Backdrop::Off { 1.0 } else { 1.0 - self.translucency.clamp(0.0, 0.7) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    #[default]
    Comfortable,
}

impl Density {
    /// A row height designed for comfortable spacing, tightened when asked.
    pub fn row(self, comfortable: f32) -> f32 {
        match self {
            Self::Compact => (comfortable * 0.84).round(),
            Self::Comfortable => comfortable,
        }
    }
}

/// A colour scheme the user saved: every role, for both modes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomScheme {
    pub name: String,
    pub dark: BTreeMap<String, String>,
    pub light: BTreeMap<String, String>,
}

impl CustomScheme {
    pub const PREFIX: &'static str = "own:";

    pub fn id(&self) -> String {
        format!("{}{}", Self::PREFIX, self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    /// Id of a built-in scheme, see `theme::SCHEMES`.
    pub scheme: String,
    /// The user's own colours over the scheme, role to `#rrggbb`.
    pub dark_colors: BTreeMap<String, String>,
    pub light_colors: BTreeMap<String, String>,
    pub window: WindowStyle,
    pub effects: Effects,
    pub show_sessions: bool,
    pub show_chat: bool,
    pub show_timeline: bool,
    pub chat_width: f32,
    /// Reasoning is folded unless the user wants to read along.
    pub expand_reasoning: bool,
    /// Tell me through the system when an agent finishes or needs me and the window is not in front.
    pub notifications: bool,
    /// Projects opened here, most recent first.
    pub recent: Vec<String>,
    pub custom_schemes: Vec<CustomScheme>,
    pub font_size: f32,
    pub code_font_size: f32,
    /// Empty means the system font.
    pub font: String,
    pub code_font: String,
    /// Corner radius in pixels.
    pub radius: f32,
    pub density: Density,
    pub group_by_project: bool,
    /// Palette entries chosen lately, most recent first.
    pub palette_recent: Vec<String>,
    /// Insight lenses the user turned on, by id. All are off at first.
    pub insight: BTreeSet<String>,
    pub insight_open: String,
    /// Ids of the finding features that are switched on, see `views::find::FEATURES`.
    pub finding: BTreeSet<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            scheme: "neutral".into(),
            dark_colors: BTreeMap::new(),
            light_colors: BTreeMap::new(),
            window: WindowStyle::default(),
            effects: Effects::default(),
            show_sessions: true,
            show_chat: true,
            show_timeline: true,
            chat_width: 440.0,
            expand_reasoning: false,
            notifications: true,
            recent: Vec::new(),
            custom_schemes: Vec::new(),
            font_size: 14.0,
            code_font_size: 12.5,
            font: String::new(),
            code_font: String::new(),
            radius: 8.0,
            density: Density::Comfortable,
            group_by_project: false,
            palette_recent: Vec::new(),
            insight: BTreeSet::new(),
            insight_open: String::new(),
            finding: BTreeSet::new(),
        }
    }
}

impl Global for Settings {}

impl Settings {
    /// A missing or damaged file means defaults: settings must never stop the app from opening.
    pub fn load(cx: &mut App) {
        let stored = path().and_then(|path| std::fs::read_to_string(path).ok());
        let reduced = cx.reduce_motion();
        let settings = Self::parse(stored.as_deref().unwrap_or_default(), reduced);
        cx.set_global(Unsaved { saved: settings.clone(), ..Default::default() });
        cx.set_global(settings);
        // A change made just before closing would otherwise be lost to the save delay.
        cx.on_app_quit(|cx| {
            let unsaved = cx.global::<Unsaved>();
            if unsaved.waiting
                && let Some(path) = path()
                && let Err(error) = write(&path, &unsaved.saved, Self::get(cx))
            {
                tracing::warn!(%error, "settings were not saved");
            }
            async {}
        })
        .detach();
    }

    /// Reads a settings file, leaving out only the parts it cannot read.
    /// Motion follows the system's "reduce motion" until the user chooses.
    pub fn parse(text: &str, reduce_motion: bool) -> Self {
        let value = readable(decode(text), &|part| serde_json::from_value::<Self>(part).is_ok()).unwrap_or_default();
        let chose_motion = value.pointer("/effects/motion").is_some();
        let mut settings = serde_json::from_value::<Self>(value).unwrap_or_default();
        if !chose_motion {
            settings.effects.motion = !reduce_motion;
        }
        settings
    }

    pub fn overrides(&self, dark: bool) -> &BTreeMap<String, String> {
        if dark { &self.dark_colors } else { &self.light_colors }
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// Changes settings, repaints everything and saves in the background.
    pub fn change(cx: &mut App, edit: impl FnOnce(&mut Self)) {
        let mut next = Self::get(cx).clone();
        edit(&mut next);
        if next == *Self::get(cx) {
            return;
        }
        cx.set_global(next);
        cx.refresh_windows();
        if cfg!(test) {
            return;
        }
        let unsaved = cx.default_global::<Unsaved>();
        unsaved.generation += 1;
        unsaved.waiting = true;
        let generation = unsaved.generation;
        cx.spawn(async move |cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            cx.update(|cx| {
                if cx.global::<Unsaved>().generation != generation {
                    return;
                }
                Self::save(cx);
            });
        })
        .detach();
    }

    fn save(cx: &mut App) {
        let Some(path) = path() else { return };
        let (saved, settings) = (cx.global::<Unsaved>().saved.clone(), Self::get(cx).clone());
        let generation = cx.global::<Unsaved>().generation;
        let written = cx.background_executor().spawn(async move { (write(&path, &saved, &settings), path, settings) });
        cx.spawn(async move |cx| {
            let (written, path, settings) = written.await;
            cx.update(|cx| {
                let problem = match written {
                    Ok(()) => {
                        let unsaved = cx.global_mut::<Unsaved>();
                        unsaved.saved = settings;
                        unsaved.waiting = unsaved.generation != generation;
                        None
                    }
                    Err(error) => Some(format!("Could not save your settings to {}: {error}", path.display())),
                };
                if cx.default_global::<SaveProblem>().0 != problem {
                    cx.set_global(SaveProblem(problem));
                }
            });
        })
        .detach();
    }
}

/// Why the settings file could not be written the last time, for the window to show.
#[derive(Default)]
pub struct SaveProblem(pub Option<String>);

impl Global for SaveProblem {}

/// Long enough that dragging a slider writes the file once.
const SAVE_AFTER: Duration = Duration::from_millis(400);

#[derive(Default)]
struct Unsaved {
    generation: u64,
    waiting: bool,
    /// What this window last read from or wrote to the file.
    saved: Settings,
}

impl Global for Unsaved {}

fn decode(text: &str) -> Value {
    // Some Windows editors start a file with a byte order mark.
    serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default()
}

/// The parts of `value` that `reads` accepts, so one unknown choice does not cost all the others.
fn readable(value: Value, reads: &dyn Fn(Value) -> bool) -> Option<Value> {
    if reads(value.clone()) {
        return Some(value);
    }
    match value {
        Value::Object(map) => {
            let part = |(key, part): (String, Value)| {
                let kept = readable(part, &|part| reads(json!({ key.as_str(): part })))?;
                Some((key, kept))
            };
            let kept: Map<_, _> = map.into_iter().filter_map(part).collect();
            Some(Value::Object(kept.clone())).filter(|map| !kept.is_empty() && reads(map.clone()))
        }
        Value::Array(items) => {
            let kept = items.into_iter().filter_map(|item| readable(item, &|item| reads(json!([item]))));
            Some(Value::Array(kept.collect())).filter(|items| reads(items.clone()))
        }
        _ => None,
    }
}

/// Writes what changed since `saved` into the file, and leaves everything else there as it is:
/// another window or a newer version may have put it there.
fn write(path: &Path, saved: &Settings, settings: &Settings) -> std::io::Result<()> {
    let mut file = decode(&std::fs::read_to_string(path).unwrap_or_default());
    merge(&mut file, &serde_json::to_value(saved)?, &serde_json::to_value(settings)?);
    let text = serde_json::to_string_pretty(&file)?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // Swapped in whole, so a crash never leaves half a file. A link keeps pointing at its file.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let next = path.with_extension(format!("{}.new", std::process::id()));
    std::fs::write(&next, &text).and_then(|()| std::fs::rename(&next, &path)).or_else(|_| {
        let _ = std::fs::remove_file(&next);
        std::fs::write(&path, &text)
    })
}

fn merge(file: &mut Value, before: &Value, after: &Value) {
    let (Value::Object(before), Value::Object(after)) = (before, after) else {
        *file = after.clone();
        return;
    };
    if !file.is_object() {
        *file = Value::Object(Map::new());
    }
    let Some(file) = file.as_object_mut() else { return };
    file.retain(|key, _| !before.contains_key(key) || after.contains_key(key));
    for (key, value) in after {
        let known = before.get(key).unwrap_or(&Value::Null);
        if known != value {
            merge(file.entry(key.as_str()).or_insert(Value::Null), known, value);
        }
    }
}

/// Where the settings file lives.
pub fn path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("BANYANCODE_DESKTOP_SETTINGS") {
        return Some(path.into());
    }
    Some(dirs::config_dir()?.join("banyancode").join("native-desktop.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_a_file_from_an_older_version() {
        let old = r#"{"appearance":"dark","scheme":"tide","window":{"backdrop":"mica","translucency":0.4},
            "effects":{"motion":false,"voxel":true,"falling_leaves":false,"foliage":0.4},"recent":["C:\\a"],"gone_setting":true}"#;
        let settings = Settings::parse(old, false);
        assert_eq!(settings.scheme, "tide");
        assert_eq!(settings.window.backdrop, Backdrop::Mica);
        assert!(settings.window.see_chat);
        assert!(!settings.effects.motion);
        assert!(settings.notifications);
        assert_eq!((settings.font_size, settings.radius), (14.0, 8.0));
        assert!(settings.custom_schemes.is_empty());
    }

    #[test]
    fn motion_follows_the_system_until_chosen() {
        assert!(!Settings::parse("{}", true).effects.motion);
        assert!(Settings::parse("not json", false).effects.motion);
        assert!(Settings::parse(r#"{"effects":{"motion":true}}"#, true).effects.motion);
    }

    #[test]
    fn one_unreadable_value_does_not_reset_the_rest() {
        let newer = r##"{"scheme":"tide","font_size":"large","density":"cosy","custom_schemes":[{"name":"Mine"},{"name":7}],
            "window":{"backdrop":"acrylic","translucency":0.4},"dark_colors":{"bg":"#000000","text":null}}"##;
        let settings = Settings::parse(newer, false);
        assert_eq!((settings.scheme.as_str(), settings.font_size), ("tide", 14.0));
        assert_eq!((settings.window.backdrop, settings.window.translucency), (Backdrop::Off, 0.4));
        assert_eq!(settings.custom_schemes.iter().map(|own| own.name.as_str()).collect::<Vec<_>>(), ["Mine"]);
        assert_eq!(settings.dark_colors.keys().collect::<Vec<_>>(), ["bg"]);
        assert_eq!(Settings::parse("\u{feff}{\"scheme\":\"tide\"}", false).scheme, "tide");
    }

    #[test]
    fn saving_keeps_what_another_window_or_a_newer_version_wrote() {
        let folder = std::env::temp_dir().join(format!("banyan-settings-{}", std::process::id()));
        let path = folder.join("deep").join("s.json");
        let read = || std::fs::read_to_string(&path).unwrap();
        let saved = Settings::parse("", true);
        let one = Settings { scheme: "tide".into(), ..saved.clone() };
        write(&path, &saved, &one).unwrap();
        // Nobody chose about motion, so it still follows the system.
        assert!(Settings::parse(&read(), false).effects.motion);

        let two = Settings { font_size: 18.0, ..saved.clone() };
        write(&path, &saved, &two).unwrap();
        let both = Settings::parse(&read(), true);
        assert_eq!((both.scheme.as_str(), both.font_size), ("tide", 18.0));

        std::fs::write(&path, r##"{"window":{"backdrop":"acrylic"},"spare":1,"dark_colors":{"bg":"#000000"}}"##)
            .unwrap();
        let saved = Settings::parse(&read(), false);
        let mut next = saved.clone();
        next.dark_colors.clear();
        next.window.see_chat = false;
        write(&path, &saved, &next).unwrap();
        let expected = json!({ "window": { "backdrop": "acrylic", "see_chat": false }, "spare": 1, "dark_colors": {} });
        assert_eq!(decode(&read()), expected);
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
