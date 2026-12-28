//! What the user chose, kept in one small JSON file.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::base::{ReduceMotionPreference, apply_system_reduce_motion, set_reduce_motion_preference};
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

/// Help for people who see less well. Everything is off or neutral until asked for.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Access {
    /// Moves the lightness of colours that are hard to read just far enough, in any scheme.
    pub readable_colors: bool,
    /// Status marks differ in shape as well as colour.
    pub shapes: bool,
    /// Size of the whole interface in percent, on top of the font sizes.
    pub zoom: f32,
}

impl Default for Access {
    fn default() -> Self {
        Self { readable_colors: false, shapes: false, zoom: 100.0 }
    }
}

impl Access {
    const ZOOM: [f32; 7] = [100.0, 110.0, 125.0, 140.0, 160.0, 180.0, 200.0];

    pub fn scale(self) -> f32 {
        // A damaged file may hold anything, and text without a size cannot be drawn.
        if self.zoom.is_finite() { self.zoom.clamp(100.0, 200.0) / 100.0 } else { 1.0 }
    }

    pub fn zoom_in(&mut self) {
        let now = self.scale() * 100.0;
        self.zoom = Self::ZOOM.into_iter().find(|step| *step > now + 0.5).unwrap_or(200.0);
    }

    pub fn zoom_out(&mut self) {
        let now = self.scale() * 100.0;
        self.zoom = Self::ZOOM.into_iter().rev().find(|step| *step < now - 0.5).unwrap_or(100.0);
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
    pub access: Access,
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
    /// The user picked the motion switch, so it no longer follows the system.
    #[serde(skip)]
    pub motion_chosen: bool,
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
            access: Access::default(),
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
            motion_chosen: false,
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
        let mut settings = serde_json::from_value::<Self>(value).unwrap_or_default();
        settings.motion_chosen = chose_motion;
        if !chose_motion {
            settings.effects.motion = !reduce_motion;
        }
        settings
    }

    /// The file's text. Motion is left out while it follows the system, or the first save would freeze it.
    fn to_json(&self) -> String {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        if !self.motion_chosen
            && let Some(effects) = value.get_mut("effects").and_then(|effects| effects.as_object_mut())
        {
            effects.remove("motion");
        }
        serde_json::to_string_pretty(&value).unwrap_or_default()
    }

    /// Hands the motion switch to the component kit, whose dialogs, notes and menus read their own flag.
    pub fn apply_motion(cx: &mut App) {
        let settings = Self::get(cx);
        let still = settings.motion_chosen && !settings.effects.motion;
        let preference = if still { ReduceMotionPreference::Reduce } else { ReduceMotionPreference::System };
        set_reduce_motion_preference(preference, cx);
    }

    /// The system's "reduce motion" changed and the user never touched the switch here.
    pub fn motion_is_stale(cx: &App) -> bool {
        let settings = Self::get(cx);
        !settings.motion_chosen && settings.effects.motion == cx.reduce_motion()
    }

    pub fn follow_motion(cx: &mut App) {
        if Self::motion_is_stale(cx) {
            let mut next = Self::get(cx).clone();
            next.effects.motion = !cx.reduce_motion();
            cx.set_global(next);
            cx.refresh_windows();
        }
    }

    /// Windows and macOS tell nobody about a change, so it is asked for when the window comes back.
    pub fn ask_motion(cx: &mut App) {
        apply_system_reduce_motion(cx);
        Self::follow_motion(cx);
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
        next.motion_chosen |= next.effects.motion != Self::get(cx).effects.motion;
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
    let saved =
        path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, settings.to_json()));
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
    fn zoom_steps_up_and_down_and_survives_junk() {
        let mut access = Access::default();
        assert_eq!(access.scale(), 1.0);
        access.zoom_out();
        assert_eq!(access.zoom, 100.0);
        for _ in 0..9 {
            access.zoom_in();
        }
        assert_eq!(access.scale(), 2.0);
        access.zoom_out();
        assert_eq!(access.zoom, 180.0);
        assert_eq!(Access { zoom: f32::NAN, ..access }.scale(), 1.0);
        assert_eq!(Settings::parse(r#"{"access":{"zoom":9000}}"#, false).access.scale(), 2.0);
    }

    #[test]
    fn motion_follows_the_system_until_chosen() {
        assert!(!Settings::parse("{}", true).effects.motion);
        assert!(Settings::parse("not json", false).effects.motion);
        assert!(Settings::parse(r#"{"effects":{"motion":true}}"#, true).effects.motion);
    }
    #[test]
    fn saving_does_not_choose_motion_for_the_user() {
        let saved = Settings::parse("{}", true).to_json();
        assert!(Settings::parse(&saved, false).effects.motion);
        let mut chosen = Settings::parse(&saved, true);
        chosen.effects.motion = true;
        chosen.motion_chosen = true;
        assert!(Settings::parse(&chosen.to_json(), true).effects.motion);
    }
}
