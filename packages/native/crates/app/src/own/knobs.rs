//! One table that describes every setting, so features can list, change and compare settings in
//! words. Values are addressed by path in the settings file.
#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::FEATURES;
use crate::settings::{CustomScheme, Settings};
use crate::theme::{ROLES, SCHEMES};

pub struct Knob {
    /// Where it lives in the settings file, with dots between the parts.
    pub path: &'static str,
    pub label: &'static str,
    /// The page of the settings window it is on.
    pub page: &'static str,
    /// What else people call it.
    pub words: &'static str,
    /// Said when the effect is easy to miss.
    pub note: &'static str,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Switch,
    /// Stored value and label.
    Choice(&'static [(&'static str, &'static str)]),
    Range(Range),
    Scheme,
    Font,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub min: f32,
    pub max: f32,
    pub step: f32,
    /// Shown as the stored number times this.
    pub scale: f32,
    pub unit: &'static str,
}

const fn knob(
    path: &'static str,
    label: &'static str,
    page: &'static str,
    kind: Kind,
    words: &'static str,
    note: &'static str,
) -> Knob {
    Knob { path, label, page, words, note, kind }
}

const fn pixels(min: f32, max: f32, step: f32) -> Kind {
    Kind::Range(Range { min, max, step, scale: 1.0, unit: " px" })
}

const APPEARANCE: &str = "Appearance";
const WINDOW: &str = "Window";
const TEXT: &str = "Text and shape";
const MOTION: &str = "Tree and motion";
const BEHAVIOUR: &str = "Behaviour";
const BACKDROP_OFF: &str = "Shows while the backdrop is on.";

pub const KNOBS: &[Knob] = &[
    knob(
        "appearance",
        "Mode",
        APPEARANCE,
        Kind::Choice(&[("system", "System"), ("light", "Light"), ("dark", "Dark")]),
        "dark light night day theme black white",
        "",
    ),
    knob("scheme", "Colour scheme", APPEARANCE, Kind::Scheme, "color theme palette tide neutral look", ""),
    knob(
        "window.backdrop",
        "Backdrop",
        WINDOW,
        Kind::Choice(&[
            ("off", "Off"),
            ("clear", "Clear"),
            ("blur", "Blur"),
            ("mica", "Mica"),
            ("mica-alt", "Mica Alt"),
        ]),
        "transparent glass acrylic blur see through window background",
        "",
    ),
    knob(
        "window.translucency",
        "Translucency",
        WINDOW,
        Kind::Range(Range { min: 0.0, max: 0.7, step: 0.01, scale: 100.0, unit: "%" }),
        "transparency opacity transparent see through alpha",
        BACKDROP_OFF,
    ),
    knob(
        "window.see_stage",
        "See-through stage",
        WINDOW,
        Kind::Switch,
        "transparent stage middle tree glass",
        BACKDROP_OFF,
    ),
    knob(
        "window.see_chat",
        "See-through chat",
        WINDOW,
        Kind::Switch,
        "transparent chat right glass",
        BACKDROP_OFF,
    ),
    knob(
        "window.see_sidebars",
        "See-through sidebar",
        WINDOW,
        Kind::Switch,
        "transparent sidebar left glass",
        BACKDROP_OFF,
    ),
    knob("font_size", "Interface text size", TEXT, pixels(11.0, 20.0, 0.5), "font bigger smaller zoom ui scale", ""),
    knob("code_font_size", "Code text size", TEXT, pixels(10.0, 20.0, 0.5), "font bigger smaller mono zoom", ""),
    knob("font", "Interface font", TEXT, Kind::Font, "typeface family text ui", ""),
    knob("code_font", "Code font", TEXT, Kind::Font, "typeface family monospace terminal", ""),
    knob("radius", "Corner roundness", TEXT, pixels(0.0, 16.0, 1.0), "radius rounded square corners shape", ""),
    knob(
        "density",
        "Density",
        TEXT,
        Kind::Choice(&[("comfortable", "Comfortable"), ("compact", "Compact")]),
        "compact spacing rows tight dense space",
        "",
    ),
    knob("effects.motion", "Motion", MOTION, Kind::Switch, "animation move reduce still battery power", ""),
    knob("effects.three_d", "3D camera", MOTION, Kind::Switch, "three d turn rotate drag angle tree map", ""),
    knob(
        "effects.scenery",
        "Other sessions as small trees",
        MOTION,
        Kind::Switch,
        "scenery grove forest background",
        "",
    ),
    knob(
        "expand_reasoning",
        "Open reasoning by default",
        BEHAVIOUR,
        Kind::Switch,
        "thinking thoughts unfold expand chat model",
        "",
    ),
    knob(
        "notifications",
        "Notifications",
        BEHAVIOUR,
        Kind::Switch,
        "alerts tell me toast system sound finished waiting",
        "",
    ),
    knob("show_sessions", "Show sessions list", BEHAVIOUR, Kind::Switch, "hide sidebar left panel layout", ""),
    knob("show_chat", "Show chat", BEHAVIOUR, Kind::Switch, "hide right panel conversation layout", ""),
    knob("show_timeline", "Show timeline", BEHAVIOUR, Kind::Switch, "hide time machine bottom history layout", ""),
    knob(
        "group_by_project",
        "Group sessions by project",
        BEHAVIOUR,
        Kind::Switch,
        "folders sort sidebar list",
        "",
    ),
    knob(
        "chat_width",
        "Chat width",
        BEHAVIOUR,
        pixels(320.0, 900.0, 10.0),
        "wide narrow size right panel layout",
        "Used the next time the chat opens.",
    ),
];

/// Settings without a control of their own: lists the app keeps, colours edited one by one, and the
/// options of the optional features.
pub const LISTS: &[&str] = &["dark_colors", "light_colors", "custom_schemes", "recent", "palette_recent", "extras"];

pub fn find(path: &str) -> Option<&'static Knob> {
    KNOBS.iter().find(|knob| knob.path == path)
}

