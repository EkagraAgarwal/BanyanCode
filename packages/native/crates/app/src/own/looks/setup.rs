//! The look of the app as a small text file: one `name: value` line for each choice.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::own;
use crate::settings::{Appearance, Backdrop, CustomScheme, Density, Settings};
use crate::theme::{self, ROLES, SCHEMES};

pub const HEADER: &str = "BanyanCode look 1";
/// Far more than a full file needs.
const LONGEST: usize = 64 * 1024;

/// Options of other features that only change how things look. Anything else can hold names or
/// folders, so it is never written to a shared file nor read from one.
pub const EXTRAS: &[&str] = &["tree_look", "status", "topbar"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    Colours,
    Text,
    Shape,
    Window,
    Motion,
    Panels,
}

impl Group {
    pub const ALL: [(Self, &'static str); 6] = [
        (Self::Colours, "Colours"),
        (Self::Text, "Text"),
        (Self::Shape, "Shape"),
        (Self::Window, "Window"),
        (Self::Motion, "Motion"),
        (Self::Panels, "Panels"),
    ];
}

pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub group: Group,
    get: fn(&Settings) -> String,
    /// Says no when the value means nothing here, and then changes nothing.
    set: fn(&mut Settings, &str) -> bool,
}

pub const FIELDS: &[Field] = &[
    Field {
        key: "mode",
        label: "Mode",
        group: Group::Colours,
        get: |s| {
            match s.appearance {
                Appearance::System => "system",
                Appearance::Light => "light",
                Appearance::Dark => "dark",
            }
            .into()
        },
        set: |s, text| {
            s.appearance = match text {
                "system" => Appearance::System,
                "light" => Appearance::Light,
                "dark" => Appearance::Dark,
                _ => return false,
            };
            true
        },
    },
    Field {
        key: "scheme",
        label: "Colour scheme",
        group: Group::Colours,
        get: |s| s.scheme.clone(),
        set: |s, text| {
            let known =
                SCHEMES.iter().any(|scheme| scheme.id == text) || s.custom_schemes.iter().any(|own| own.id() == text);
            if known {
                s.scheme = text.to_owned();
            }
            known
        },
    },
    Field {
        key: "dark colours",
        label: "Own dark colours",
        group: Group::Colours,
        get: |s| colours(&s.dark_colors),
        set: |s, text| read_colours(text).map(|read| s.dark_colors = read).is_some(),
    },
    Field {
        key: "light colours",
        label: "Own light colours",
        group: Group::Colours,
        get: |s| colours(&s.light_colors),
        set: |s, text| read_colours(text).map(|read| s.light_colors = read).is_some(),
    },
    Field {
        key: "text size",
        label: "Text size",
        group: Group::Text,
        get: |s| s.font_size.to_string(),
        set: |s, text| number(text, 11.0, 20.0).map(|size| s.font_size = size).is_some(),
    },
    Field {
        key: "code text size",
        label: "Code text size",
        group: Group::Text,
        get: |s| s.code_font_size.to_string(),
        set: |s, text| number(text, 10.0, 20.0).map(|size| s.code_font_size = size).is_some(),
    },
    Field {
        key: "font",
        label: "Font",
        group: Group::Text,
        get: |s| font(&s.font),
        set: |s, text| read_font(text).map(|font| s.font = font).is_some(),
    },
    Field {
        key: "code font",
        label: "Code font",
        group: Group::Text,
        get: |s| font(&s.code_font),
        set: |s, text| read_font(text).map(|font| s.code_font = font).is_some(),
    },
    Field {
        key: "corner roundness",
        label: "Corner roundness",
        group: Group::Shape,
        get: |s| s.radius.to_string(),
        set: |s, text| number(text, 0.0, 16.0).map(|radius| s.radius = radius).is_some(),
    },
    Field {
        key: "density",
        label: "Density",
        group: Group::Shape,
        get: |s| if s.density == Density::Compact { "compact" } else { "comfortable" }.into(),
        set: |s, text| {
            s.density = match text {
                "compact" => Density::Compact,
                "comfortable" => Density::Comfortable,
                _ => return false,
            };
            true
        },
    },
    Field {
        key: "backdrop",
        label: "Window backdrop",
        group: Group::Window,
        get: |s| {
            let found = Backdrop::ALL.iter().find(|(value, _)| *value == s.window.backdrop);
            found.map_or("off".into(), |(_, label)| label.to_lowercase())
        },
        set: |s, text| {
            let found = Backdrop::ALL.iter().find(|(_, label)| label.eq_ignore_ascii_case(text));
            found.map(|(value, _)| s.window.backdrop = *value).is_some()
        },
    },
    Field {
        key: "translucency",
        label: "Translucency",
        group: Group::Window,
        get: |s| format!("{:.0}%", s.window.translucency * 100.0),
        set: |s, text| {
            let share = number(text.trim_end_matches('%').trim(), 0.0, 70.0);
            share.map(|share| s.window.translucency = share / 100.0).is_some()
        },
    },
    Field {
        key: "see-through stage",
        label: "See-through stage",
        group: Group::Window,
        get: |s| switch(s.window.see_stage),
        set: |s, text| read_switch(text).map(|on| s.window.see_stage = on).is_some(),
    },
    Field {
        key: "see-through chat",
        label: "See-through chat",
        group: Group::Window,
        get: |s| switch(s.window.see_chat),
        set: |s, text| read_switch(text).map(|on| s.window.see_chat = on).is_some(),
    },
    Field {
        key: "see-through sidebar",
        label: "See-through sidebar",
        group: Group::Window,
        get: |s| switch(s.window.see_sidebars),
        set: |s, text| read_switch(text).map(|on| s.window.see_sidebars = on).is_some(),
    },
    Field {
        key: "motion",
        label: "Motion",
        group: Group::Motion,
        get: |s| switch(s.effects.motion),
        set: |s, text| read_switch(text).map(|on| s.effects.motion = on).is_some(),
    },
    Field {
        key: "3d camera",
        label: "3D camera",
        group: Group::Motion,
        get: |s| switch(s.effects.three_d),
        set: |s, text| read_switch(text).map(|on| s.effects.three_d = on).is_some(),
    },
    Field {
        key: "small trees",
        label: "Other sessions as small trees",
        group: Group::Motion,
        get: |s| switch(s.effects.scenery),
        set: |s, text| read_switch(text).map(|on| s.effects.scenery = on).is_some(),
    },
    Field {
        key: "sessions list",
        label: "Sessions list",
        group: Group::Panels,
        get: |s| switch(s.show_sessions),
        set: |s, text| read_switch(text).map(|on| s.show_sessions = on).is_some(),
    },
    Field {
        key: "chat",
        label: "Chat",
        group: Group::Panels,
        get: |s| switch(s.show_chat),
        set: |s, text| read_switch(text).map(|on| s.show_chat = on).is_some(),
    },
    Field {
        key: "timeline",
        label: "Timeline",
        group: Group::Panels,
        get: |s| switch(s.show_timeline),
        set: |s, text| read_switch(text).map(|on| s.show_timeline = on).is_some(),
    },
    Field {
        key: "chat width",
        label: "Chat width",
        group: Group::Panels,
        get: |s| s.chat_width.round().to_string(),
        set: |s, text| number(text, 320.0, 900.0).map(|width| s.chat_width = width).is_some(),
    },
    Field {
        key: "open reasoning",
        label: "Open reasoning by default",
        group: Group::Panels,
        get: |s| switch(s.expand_reasoning),
        set: |s, text| read_switch(text).map(|on| s.expand_reasoning = on).is_some(),
    },
    Field {
        key: "sessions by project",
        label: "Sessions grouped by project",
        group: Group::Panels,
        get: |s| switch(s.group_by_project),
        set: |s, text| read_switch(text).map(|on| s.group_by_project = on).is_some(),
    },
];

