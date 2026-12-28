//! What the user chose, kept in one small JSON file.

use std::collections::BTreeMap;
use std::path::PathBuf;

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
    /// Wind, travelling sap, sliding panels. Off means nothing moves by itself.
    pub motion: bool,
    /// Perspective and orbiting in the grove and the code map.
    pub three_d: bool,
    /// Draw the grove and the code map out of cubes.
    pub voxel: bool,
    pub falling_leaves: bool,
    /// Hanging roots, neighbouring trees and other decoration.
    pub scenery: bool,
    /// Share of the plain foliage to draw, 0.2 to 1.
    pub foliage: f32,
}

impl Default for Effects {
    fn default() -> Self {
        Self { motion: true, three_d: false, voxel: false, falling_leaves: true, scenery: true, foliage: 1.0 }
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
}

impl Default for WindowStyle {
    fn default() -> Self {
        Self { backdrop: Backdrop::Off, translucency: 0.25 }
    }
}

impl WindowStyle {
    pub fn surface_opacity(self) -> f32 {
        if self.backdrop == Backdrop::Off { 1.0 } else { 1.0 - self.translucency.clamp(0.0, 0.7) }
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
    /// Projects opened here, most recent first.
    pub recent: Vec<String>,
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
            recent: Vec::new(),
        }
    }
}

impl Global for Settings {}

impl Settings {
    /// A missing or damaged file means defaults: settings must never stop the app from opening.
    pub fn load(cx: &mut App) {
        let stored = path().and_then(|path| std::fs::read_to_string(path).ok());
        cx.set_global(stored.and_then(|text| serde_json::from_str::<Self>(&text).ok()).unwrap_or_default());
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
        cx.set_global(next.clone());
        cx.refresh_windows();
        if cfg!(test) {
            return;
        }
        cx.background_executor()
            .spawn(async move {
                let Some(path) = path() else { return };
                let saved = path
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(&path, serde_json::to_string_pretty(&next).unwrap_or_default()));
                if let Err(error) = saved {
                    tracing::warn!(%error, "settings were not saved");
                }
            })
            .detach();
    }
}

fn path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("BANYANCODE_DESKTOP_SETTINGS") {
        return Some(path.into());
    }
    Some(dirs::config_dir()?.join("banyancode").join("native-desktop.json"))
}