pub fn tree(settings: &Settings) -> Value {
    serde_json::to_value(settings).unwrap_or_default()
}

/// A value by its dotted path.
pub fn at<'a>(tree: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(tree, |tree, part| tree.get(part))
}

/// Stores a value by its dotted path. A value that does not fit changes nothing.
pub fn put(settings: &mut Settings, path: &str, value: Value) -> bool {
    let mut tree = tree(settings);
    let slot = path.split('.').try_fold(&mut tree, |tree, part| tree.get_mut(part));
    let Some(slot) = slot else { return false };
    *slot = value;
    let Ok(next) = serde_json::from_value(tree) else { return false };
    *settings = next;
    true
}

pub fn default_of(path: &str) -> Value {
    at(&tree(&Settings::default()), path).cloned().unwrap_or_default()
}

/// "12.5" and not "12.500000001": sizes go through 32-bit numbers.
fn number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    if rounded == 0.0 { "0".to_owned() } else { rounded.to_string() }
}

impl Kind {
    /// A value in the words the settings window uses.
    pub fn show(self, value: &Value) -> String {
        match (self, value) {
            (Self::Switch, Value::Bool(on)) => if *on { "On" } else { "Off" }.to_owned(),
            (Self::Range(range), Value::Number(stored)) => {
                let stored = stored.as_f64().unwrap_or_default();
                format!("{}{}", number(stored * f64::from(range.scale)), range.unit)
            }
            (Self::Choice(choices), Value::String(stored)) => {
                choices.iter().find(|(id, _)| id == stored).map_or(stored.as_str(), |(_, label)| label).to_owned()
            }
            (Self::Scheme, Value::String(id)) => scheme_name(id),
            (Self::Font, Value::String(name)) if name.is_empty() => "System font".to_owned(),
            (Self::Font, Value::String(name)) => name.clone(),
            _ => plain(value),
        }
    }
}

pub fn scheme_name(id: &str) -> String {
    if let Some(own) = id.strip_prefix(CustomScheme::PREFIX) {
        return own.to_owned();
    }
    SCHEMES.iter().find(|scheme| scheme.id == id).map_or(id, |scheme| scheme.name).to_owned()
}

