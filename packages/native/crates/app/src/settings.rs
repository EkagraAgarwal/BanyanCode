//! What the user chose, kept in one small JSON file.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use gpui_kit::{App, Global, WindowBackgroundAppearance};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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
    /// Options of the optional features by key, see `own::FEATURES`.
    #[serde(deserialize_with = "lenient")]
    pub extras: BTreeMap<String, serde_json::Value>,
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
            extras: BTreeMap::new(),
        }
    }
}

impl Global for Settings {}

/// A damaged value costs only itself, not the whole file.
fn lenient<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(from: D) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

impl Settings {
    /// A missing file means defaults and a damaged one keeps what can be read: settings must never
    /// stop the app from opening.
    pub fn load(cx: &mut App) {
        let path = path();
        let stored = path.as_deref().and_then(|path| std::fs::read(path).ok()).unwrap_or_default();
        let (settings, whole) = Self::read(&stored, cx.reduce_motion());
        if let Some(path) = path.filter(|_| !whole) {
            // The next change writes the file again, so what could not be read would be gone.
            let copy = beside(&path, ".bak");
            match std::fs::copy(&path, &copy) {
                Ok(_) => tracing::warn!(copy = %copy.display(), "some settings could not be read, kept a copy"),
                Err(error) => tracing::warn!(%error, "some settings could not be read, and no copy was made"),
            }
        }
        cx.set_global(settings);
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

    #[cfg(test)]
    pub fn parse(text: &str, reduce_motion: bool) -> Self {
        Self::read(text.as_bytes(), reduce_motion).0
    }

    /// Reads a settings file and says whether all of it could be read. Motion follows the system's
    /// "reduce motion" until the user chooses.
    fn read(bytes: &[u8], reduce_motion: bool) -> (Self, bool) {
        // Editors on Windows may put a byte order mark in front.
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let text = String::from_utf8_lossy(bytes);
        let mut whole = matches!(text, Cow::Borrowed(_));
        let value = if text.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str::<Value>(&text).unwrap_or_else(|_| {
                whole = false;
                repaired(&text)
            })
        };
        let chose_motion = value.pointer("/effects/motion").is_some_and(Value::is_boolean);
        whole &= value.is_object() && value.get("extras").is_none_or(Value::is_object);
        let mut settings = match readable(&value) {
            Some(settings) => settings,
            None => {
                whole = false;
                let mut tree = serde_json::to_value(Self::default()).unwrap_or_default();
                mend(&mut tree, &mut String::new(), &value, &mut 2000);
                readable(&tree).unwrap_or_default()
            }
        };
        if !chose_motion {
            settings.effects.motion = !reduce_motion;
        }
        (settings, whole)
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
    let settings = crate::own::projects::for_file(settings);
    let saved = serde_json::to_vec_pretty(&settings).map_err(Into::into).and_then(|text| replace(&path, &text));
    if let Err(error) = saved {
        tracing::warn!(%error, "settings were not saved");
    }
}

/// Swaps the file in one step, so a crash or a full disk never leaves half of it behind.
fn replace(path: &Path, text: &[u8]) -> std::io::Result<()> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // Some people link the file to a folder they sync. The link has to stay.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let fresh = beside(&path, ".tmp");
    let mut file = std::fs::File::create(&fresh)?;
    file.write_all(text)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&fresh, &path).inspect_err(|_| {
        std::fs::remove_file(&fresh).ok();
    })
}

fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(ending);
    name.into()
}

/// The settings a value holds. A number too big for the app would turn into infinity, so it counts
/// as unreadable.
fn readable(value: &Value) -> Option<Settings> {
    let settings = Settings::deserialize(value).ok()?;
    let numbers = [
        settings.window.translucency,
        settings.chat_width,
        settings.font_size,
        settings.code_font_size,
        settings.radius,
    ];
    numbers.iter().all(|number| number.is_finite()).then_some(settings)
}