fn switch(on: bool) -> String {
    if on { "on" } else { "off" }.into()
}

fn read_switch(text: &str) -> Option<bool> {
    match text {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

/// A number brought into the range the app can show.
fn number(text: &str, low: f32, high: f32) -> Option<f32> {
    text.parse::<f32>().ok().filter(|value| value.is_finite()).map(|value| value.clamp(low, high))
}

fn font(name: &str) -> String {
    if name.is_empty() { "system" } else { name }.into()
}

fn read_font(text: &str) -> Option<String> {
    if text == "system" {
        return Some(String::new());
    }
    let plain = |c: char| c.is_alphanumeric() || " -_+.".contains(c);
    (!text.is_empty() && text.chars().count() <= 64 && text.chars().all(plain)).then(|| text.to_owned())
}

fn colours(colors: &BTreeMap<String, String>) -> String {
    let known = ROLES.iter().filter_map(|(role, _)| Some((role, theme::to_hex(theme::parse_hex(colors.get(*role)?)?))));
    let list: Vec<String> = known.map(|(role, hex)| format!("{role} {hex}")).collect();
    if list.is_empty() { "none".into() } else { list.join(", ") }
}

fn read_colours(text: &str) -> Option<BTreeMap<String, String>> {
    if text == "none" {
        return Some(BTreeMap::new());
    }
    let read: BTreeMap<_, _> = text
        .split(',')
        .filter_map(|pair| {
            let (role, hex) = pair.trim().split_once(' ')?;
            let known = ROLES.iter().any(|(known, _)| *known == role);
            Some((role.to_owned(), theme::to_hex(theme::parse_hex(hex).filter(|_| known)?)))
        })
        .collect();
    (!read.is_empty()).then_some(read)
}

/// Every line of the look, as this computer keeps it for going back.
pub fn write(settings: &Settings) -> String {
    lines("", settings, EXTRAS.iter().map(|key| (*key, extra(settings, key))))
}

fn extra(settings: &Settings, key: &str) -> Value {
    settings.extras.get(key).cloned().unwrap_or_else(|| json!({ "on": false }))
}

/// The look for someone else. A scheme the user named goes out as its colours, without the name.
pub fn share(settings: &Settings) -> String {
    let mut settings = settings.clone();
    if settings.scheme.starts_with(CustomScheme::PREFIX) {
        let CustomScheme { dark, light, .. } = theme::snapshot(&settings, "");
        (settings.dark_colors, settings.light_colors) = (dark, light);
        settings.scheme = SCHEMES[0].id.into();
    }
    let extras = EXTRAS.iter().filter_map(|key| Some((*key, scrub(settings.extras.get(*key)?)?)));
    lines("# Lines you remove keep what the other person has.\n", &settings, extras)
}

fn lines<'a>(note: &str, settings: &Settings, extras: impl Iterator<Item = (&'a str, Value)>) -> String {
    let mut text = format!("{HEADER}\n{note}");
    for field in FIELDS {
        text.push_str(&format!("{}: {}\n", field.key, (field.get)(settings)));
    }
    for (key, options) in extras {
        text.push_str(&format!("extra {key}: {options}\n"));
    }
    text
}

