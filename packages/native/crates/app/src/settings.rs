//! What the user chose, kept in one small JSON file.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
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
    /// Which tree generator the grove uses.
    pub tree_shape: TreeShape,
    /// Colours for the tree and its islands.
    pub tree_colours: TreeColours,
    /// Where island names show.
    pub tree_names: TreeNames,
    /// The waterfall runs faster the more subagents are working.
    pub water_follows: bool,
    /// The tree slowly turns while agents work.
    pub turning: bool,
    /// Optional seasonal palette over the tree.
    pub tree_season: TreeSeason,
    /// Warmer mornings and evenings and a cooler, darker night.
    pub day_night: bool,
    /// Small decorative animals on the islands.
    pub animals: bool,
}

impl Default for Effects {
    fn default() -> Self {
        Self {
            motion: true,
            three_d: true,
            tree_shape: TreeShape::Banyan,
            tree_colours: TreeColours::DeepForest,
            tree_names: TreeNames::Under,
            water_follows: false,
            turning: false,
            tree_season: TreeSeason::Off,
            day_night: false,
            animals: false,
        }
    }
}

/// Which tree the lead and each subagent gets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TreeShape {
    #[default]
    Banyan,
    Layered,
}

/// Colours for the tree and its islands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TreeColours {
    #[default]
    DeepForest,
    DarkGrass,
    LightGrass,
    Golden,
    Moss,
    Scheme,
}

/// Seasonal colours for the tree. Dates use the northern calendar by month.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TreeSeason {
    #[default]
    Off,
    /// Northern meteorological seasons, by month.
    Date,
    Spring,
    Summer,
    Autumn,
    Winter,
}

/// Where island names show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TreeNames {
    /// Plain text under each island, dimmed or hidden when the island is covered.
    #[default]
    Under,
    /// Only the clicked island, and the one being pointed at.
    Click,
    Never,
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

/// How long a session stays out of the Archive group. This only decides
/// where the sessions list shows a session; it never archives on the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArchiveAfter {
    #[default]
    SevenDays,
    ThirtyDays,
    Never,
}

