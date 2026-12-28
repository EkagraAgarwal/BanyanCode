//! What the user chose, kept in one small JSON file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::{App, Global, WindowBackgroundAppearance};
use serde::{Deserialize, Serialize};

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
    Roomy,
}

impl Density {
    pub const ALL: [(Self, &'static str); 3] =
        [(Self::Compact, "Compact"), (Self::Comfortable, "Comfortable"), (Self::Roomy, "Roomy")];

    /// A row height designed for comfortable spacing, tightened or loosened when asked.
    pub fn row(self, comfortable: f32) -> f32 {
        match self {
            Self::Compact => (comfortable * 0.84).round(),
            Self::Comfortable => comfortable,
            Self::Roomy => (comfortable * 1.2).round(),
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
    /// Optional polish the user turned on, see `polish::Switch`.
    pub polish: BTreeSet<String>,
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
            polish: BTreeSet::new(),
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
        }
    }
}

impl Global for Settings {}

impl Settings {
    /// A missing or damaged file means defaults: settings must never stop the app from opening.
    pub fn load(cx: &mut App) {
        let stored = path().and_then(|path| std::fs::read_to_string(path).ok());
        let reduced = cx.reduce_motion();
        cx.set_global(Self::parse(stored.as_deref().unwrap_or_default(), reduced));
        cx.set_global(Unsaved::default());
        // A change made just before closing would otherwise be lost to the save delay.
        cx.on_app_quit(|cx| {
            if cx.global::<Unsaved>().waiting {
                write(Self::get(cx));
            }
            async {}
        })
        .detach();
    }

    /// Reads a settings file. Motion follows the system's "reduce motion" until the user chooses.
    pub fn parse(text: &str, reduce_motion: bool) -> Self {
        let value = serde_json::from_str::<serde_json::Value>(text).unwrap_or_default();
        let chose_motion = value.pointer("/effects/motion").is_some();
        let mut settings = serde_json::from_value::<Self>(value.clone()).unwrap_or_else(|_| Self::readable(value));
        if !chose_motion {
            settings.effects.motion = !reduce_motion;
        }
        settings
    }

    /// One value this version does not know must not cost the user every other setting.
    fn readable(value: serde_json::Value) -> Self {
        let serde_json::Value::Object(mut fields) = value else { return Self::default() };
        fields.retain(|name, value| {
            let alone = serde_json::Map::from_iter([(name.clone(), value.clone())]);
            serde_json::from_value::<Self>(alone.into()).is_ok()
        });
        serde_json::from_value(fields.into()).unwrap_or_default()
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
                cx.global_mut::<Unsaved>().waiting = false;
                let settings = Self::get(cx).clone();
                cx.background_executor().spawn(async move { write(&settings) }).detach();
            });
        })
        .detach();
    }
}

/// Long enough that dragging a slider writes the file once.
const SAVE_AFTER: Duration = Duration::from_millis(400);

#[derive(Default)]
struct Unsaved {
    generation: u64,
    waiting: bool,
}

impl Global for Unsaved {}

fn write(settings: &Settings) {
    let Some(path) = path() else { return };
    let saved = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, serde_json::to_string_pretty(settings).unwrap_or_default()));
    if let Err(error) = saved {
        tracing::warn!(%error, "settings were not saved");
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
    fn a_value_from_a_later_version_costs_only_itself() {
        let text = r#"{"scheme":"tide","density":"airy","font_size":"big","effects":{"motion":false},"radius":4}"#;
        let settings = Settings::parse(text, false);
        assert_eq!((settings.scheme.as_str(), settings.radius), ("tide", 4.0));
        assert!(!settings.effects.motion);
        assert_eq!((settings.density, settings.font_size), (Density::Comfortable, 14.0));
        assert_eq!(Settings::parse("[1]", false), Settings::default());
    }

    #[test]
    fn every_density_is_kept_and_orders_the_rows() {
        for (density, name) in Density::ALL {
            let text = format!(r#"{{"density":"{}"}}"#, name.to_lowercase());
            let settings = Settings::parse(&text, false);
            assert_eq!(settings.density, density);
            assert_eq!(Settings::parse(&serde_json::to_string(&settings).unwrap(), false).density, density);
        }
        assert_eq!(Settings::parse(r#"{"radius":4}"#, false).density, Density::Comfortable);
        let heights = Density::ALL.map(|(density, _)| density.row(50.0));
        assert_eq!(heights, [42.0, 50.0, 60.0]);
    }

    #[test]
    fn motion_follows_the_system_until_chosen() {
        assert!(!Settings::parse("{}", true).effects.motion);
        assert!(Settings::parse("not json", false).effects.motion);
        assert!(Settings::parse(r#"{"effects":{"motion":true}}"#, true).effects.motion);
    }
}