/// Keeps switches, numbers and plain words such as `top-left`. Anything that could be a name, a
/// folder or an address goes.
fn scrub(value: &Value) -> Option<Value> {
    const PRIVATE: &[&str] = &["name", "path", "folder", "directory", "project", "recent", "title", "label", "text"];
    let plain = |text: &str| {
        text.len() <= 32 && text.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "#-_".contains(c))
    };
    match value {
        Value::Bool(_) | Value::Number(_) => Some(value.clone()),
        Value::String(text) => plain(text).then(|| value.clone()),
        Value::Array(items) => Some(items.iter().filter_map(scrub).collect()),
        Value::Object(entries) => Some(
            entries
                .iter()
                .filter(|(key, _)| plain(key) && !PRIVATE.iter().any(|word| key.contains(word)))
                .filter_map(|(key, value)| Some((key.clone(), scrub(value)?)))
                .collect(),
        ),
        Value::Null => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Written by this app on this computer.
    Here,
    /// Text from anyone.
    Elsewhere,
}

pub struct Applied {
    pub settings: Settings,
    /// Lines that mean nothing to this version, by what they set.
    pub skipped: Vec<String>,
}

/// Puts a look over the current settings. Lines that are missing or damaged change nothing.
pub fn apply(settings: &Settings, text: &str, from: Origin) -> Result<Applied, &'static str> {
    if text.len() > LONGEST {
        return Err("That text is too long to be a look.");
    }
    let mut rows = text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|row| !row.is_empty());
    if !rows.next().is_some_and(|first| first.starts_with("BanyanCode look")) {
        return Err("That text is not a BanyanCode look.");
    }
    let mut settings = settings.clone();
    let mut skipped = Vec::new();
    for row in rows.filter(|row| !row.starts_with('#')) {
        let (key, value) = row.split_once(':').map_or((row, ""), |(key, value)| (key.trim(), value.trim()));
        let understood = match key.strip_prefix("extra ") {
            Some(extra) => apply_extra(&mut settings, extra.trim(), value, from),
            None => FIELDS.iter().find(|field| field.key == key).is_some_and(|field| (field.set)(&mut settings, value)),
        };
        if !understood {
            skipped.push(key.chars().take(40).collect());
        }
    }
    Ok(Applied { settings, skipped })
}

fn apply_extra(settings: &mut Settings, key: &str, value: &str, from: Origin) -> bool {
    let Some(key) = EXTRAS.iter().find(|known| **known == key) else { return false };
    let Some(options) = serde_json::from_str::<Value>(value).ok().filter(Value::is_object) else { return false };
    if from == Origin::Here {
        settings.extras.insert((*key).into(), options);
        return true;
    }
    if !own::FEATURES.iter().any(|feature| feature.key == *key) {
        return false;
    }
    let Some(Value::Object(options)) = scrub(&options) else { return false };
    let entry = settings.extras.entry((*key).into()).or_insert_with(|| json!({}));
    if !entry.is_object() {
        *entry = json!({});
    }
    for (option, value) in options {
        entry[option] = value;
    }
    true
}