/// Puts `found` into `tree` at `at`, a JSON pointer. When the whole does not fit, each of its parts
/// is tried alone. `tries` bounds the work on a file full of junk.
fn mend(tree: &mut Value, at: &mut String, found: &Value, tries: &mut u32) {
    if *tries == 0 {
        return;
    }
    *tries -= 1;
    let Some(slot) = tree.pointer_mut(at) else { return };
    let before = std::mem::replace(slot, found.clone());
    if readable(tree).is_some() {
        return;
    }
    let Some(slot) = tree.pointer_mut(at) else { return };
    match found {
        Value::Object(fields) => {
            *slot = if before.is_object() { before.clone() } else { json!({}) };
            if readable(tree).is_none() {
                return put_back(tree, at, before);
            }
            for (key, value) in fields {
                let length = at.len();
                at.push('/');
                at.push_str(&key.replace('~', "~0").replace('/', "~1"));
                let known = tree.pointer(at).is_some();
                if !known && let Some(parent) = tree.pointer_mut(&at[..length]).and_then(Value::as_object_mut) {
                    parent.insert(key.clone(), Value::Null);
                }
                mend(tree, at, value, tries);
                // Nothing of a new field fitted.
                if !known
                    && tree.pointer(at).is_some_and(Value::is_null)
                    && let Some(parent) = tree.pointer_mut(&at[..length]).and_then(Value::as_object_mut)
                {
                    parent.remove(key);
                }
                at.truncate(length);
            }
        }
        Value::Array(items) => {
            *slot = json!([]);
            if readable(tree).is_none() {
                return put_back(tree, at, before);
            }
            for item in items {
                let length = at.len();
                let Some(list) = tree.pointer_mut(at).and_then(Value::as_array_mut) else { return };
                at.push_str(&format!("/{}", list.len()));
                list.push(Value::Null);
                mend(tree, at, item, tries);
                at.truncate(length);
                if let Some(list) = tree.pointer_mut(at).and_then(Value::as_array_mut)
                    && list.last().is_some_and(Value::is_null)
                {
                    list.pop();
                }
            }
        }
        _ => *slot = before,
    }
}

fn put_back(tree: &mut Value, at: &str, before: Value) {
    if let Some(slot) = tree.pointer_mut(at) {
        *slot = before;
    }
}