fn plain(value: &Value) -> String {
    match value {
        Value::Bool(on) => if *on { "On" } else { "Off" }.to_owned(),
        Value::Number(stored) => number(stored.as_f64().unwrap_or_default()),
        Value::String(text) if text.is_empty() => "Nothing".to_owned(),
        Value::String(text) => text.clone(),
        Value::Null => "Not set".to_owned(),
        Value::Array(_) | Value::Object(_) => "Several values".to_owned(),
    }
}

/// One value that differs between two sets of settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub path: Vec<String>,
    #[serde(default)]
    pub before: Option<Value>,
    #[serde(default)]
    pub after: Option<Value>,
}

impl Change {
    fn part(&self, ix: usize) -> &str {
        self.path.get(ix).map_or("", String::as_str)
    }

    fn knob(&self) -> Option<&'static Knob> {
        find(&self.path.join("."))
    }

    /// The setting's name, as in "Corner roundness".
    pub fn name(&self) -> String {
        let role = |ix| ROLES.iter().find(|(role, _)| *role == self.part(ix)).map_or(self.part(ix), |(_, label)| label);
        match self.part(0) {
            "dark_colors" => format!("{} colour in dark mode", role(1)),
            "light_colors" => format!("{} colour in light mode", role(1)),
            "custom_schemes" => format!("Scheme \"{}\"", self.part(1)),
            "extras" => {
                let feature = FEATURES.iter().find(|feature| feature.key == self.part(1));
                let feature = feature.map_or(self.part(1), |feature| feature.name);
                if self.part(2) == "on" {
                    return feature.to_owned();
                }
                format!("{feature}, {}", self.part(2).replace('_', " "))
            }
            _ => self.knob().map_or_else(|| self.path.join(" "), |knob| knob.label.to_owned()),
        }
    }

    fn show(&self, value: Option<&Value>) -> String {
        let (Some(value), first) = (value, self.part(0)) else {
            return match self.part(0) {
                "dark_colors" | "light_colors" => "The scheme's own",
                "custom_schemes" => "Not saved",
                "extras" if self.part(2) == "on" => "Off",
                _ => "Not set",
            }
            .to_owned();
        };
        if first == "custom_schemes" {
            return "Saved".to_owned();
        }
        self.knob().map_or_else(|| plain(value), |knob| knob.kind.show(value))
    }

    pub fn was(&self) -> String {
        self.show(self.before.as_ref())
    }

    pub fn is_now(&self) -> String {
        self.show(self.after.as_ref())
    }

    /// The change as one sentence.
    pub fn words(&self) -> String {
        let name = self.name();
        let switch = matches!(self.after, Some(Value::Bool(_)))
            || (self.after.is_none() && matches!(self.before, Some(Value::Bool(_))));
        if self.part(0) == "custom_schemes" {
            return match (&self.before, &self.after) {
                (None, _) => format!("{name} saved"),
                (_, None) => format!("{name} deleted"),
                _ => format!("{name} changed"),
            };
        }
        if switch {
            return format!("{name} turned {}", if self.after == Some(json!(true)) { "on" } else { "off" });
        }
        let colour = self.part(0).ends_with("_colors");
        match (&self.before, &self.after) {
            (None, _) => format!("{name} set to {}", self.is_now()),
            (_, None) if colour => format!("{name} back to the scheme's own"),
            (_, None) => format!("{name} back to normal"),
            _ => format!("{name} from {} to {}", self.was(), self.is_now()),
        }
    }
}