/// Copies the look of `from`, or only some parts of it, and leaves everything else in `to` alone.
pub fn copy(from: &Settings, to: &mut Settings, groups: &[Group]) {
    for field in FIELDS.iter().filter(|field| groups.contains(&field.group)) {
        (field.set)(to, &(field.get)(from));
    }
}

/// Puts back the whole look of `from`, options of other features included.
pub fn restore(from: &Settings, to: &mut Settings) {
    copy(from, to, &Group::ALL.map(|(group, _)| group));
    for key in EXTRAS {
        match from.extras.get(*key) {
            Some(options) => to.extras.insert((*key).into(), options.clone()),
            None => to.extras.remove(*key),
        };
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub label: String,
    pub from: String,
    pub to: String,
}

pub fn changes(before: &Settings, after: &Settings) -> Vec<Change> {
    let fields = FIELDS.iter().filter(|field| (field.get)(before) != (field.get)(after)).map(|field| Change {
        label: field.label.into(),
        from: shown(field, before),
        to: shown(field, after),
    });
    let extras = EXTRAS.iter().filter(|key| extra(before, key) != extra(after, key)).map(|key| {
        let name = own::FEATURES.iter().find(|feature| feature.key == *key).map_or(*key, |feature| feature.name);
        let said = |settings| if own::is_on(settings, key) { "On" } else { "Off" };
        let (from, to) = (said(before), said(after));
        Change { label: name.into(), from: from.into(), to: if from == to { "Other options" } else { to }.into() }
    });
    fields.chain(extras).collect()
}

/// A value in the words the settings window uses.
fn shown(field: &Field, settings: &Settings) -> String {
    let value = (field.get)(settings);
    match field.key {
        "scheme" => theme_name(settings),
        "dark colours" | "light colours" if value != "none" => match value.split(',').count() {
            1 => "1 colour".into(),
            count => format!("{count} colours"),
        },
        "text size" | "code text size" | "corner roundness" | "chat width" => format!("{value} px"),
        _ => capital(&value),
    }
}

pub fn theme_name(settings: &Settings) -> String {
    let own = settings.custom_schemes.iter().find(|own| own.id() == settings.scheme).map(|own| own.name.clone());
    own.unwrap_or_else(|| theme::Scheme::find(&settings.scheme).name.into())
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unusual() -> Settings {
        let mut settings = Settings {
            appearance: Appearance::Light,
            scheme: "tide".into(),
            font_size: 16.5,
            code_font_size: 11.0,
            font: "Fira Sans".into(),
            radius: 3.0,
            density: Density::Compact,
            chat_width: 512.0,
            show_timeline: false,
            group_by_project: true,
            ..Settings::default()
        };
        settings.window.backdrop = Backdrop::MicaAlt;
        settings.window.translucency = 0.4;
        settings.window.see_chat = false;
        settings.effects.scenery = false;
        settings.dark_colors.insert("accent".into(), "#112233".into());
        settings
    }

    #[test]
    fn a_look_survives_the_trip_through_text() {
        let there = unusual();
        for text in [share(&there), write(&there)] {
            let here = apply(&Settings::default(), &text, Origin::Elsewhere).unwrap();
            assert!(here.skipped.iter().all(|key| key.starts_with("extra ")), "{:?}", here.skipped);
            assert_eq!(changes(&there, &here.settings), []);
        }
        let mut back = Settings::default();
        restore(&there, &mut back);
        assert_eq!(back, there);
    }

    #[test]
    fn private_things_never_leave() {
        let mut settings = unusual();
        settings.recent = vec!["/home/ekagra/secret-client".into(), "C:\\work\\hidden".into()];
        settings.palette_recent = vec!["Sessions:Fire the vendor".into()];
        settings.custom_schemes.push(theme::snapshot(&settings, "Nadias wedding"));
        settings.scheme = "own:Nadias wedding".into();
        settings.extras.insert("people".into(), json!({ "on": true, "agents": { "coder": "Kabir" } }));
        settings.extras.insert(
            EXTRAS[0].into(),
            json!({ "on": true, "density": 0.4, "corner": "top-left", "path": "secret-a", "note": "Call Mum",
                "projects": { "x": 1 }, "/home/ekagra": true, "list": ["dots", "/tmp/secret-b"], "nested": { "myname": "z" } }),
        );
        let text = share(&settings);
        for secret in [
            "ekagra", "secret", "hidden", "vendor", "Nadia", "own:", "Kabir", "people", "Mum", "projects", "/", "\\",
            "myname",
        ] {
            assert!(!text.contains(secret), "{secret} is in\n{text}");
        }
        for kept in ["top-left", "0.4", "dots"] {
            assert!(text.contains(kept), "{kept} is missing");
        }
        let shown = |settings: &Settings, dark| theme::effective(settings, &settings.scheme, dark);
        let here = apply(&Settings::default(), &text, Origin::Elsewhere).unwrap().settings;
        for dark in [true, false] {
            for (role, _) in ROLES {
                let hex = |settings| shown(settings, dark).get(role).map(theme::to_hex);
                assert_eq!(hex(&here), hex(&settings));
            }
        }
    }

    #[test]
    fn every_setting_is_either_in_a_look_or_known_to_stay_home() {
        const HOME: &[&str] = &["recent", "palette_recent", "custom_schemes", "notifications", "extras"];
        let mut settings = unusual();
        settings.expand_reasoning = true;
        settings.show_sessions = false;
        settings.show_chat = false;
        settings.code_font = "Mono".into();
        settings.light_colors.insert("bg".into(), "#fefefe".into());
        settings.window.see_stage = false;
        settings.window.see_sidebars = false;
        settings.effects.motion = false;
        settings.effects.three_d = false;
        let plain = serde_json::to_value(Settings::default()).unwrap();
        let changed = serde_json::to_value(&settings).unwrap();
        for (key, value) in changed.as_object().unwrap() {
            assert_eq!(*value == plain[key], HOME.contains(&key.as_str()), "{key} needs a line here");
        }
        assert_eq!(
            changes(&settings, &apply(&Settings::default(), &share(&settings), Origin::Here).unwrap().settings),
            []
        );
    }

    #[test]
    fn a_stranger_cannot_break_the_app() {
        let settings = Settings::default();
        let read = |body: &str| apply(&settings, &format!("{HEADER}\n{body}"), Origin::Elsewhere).unwrap();
        let wild =
            read("text size: 9000\ncode text size: -4\ncorner roundness: 99\ntranslucency: 400%\nchat width: 1e9");
        assert_eq!((wild.settings.font_size, wild.settings.code_font_size), (20.0, 10.0));
        assert_eq!((wild.settings.radius, wild.settings.chat_width), (16.0, 900.0));
        assert!((wild.settings.window.translucency - 0.7).abs() < 0.001);
        for junk in [
            "text size: NaN",
            "text size: inf",
            "text size:",
            "mode: purple",
            "scheme: own:Mine",
            "dark colours: bg red",
            "font: ../../x\u{7}",
            "extra people: {\"on\":true}",
            "extra status: [1]",
            "no colon",
            ":",
            "recent: /etc",
        ] {
            let read = read(junk);
            assert_eq!(read.settings, settings, "{junk}");
            assert_eq!(read.skipped.len(), 1, "{junk}");
        }
        assert!(apply(&settings, "", Origin::Elsewhere).is_err());
        assert!(apply(&settings, "{\"scheme\":\"tide\"}", Origin::Elsewhere).is_err());
        assert!(apply(&settings, &"BanyanCode look\n".repeat(9000), Origin::Elsewhere).is_err());
    }

    #[test]
    fn missing_lines_and_comments_change_nothing() {
        let text = format!("\u{feff}{HEADER}\r\n\r\n# mode: light\r\n  scheme :  dusk  \r\n");
        let read = apply(&unusual(), &text, Origin::Elsewhere).unwrap();
        assert!(read.skipped.is_empty());
        let list = changes(&unusual(), &read.settings);
        assert_eq!(list, [Change { label: "Colour scheme".into(), from: "Tide".into(), to: "Dusk".into() }]);
    }

    #[test]
    fn copying_a_part_leaves_the_others() {
        let mut to = Settings::default();
        copy(&unusual(), &mut to, &[Group::Shape]);
        assert_eq!((to.radius, to.density), (3.0, Density::Compact));
        assert_eq!((to.scheme.as_str(), to.font_size), ("neutral", 14.0));
    }

    #[test]
    fn going_back_removes_options_that_were_not_there() {
        let before = Settings::default();
        let mut after = before.clone();
        after.extras.insert(EXTRAS[0].into(), json!({ "on": true }));
        after.recent.push("a".into());
        restore(&before, &mut after);
        assert!(after.extras.is_empty());
        assert_eq!(after.recent, ["a"]);
    }
}