/// Reads as much as possible of text that is not JSON: words and numbers no JSON knows become null,
/// and a file that stops in the middle is closed after its last whole part.
fn repaired(text: &str) -> Value {
    let mut clean = String::with_capacity(text.len());
    let mut open: Vec<char> = Vec::new();
    // Where the text could end, and what would close it there.
    let mut ends: Vec<(usize, String)> = Vec::new();
    let closing = |open: &[char]| open.iter().rev().collect::<String>();
    let mut rest = text.chars().peekable();
    while let Some(letter) = rest.next() {
        match letter {
            '"' => {
                clean.push('"');
                let mut escaped = false;
                for letter in rest.by_ref() {
                    clean.push(letter);
                    if letter == '"' && !escaped {
                        break;
                    }
                    escaped = letter == '\\' && !escaped;
                }
            }
            '{' | '[' => {
                clean.push(letter);
                open.push(if letter == '{' { '}' } else { ']' });
                ends.push((clean.len(), closing(&open)));
            }
            '}' | ']' => {
                if open.last() != Some(&letter) {
                    break;
                }
                open.pop();
                clean.push(letter);
                ends.push((clean.len(), closing(&open)));
                if open.is_empty() {
                    break;
                }
            }
            ',' => {
                ends.push((clean.len(), closing(&open)));
                clean.push(letter);
            }
            ':' => clean.push(letter),
            letter if letter.is_whitespace() => clean.push(letter),
            letter => {
                let mut word = String::from(letter);
                while let Some(next) = rest.next_if(|next| !next.is_whitespace() && !"{}[],:\"".contains(*next)) {
                    word.push(next);
                }
                let known = serde_json::from_str::<Value>(&word).is_ok();
                clean.push_str(if known { &word } else { "null" });
            }
        }
        if open.len() > 100 {
            break;
        }
    }
    ends.push((clean.len(), closing(&open)));
    ends.iter()
        .rev()
        .take(200)
        .find_map(|(end, closing)| serde_json::from_str(&format!("{}{closing}", &clean[..*end])).ok())
        .unwrap_or_default()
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

    /// What survives of a file, and that the damage was noticed.
    fn survivors(text: &str) -> Settings {
        let (settings, whole) = Settings::read(text.as_bytes(), false);
        assert!(!whole, "should have been noticed: {text}");
        settings
    }

    #[test]
    fn one_wrong_field_costs_only_itself() {
        let settings = survivors(
            r##"{"appearance":"purple","scheme":"tide","radius":"big","font_size":16,"density":3,
            "window":{"backdrop":"mica","translucency":[1],"see_chat":false},
            "effects":{"motion":"yes","three_d":false},"show_chat":false,
            "dark_colors":{"bg":7,"text":"#ffffff"},"recent":["a",5,"b"],
            "custom_schemes":[{"name":"Mine","dark":{"bg":"#000000","line":null}},"junk",{"name":4}],
            "extras":{"focus":{"on":true}}}"##,
        );
        let fallback = Settings::default();
        assert_eq!((settings.appearance, settings.radius), (fallback.appearance, fallback.radius));
        assert_eq!((settings.scheme.as_str(), settings.font_size, settings.density), ("tide", 16.0, fallback.density));
        assert_eq!((settings.window.backdrop, settings.window.see_chat), (Backdrop::Mica, false));
        assert_eq!(settings.window.translucency, fallback.window.translucency);
        assert!(settings.effects.motion && !settings.effects.three_d && !settings.show_chat);
        assert_eq!(settings.dark_colors.into_iter().collect::<Vec<_>>(), [("text".to_owned(), "#ffffff".to_owned())]);
        assert_eq!(settings.recent, ["a", "b"]);
        assert_eq!(settings.custom_schemes[0].name, "Mine");
        assert_eq!(settings.custom_schemes[0].dark.len(), 1);
        assert_eq!(settings.extras["focus"]["on"], true);
    }

    #[test]
    fn a_file_cut_off_anywhere_keeps_what_came_before() {
        let full = serde_json::to_string_pretty(&Settings {
            appearance: Appearance::Dark,
            scheme: "tide".into(),
            recent: vec!["C:\\a \"b\"".into(), "/home/é".into()],
            radius: 3.0,
            ..Settings::default()
        })
        .unwrap();
        for end in 1..full.len() - 1 {
            let (settings, whole) = Settings::read(&full.as_bytes()[..end], false);
            assert!(!whole, "cut at {end}");
            if end > full.find("\"dark_colors\"").unwrap() {
                assert_eq!((settings.appearance, settings.scheme.as_str()), (Appearance::Dark, "tide"), "cut at {end}");
            }
            if end > full.find("\"density\"").unwrap() {
                assert_eq!(settings.radius, 3.0, "cut at {end}");
            }
        }
        assert!(Settings::read(full.as_bytes(), false).1);
    }

    #[test]
    fn numbers_that_are_none_cost_only_themselves() {
        for number in ["NaN", "-Infinity", "1e999", "1e300", "-1e300", "null", "0x10", "tru", "\"12\"", "{}", "[[[]]]"]
        {
            let settings = survivors(&format!(r#"{{"scheme":"tide","font_size":{number},"radius":2}}"#));
            assert_eq!(
                (settings.font_size, settings.radius, settings.scheme.as_str()),
                (14.0, 2.0, "tide"),
                "{number}"
            );
        }
    }

    #[test]
    fn junk_of_any_shape_opens_with_defaults() {
        let deep = format!("{{\"window\":{}1{}", "[".repeat(5000), "]".repeat(5000));
        let nested = format!("{{\"window\":{}1{}}}", "{\"a\":".repeat(90), "}".repeat(90));
        let long = format!("{{\"recent\":[{}1]}}", "7,".repeat(20_000));
        for text in ["not json", "null", "7", "[]", "{", "\"", "}{", "{\"a\"", "\0\0\0", ",,,", &deep, &long] {
            assert_eq!(survivors(text), Settings::default());
        }
        // Fields nobody knows are ignored, as before.
        assert_eq!(Settings::parse(&nested, false), Settings::default());
        for text in ["", " \n"] {
            assert!(Settings::read(text.as_bytes(), false).1);
        }
    }

    #[test]
    fn odd_encodings_are_read() {
        let mut marked = b"\xef\xbb\xbf".to_vec();
        marked.extend(br#"{"scheme":"tide"}"#);
        let (settings, whole) = Settings::read(&marked, false);
        assert!(whole && settings.scheme == "tide");
        let (settings, whole) = Settings::read(b"{\"font\":\"\xff\",\"scheme\":\"tide\"}", false);
        assert!(!whole && settings.scheme == "tide");
    }

    #[test]
    fn every_setting_survives_the_file() {
        let mut settings = Settings { radius: 3.3, font: "Inter".into(), chat_width: 512.7, ..Settings::default() };
        settings.window.translucency = 0.37;
        settings.dark_colors.insert("bg".into(), "#010203".into());
        settings.custom_schemes.push(CustomScheme { name: "a/b~c".into(), ..Default::default() });
        settings.extras.insert("x/y".into(), json!({ "on": true }));
        let text = serde_json::to_string_pretty(&settings).unwrap();
        let (read, whole) = Settings::read(text.as_bytes(), false);
        assert!(whole);
        assert_eq!(read, settings);
    }

    #[test]
    fn the_file_is_swapped_in_one_step() {
        let folder = std::env::temp_dir().join(format!("banyan-settings-{}", std::process::id()));
        let path = folder.join("deeper").join("settings.json");
        replace(&path, b"one").unwrap();
        replace(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert!(!beside(&path, ".tmp").exists());
        #[cfg(unix)]
        {
            let link = folder.join("link.json");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            replace(&link, b"three").unwrap();
            assert!(link.is_symlink());
            assert_eq!(std::fs::read(&path).unwrap(), b"three");
        }
        std::fs::remove_dir_all(folder).ok();
    }
}