impl ArchiveAfter {
    pub const ALL: [(Self, &'static str); 3] =
        [(Self::SevenDays, "7 days"), (Self::ThirtyDays, "30 days"), (Self::Never, "Never")];

    /// Sessions last used longer ago than this belong to the Archive group.
    pub fn days(self) -> Option<f64> {
        match self {
            Self::SevenDays => Some(7.0),
            Self::ThirtyDays => Some(30.0),
            Self::Never => None,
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

/// One saved code map view: where the camera was, what was picked, and which links counted.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapView {
    pub name: String,
    /// Camera centre in world units.
    pub focus: [f32; 3],
    pub zoom: f32,
    pub yaw: f32,
    pub pitch: f32,
    /// Path of the selected file, relative to the project folder.
    pub selected: Option<String>,
    pub breaks_on: bool,
    pub lines_on: bool,
    /// Names of the link kinds that counted: imports, calls, tests, references.
    pub kinds: Vec<String>,
}

impl MapView {
    /// A saved view with a number too big to use counts as unreadable, so parsing drops it.
    pub fn finite(&self) -> bool {
        [self.focus[0], self.focus[1], self.focus[2], self.zoom, self.yaw, self.pitch]
            .iter()
            .all(|number| number.is_finite())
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
    /// Height of the open timeline. Folding it keeps this for when it opens again.
    pub timeline_height: f32,
    pub timeline_folded: bool,
    pub chat_width: f32,
    /// Reasoning is folded unless the user wants to read along.
    pub expand_reasoning: bool,
    /// The chat shows only the assistant's words and the turn summaries.
    pub focus_reading: bool,
    /// The whole chat as a slim strip beside it, in place of the scroll bar.
    pub chat_strip: bool,
    /// Tell me through the system when an agent finishes or needs me and the window is not in front.
    pub notifications: bool,
    /// Install new versions while the app runs. Only an app from the Windows setup program can.
    pub auto_update: bool,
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
    /// Move sessions to the Archive group of the sessions list after this long.
    pub archive_after: ArchiveAfter,
    /// Sessions list groups whose fold differs from their default: day and
    /// project groups start open, tool and archive groups start folded.
    /// Empty means those defaults.
    pub folded_groups: BTreeSet<String>,
    /// Palette entries chosen lately, most recent first.
    pub palette_recent: Vec<String>,
    /// Insight lenses the user turned on, by id. All are off at first.
    pub insight: BTreeSet<String>,
    pub insight_open: String,
    /// Ids of the finding features that are switched on, see `views::find::FEATURES`.
    pub finding: BTreeSet<String>,
    /// Options of the optional features by key, see `own::FEATURES`.
    #[serde(deserialize_with = "lenient")]
    pub extras: BTreeMap<String, serde_json::Value>,
    /// Saved code map views by project folder, newest last.
    #[serde(deserialize_with = "lenient_views")]
    pub map_views: BTreeMap<String, Vec<MapView>>,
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
            timeline_height: 188.0,
            timeline_folded: false,
            chat_width: 440.0,
            expand_reasoning: false,
            focus_reading: false,
            chat_strip: true,
            notifications: true,
            auto_update: true,
            recent: Vec::new(),
            custom_schemes: Vec::new(),
            font_size: 14.0,
            code_font_size: 12.5,
            font: String::new(),
            code_font: String::new(),
            radius: 4.0,
            density: Density::Comfortable,
            group_by_project: false,
            archive_after: ArchiveAfter::default(),
            folded_groups: BTreeSet::new(),
            palette_recent: Vec::new(),
            insight: BTreeSet::new(),
            insight_open: String::new(),
            finding: BTreeSet::new(),
            extras: BTreeMap::new(),
            map_views: BTreeMap::new(),
        }
    }
}

impl Global for Settings {}

/// A damaged value costs only itself, not the whole file.
fn lenient<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(from: D) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// The saved views a value holds, and whether it held nothing unreadable: a view that cannot be
/// read, or has a number too big to use, costs only itself, and so does a folder that is no list.
fn read_views(value: &Value) -> (BTreeMap<String, Vec<MapView>>, bool) {
    let mut kept: BTreeMap<String, Vec<MapView>> = BTreeMap::new();
    let mut clean = true;
    let Value::Object(folders) = value else { return (kept, false) };
    for (folder, list) in folders {
        let Value::Array(list) = list else {
            clean = false;
            continue;
        };
        let mut views = Vec::new();
        for view in list {
            match serde_json::from_value::<MapView>(view.clone()) {
                Ok(view) if view.finite() => views.push(view),
                _ => clean = false,
            }
        }
        if !views.is_empty() {
            kept.insert(folder.clone(), views);
        }
    }
    (kept, clean)
}

/// The map views in a file, keeping the readable ones: see `read_views`.
fn lenient_views<'de, D: serde::Deserializer<'de>>(from: D) -> Result<BTreeMap<String, Vec<MapView>>, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(read_views(&value).0)
}

impl Settings {
    /// A missing file means defaults and a damaged one keeps what can be read: settings must never
    /// stop the app from opening.
    pub fn load(cx: &mut App) {
        let file = path();
        let stored = file.as_deref().map(read_some).unwrap_or_default();
        let (settings, whole) = Self::read(&stored, cx.reduce_motion());
        let small = file
            .as_deref()
            .and_then(|path| std::fs::metadata(path).ok())
            .is_none_or(|meta| meta.len() as usize <= LARGEST_SETTINGS);
        if let Some(path) = file.clone().filter(|_| !whole && small) {
            // The next change writes the file again, so what could not be read would be gone.
            let copy = beside(&path, ".bak");
            match std::fs::copy(&path, &copy) {
                Ok(_) => tracing::warn!(copy = %copy.display(), "some settings could not be read, kept a copy"),
                Err(error) => tracing::warn!(%error, "some settings could not be read, and no copy was made"),
            }
        }
        cx.set_global(Unsaved { saved: on_disk(&settings, whole), ..Default::default() });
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

    #[cfg(test)]
    pub fn parse(text: &str, reduce_motion: bool) -> Self {
        Self::read(text.as_bytes(), reduce_motion).0
    }

    /// Reads a settings file and says whether all of it could be read. Motion follows the system's
    /// "reduce motion" until the user chooses.
    fn read(bytes: &[u8], reduce_motion: bool) -> (Self, bool) {
        // Editors on Windows may put a byte order mark in front.
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        if bytes.len() > LARGEST_SETTINGS {
            let mut settings = Self::default();
            settings.effects.motion = !reduce_motion;
            return (settings, false);
        }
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
        whole &= value.is_object()
            && value.get("extras").is_none_or(Value::is_object)
            && value.get("map_views").is_none_or(|views| read_views(views).1);
        let mut settings = match readable(&value) {
            Some(settings) => settings,
            None => {
                whole = false;
                let mut left = 2000;
                prune(value.clone(), &|part| readable(part).is_some(), &mut left)
                    .and_then(|kept| readable(&kept))
                    .unwrap_or_else(|| {
                        let mut tree = serde_json::to_value(Self::default()).unwrap_or_default();
                        mend(&mut tree, &mut String::new(), &value, &mut 2000);
                        readable(&tree).unwrap_or_default()
                    })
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

    /// Whether the sessions list group `key` is folded, given the fold it
    /// starts with. `folded_groups` holds only groups moved away from that.
    pub fn group_folded(&self, key: &str, default_folded: bool) -> bool {
        default_folded ^ self.folded_groups.contains(key)
    }

    /// Sets one sessions list group's fold, forgetting the move when it
    /// matches the group's default again.
    pub fn set_group_folded(&mut self, key: &str, folded: bool, default_folded: bool) {
        if folded == default_folded {
            self.folded_groups.remove(key);
        } else {
            self.folded_groups.insert(key.to_owned());
        }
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
/// A settings file larger than this is not read. It is bigger than any file this app writes.
const LARGEST_SETTINGS: usize = 8 * 1024 * 1024;

#[derive(Default)]
struct Unsaved {
    generation: u64,
    waiting: bool,
    /// What this window last read from or wrote to the file.
    saved: Settings,
}

impl Global for Unsaved {}

/// What the next save may leave out because the file has it. A damaged file may be read as empty
/// by then, so everything rescued from it has to be written again.
fn on_disk(settings: &Settings, whole: bool) -> Settings {
    if whole { settings.clone() } else { Settings::default() }
}

fn decode(text: &str) -> Value {
    // Some Windows editors start a file with a byte order mark.
    serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default()
}

/// The first bytes of a file, at most one past the largest settings file this app reads.
fn read_some(path: &Path) -> Vec<u8> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    let _ = std::fs::File::open(path).map(|file| file.take((LARGEST_SETTINGS + 1) as u64).read_to_end(&mut bytes));
    bytes
}

/// Writes what changed since `saved` into the file, and leaves everything else there as it is:
/// another window or a newer version may have put it there.
fn write(path: &Path, saved: &Settings, settings: &Settings) -> std::io::Result<()> {
    let mut file = decode(&String::from_utf8_lossy(&read_some(path)));
    merge(&mut file, &serde_json::to_value(saved)?, &serde_json::to_value(settings)?);
    let text = serde_json::to_string_pretty(&file)?;
    replace(path, text.as_bytes())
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

/// Swaps the file in one step, so a crash or a full disk never leaves half of it behind.
/// The copy being replaced stays beside it as `.bak`. On Windows a rename will not land on a
/// file that is already there, so the old one is set aside (it is the `.bak`) and put back if
/// the swap then fails.
fn replace(path: &Path, text: &[u8]) -> std::io::Result<()> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // Some people link the file to a folder they sync. The link has to stay.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let fresh = beside(&path, &format!(".tmp{}", std::process::id()));
    let written = (|| {
        let mut file = std::fs::File::create(&fresh)?;
        file.write_all(text)?;
        file.sync_all()?;
        drop(file);
        if path.exists() {
            let _ = std::fs::copy(&path, beside(&path, ".bak"));
        }
        std::fs::rename(&fresh, &path).or_else(|_| {
            std::fs::remove_file(&path)?;
            std::fs::rename(&fresh, &path)
        })
    })();
    written.inspect_err(|_| {
        let _ = std::fs::remove_file(&fresh);
        if !path.exists() {
            let _ = std::fs::copy(beside(&path, ".bak"), &path);
        }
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
        settings.timeline_height,
        settings.font_size,
        settings.code_font_size,
        settings.radius,
    ];
    let views_finite = settings.map_views.values().flat_map(|views| views.iter()).all(MapView::finite);
    (numbers.iter().all(|number| number.is_finite()) && views_finite).then_some(settings)
}

/// The parts of `value` that `reads` accepts, so one unreadable choice does not cost all the
/// others: a bad array entry is dropped, not kept as an empty one. `left` bounds the work.
fn prune(value: Value, reads: &dyn Fn(&Value) -> bool, left: &mut usize) -> Option<Value> {
    if *left == 0 {
        return None;
    }
    *left -= 1;
    if reads(&value) {
        return Some(value);
    }
    match value {
        Value::Object(map) => {
            let part = |(key, part): (String, Value)| {
                let kept = prune(part, &|part| reads(&json!({ key.as_str(): part })), left)?;
                Some((key, kept))
            };
            let kept: Map<_, _> = map.into_iter().filter_map(part).collect();
            (!kept.is_empty()).then(|| Value::Object(kept)).filter(|kept| reads(kept))
        }
        Value::Array(items) => {
            let kept: Vec<_> =
                items.into_iter().filter_map(|item| prune(item, &|part| reads(&json!([part])), left)).collect();
            Some(Value::Array(kept)).filter(|kept| reads(kept))
        }
        _ => None,
    }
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
        assert_eq!(settings.effects.tree_shape, TreeShape::Banyan);
        assert!(!settings.effects.water_follows);
        assert!(settings.notifications);
        assert_eq!((settings.font_size, settings.radius), (14.0, 4.0));
        assert_eq!(Settings::parse(r#"{"radius":9.0}"#, false).radius, 9.0);
        assert!(settings.custom_schemes.is_empty());
    }

    #[test]
    fn map_views_default_empty_and_a_bad_entry_costs_only_itself() {
        assert!(Settings::parse("{}", false).map_views.is_empty());
        let text = r#"{"map_views":{"/work/harbor":[
            {"name":"Session","focus":[1.0,2.0,3.0],"zoom":40.0,"yaw":0.5,"pitch":0.8,
             "selected":"src/session.ts","breaks_on":true,"lines_on":true,"kinds":["imports","calls"]},
            {"name":7,"zoom":40.0},
            {"name":"Huge","zoom":1e999,"yaw":0.0,"pitch":0.8},
            {"name":"Later","focus":[0.0,0.0,0.0],"zoom":10.0,"yaw":0.0,"pitch":0.8,
             "selected":null,"breaks_on":false,"lines_on":false,"kinds":[]}
        ],"/work/other":"not views"}}"#;
        let settings = Settings::parse(text, false);
        let views = &settings.map_views["/work/harbor"];
        assert_eq!(views.len(), 2, "{settings:?}");
        assert_eq!(views[0].name, "Session");
        assert_eq!(views[0].selected.as_deref(), Some("src/session.ts"));
        assert_eq!(views[0].kinds, ["imports", "calls"]);
        assert!(views[0].breaks_on && views[0].lines_on);
        assert_eq!(views[1].name, "Later");
        assert!(!settings.map_views.contains_key("/work/other"));
    }

    #[test]
    fn tree_extras_default_off_and_old_files_keep_them_off() {
        let defaults = Settings::default();
        assert_eq!(defaults.effects.tree_season, TreeSeason::Off);
        assert!(!defaults.effects.day_night);
        assert!(!defaults.effects.animals);
        let old = r#"{"effects":{"tree_shape":"layered","tree_colours":"golden"}}"#;
        let loaded = Settings::parse(old, false);
        assert_eq!(loaded.effects.tree_shape, TreeShape::Layered);
        assert_eq!(loaded.effects.tree_colours, TreeColours::Golden);
        assert_eq!(loaded.effects.tree_season, TreeSeason::Off);
        assert!(!loaded.effects.day_night);
        assert!(!loaded.effects.animals);
    }

    #[test]
    fn tree_season_reads_choices_and_unknowns_fall_back_off() {
        let choices = [
            ("off", TreeSeason::Off),
            ("date", TreeSeason::Date),
            ("spring", TreeSeason::Spring),
            ("summer", TreeSeason::Summer),
            ("autumn", TreeSeason::Autumn),
            ("winter", TreeSeason::Winter),
        ];
        for (text, season) in choices {
            let text = format!(r#"{{"effects":{{"tree_season":"{text}","day_night":true,"animals":true}}}}"#);
            let settings = Settings::parse(&text, false);
            assert_eq!(settings.effects.tree_season, season, "{text}");
            assert!(settings.effects.day_night && settings.effects.animals, "{text}");
        }
        let settings =
            Settings::parse(r#"{"effects":{"tree_season":"monsoon","day_night":true,"animals":false}}"#, false);
        assert_eq!(settings.effects.tree_season, TreeSeason::Off);
        assert!(settings.effects.day_night && !settings.effects.animals);
    }

    #[test]
    fn archive_after_defaults_to_seven_days_and_reads_the_choices() {
        assert_eq!(Settings::default().archive_after, ArchiveAfter::SevenDays);
        assert_eq!(Settings::parse("{}", false).archive_after.days(), Some(7.0));
        assert_eq!(Settings::parse(r#"{"archive_after":"thirty-days"}"#, false).archive_after.days(), Some(30.0));
        assert_eq!(Settings::parse(r#"{"archive_after":"never"}"#, false).archive_after.days(), None);
        assert_eq!(survivors(r#"{"archive_after":"whenever"}"#).archive_after, ArchiveAfter::SevenDays);
    }

    #[test]
    fn folded_groups_remember_only_moves_away_from_the_default() {
        let mut settings = Settings::default();
        assert!(!settings.group_folded("today", false));
        assert!(settings.group_folded("tool:claude-code", true));
        settings.set_group_folded("today", true, false);
        settings.set_group_folded("tool:claude-code", false, true);
        assert!(settings.group_folded("today", false));
        assert!(!settings.group_folded("tool:claude-code", true));
        assert_eq!(settings.folded_groups.len(), 2);
        settings.set_group_folded("today", false, false);
        assert!(!settings.group_folded("today", false));
        assert_eq!(settings.folded_groups, BTreeSet::from(["tool:claude-code".to_owned()]));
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
        assert_eq!(
            std::fs::read(beside(&path, ".bak")).unwrap(),
            br##"{"window":{"backdrop":"acrylic"},"spare":1,"dark_colors":{"bg":"#000000"}}"##
        );
        std::fs::remove_dir_all(folder).unwrap();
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
    fn a_change_after_damage_keeps_what_was_rescued() {
        let folder = std::env::temp_dir().join(format!("banyan-settings-rescue-{}", std::process::id()));
        let path = folder.join("settings.json");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&path, r#"{"scheme":"tide","radius":2,"font_size":1"#).unwrap();
        let (rescued, whole) = Settings::read(&read_some(&path), false);
        assert!(!whole);
        let next = Settings { show_chat: false, ..rescued.clone() };
        write(&path, &on_disk(&rescued, whole), &next).unwrap();
        let (read, whole) = Settings::read(&read_some(&path), false);
        assert!(whole);
        assert_eq!((read.scheme.as_str(), read.radius, read.show_chat), ("tide", 2.0, false));
        std::fs::remove_dir_all(folder).unwrap();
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
        let folder = std::env::temp_dir().join(format!("banyan-settings-replace-{}", std::process::id()));
        let path = folder.join("deeper").join("settings.json");
        replace(&path, b"one").unwrap();
        replace(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(std::fs::read(beside(&path, ".bak")).unwrap(), b"one");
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