/// Everything that differs, in the order of the settings window. Lists of recent things are no
/// settings. Of the optional features only switches, numbers and words count: what they keep in
/// lists is theirs to manage, and names starting with "_" are for the running app only.
pub fn changes(before: &Settings, after: &Settings) -> Vec<Change> {
    if before == after {
        return Vec::new();
    }
    let (old, new) = (tree(before), tree(after));
    let mut found = Vec::new();
    let mut note = |path: Vec<&str>, before: Option<&Value>, after: Option<&Value>| {
        if before != after {
            let path = path.into_iter().map(str::to_owned).collect();
            found.push(Change { path, before: before.cloned(), after: after.cloned() });
        }
    };
    for knob in KNOBS {
        note(knob.path.split('.').collect(), at(&old, knob.path), at(&new, knob.path));
    }
    for list in ["dark_colors", "light_colors"] {
        for key in keys(old.get(list), new.get(list)) {
            note(vec![list, key], old[list].get(key), new[list].get(key));
        }
    }
    let scheme = |tree: &'_ Value, name: &str| -> Option<Value> {
        tree.get("custom_schemes")?.as_array()?.iter().find(|own| own["name"] == name).cloned()
    };
    let mut names: Vec<&str> = before.custom_schemes.iter().map(|own| own.name.as_str()).collect();
    names.extend(after.custom_schemes.iter().map(|own| own.name.as_str()));
    names.sort_unstable();
    names.dedup();
    for name in names {
        note(vec!["custom_schemes", name], scheme(&old, name).as_ref(), scheme(&new, name).as_ref());
    }
    for key in keys(old.get("extras"), new.get("extras")) {
        let (a, b) = (old["extras"].get(key), new["extras"].get(key));
        for option in keys(a, b) {
            let (a, b) = (a.and_then(|a| a.get(option)), b.and_then(|b| b.get(option)));
            let plain = |value: Option<&Value>| value.is_none_or(|value| !value.is_array() && !value.is_object());
            // A switch that was never touched is off.
            let same = option == "on" && a.is_none_or(|a| a == false) && b.is_none_or(|b| b == false);
            if !option.starts_with('_') && plain(a) && plain(b) && !same {
                note(vec!["extras", key, option], a, b);
            }
        }
    }
    found
}

fn keys<'a>(a: Option<&'a Value>, b: Option<&'a Value>) -> Vec<&'a str> {
    let mut keys: Vec<&str> =
        [a, b].into_iter().flatten().filter_map(Value::as_object).flat_map(|map| map.keys()).map(String::as_str).collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

/// Sets one value by a change's path, or removes it. A value that does not fit changes nothing.
pub fn set(settings: &mut Settings, path: &[String], value: Option<&Value>) -> bool {
    let parts: Vec<&str> = path.iter().map(String::as_str).collect();
    match (parts.as_slice(), value) {
        ([list @ ("dark_colors" | "light_colors"), role], value) => {
            let colors = if *list == "dark_colors" { &mut settings.dark_colors } else { &mut settings.light_colors };
            match value.map(Value::as_str) {
                None => colors.remove(*role),
                Some(Some(hex)) => colors.insert((*role).to_owned(), hex.to_owned()),
                Some(None) => return false,
            };
            true
        }
        (["custom_schemes", name], None) => {
            settings.custom_schemes.retain(|own| own.name != *name);
            true
        }
        (["custom_schemes", name], Some(value)) => {
            let Ok(own) = CustomScheme::deserialize(value) else { return false };
            match settings.custom_schemes.iter_mut().find(|known| known.name == *name) {
                Some(known) => *known = own,
                None => settings.custom_schemes.push(own),
            }
            true
        }
        (["extras", key, option], value) => {
            let options = settings.extras.entry((*key).to_owned()).or_insert_with(|| json!({}));
            let Some(options) = options.as_object_mut() else { return false };
            match value {
                Some(value) => options.insert((*option).to_owned(), value.clone()),
                None => options.remove(*option),
            };
            true
        }
        (parts, Some(value)) if find(&parts.join(".")).is_some() => put(settings, &parts.join("."), value.clone()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::own;

    fn leaves(tree: &Value, at: &str, into: &mut Vec<String>) {
        match tree.as_object() {
            Some(fields) if !fields.is_empty() => {
                for (key, value) in fields {
                    leaves(value, &if at.is_empty() { key.clone() } else { format!("{at}.{key}") }, into);
                }
            }
            _ => into.push(at.to_owned()),
        }
    }

    #[test]
    fn every_setting_is_described_once() {
        let mut stored = Vec::new();
        leaves(&tree(&Settings::default()), "", &mut stored);
        let mut described: Vec<String> = KNOBS.iter().map(|knob| knob.path).chain(LISTS.iter().copied()).map(str::to_owned).collect();
        stored.sort_unstable();
        described.sort_unstable();
        assert_eq!(stored, described, "add new settings to KNOBS or LISTS");
    }

    #[test]
    fn the_table_fits_the_defaults() {
        for knob in KNOBS {
            let value = default_of(knob.path);
            let shown = knob.kind.show(&value);
            match knob.kind {
                Kind::Switch => assert!(value.is_boolean(), "{}", knob.path),
                Kind::Choice(choices) => {
                    assert!(choices.iter().any(|(_, label)| *label == shown), "{}", knob.path);
                    for (id, _) in choices {
                        assert!(put(&mut Settings::default(), knob.path, json!(id)), "{} {id}", knob.path);
                    }
                }
                Kind::Range(range) => {
                    let value = value.as_f64().unwrap() as f32;
                    assert!((range.min..=range.max).contains(&value), "{}", knob.path);
                }
                Kind::Scheme => assert_eq!(shown, "Neutral"),
                Kind::Font => assert_eq!(shown, "System font"),
            }
        }
    }

    #[test]
    fn a_value_that_does_not_fit_changes_nothing() {
        let mut settings = Settings::default();
        assert!(!put(&mut settings, "radius", json!("round")));
        assert!(!put(&mut settings, "nowhere.at_all", json!(1)));
        assert!(!set(&mut settings, &["recent".into()], Some(&json!(["a"]))));
        assert!(!set(&mut settings, &["dark_colors".into(), "bg".into()], Some(&json!(4))));
        assert_eq!(settings, Settings::default());
        assert!(put(&mut settings, "window.translucency", json!(0.4)));
        assert_eq!(settings.window.translucency, 0.4);
    }

    fn edited() -> Settings {
        let mut settings = Settings { scheme: "tide".into(), radius: 12.0, font_size: 12.7, ..Settings::default() };
        settings.window.translucency = 0.35;
        settings.window.see_chat = false;
        settings.appearance = crate::settings::Appearance::Dark;
        settings.font = "Inter".into();
        settings.dark_colors.insert("line_strong".into(), "#112233".into());
        settings.custom_schemes.push(CustomScheme { name: "Mine".into(), ..Default::default() });
        settings.recent.push("/private".into());
        own::set_options(&mut settings, "thing", &json!({ "size": 4, "items": [1], "_now": 3 }));
        own::switch(&mut settings, "thing", true);
        settings
    }

    #[test]
    fn changes_read_as_sentences() {
        let words: Vec<String> = changes(&Settings::default(), &edited()).iter().map(Change::words).collect();
        assert_eq!(
            words,
            [
                "Mode from System to Dark",
                "Colour scheme from Neutral to Tide",
                "Translucency from 25% to 35%",
                "See-through chat turned off",
                "Interface text size from 14 px to 12.7 px",
                "Interface font from System font to Inter",
                "Corner roundness from 8 px to 12 px",
                "Borders colour in dark mode set to #112233",
                "Scheme \"Mine\" saved",
                "thing turned on",
                "thing, size set to 4",
            ]
        );
        assert!(changes(&edited(), &edited()).is_empty());
    }

    #[test]
    fn a_switch_never_touched_is_off() {
        let mut settings = Settings::default();
        own::switch(&mut settings, "thing", false);
        assert!(changes(&Settings::default(), &settings).is_empty());
    }

    #[test]
    fn changes_can_be_applied_both_ways() {
        let (from, to) = (Settings::default(), edited());
        let found = changes(&from, &to);
        let mut there = from.clone();
        for change in &found {
            assert!(set(&mut there, &change.path, change.after.as_ref()));
        }
        assert!(changes(&there, &to).is_empty());
        for change in &found {
            assert!(set(&mut there, &change.path, change.before.as_ref()));
        }
        assert!(changes(&there, &from).is_empty());
    }
}
