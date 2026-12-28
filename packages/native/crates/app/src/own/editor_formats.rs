//! Reads the colours out of theme files made for other editors and terminals. The parsers are
//! forgiving: what they do not know is skipped, and only a file without a window colour fails.

use std::collections::BTreeMap;

use gpui_kit::{Hsla, Rgba};
use serde_json::{Map, Value};

use crate::own::tint;
use crate::paint::mix;

/// The colours one theme file has, by this app's roles.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// Empty when the file does not say.
    pub name: String,
    pub format: &'static str,
    pub bg: Hsla,
    pub roles: BTreeMap<&'static str, Hsla>,
}

impl Found {
    pub fn dark(&self) -> bool {
        tint::oklab(self.bg)[0] < 0.6
    }
}

const NOTHING: &str = "This does not look like a colour theme this app can read.";
const NO_WINDOW: &str = "This theme does not say what colour the window is, so it cannot be used.";

/// Every theme in the text. Most files have one; a terminal's settings can hold many.
pub fn read(text: &str) -> Result<Vec<Found>, &'static str> {
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err("There is nothing to read.");
    }
    if text.starts_with('<') {
        return iterm(text);
    }
    if text.starts_with(['{', '/', '[']) {
        match serde_json::from_str::<Value>(&plain_json(text)) {
            Ok(value) => return json(&value),
            // A TOML file can start with a bracket too.
            Err(_) if text.starts_with('[') => {}
            Err(_) => return Err("This looks like JSON, but it is cut off or damaged."),
        }
    }
    lines(text)
}

fn one(found: Option<Found>) -> Result<Vec<Found>, &'static str> {
    found.map(|found| vec![found]).ok_or(NO_WINDOW)
}

/// A colour with its opacity: `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`, with or without the mark.
fn color(text: &str) -> Option<Rgba> {
    let text = text.trim().trim_matches(['"', '\'']);
    let digits = text.strip_prefix('#').or_else(|| text.strip_prefix("0x")).unwrap_or(text);
    if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let part = |from: usize, len: usize| {
        let value = u8::from_str_radix(digits.get(from..from + len)?, 16).ok()?;
        Some(f32::from(if len == 1 { value * 17 } else { value }) / 255.0)
    };
    let len = match digits.len() {
        3 | 4 => 1,
        6 | 8 => 2,
        _ => return None,
    };
    let a = if digits.len() == 4 * len { part(3 * len, len)? } else { 1.0 };
    Some(Rgba { r: part(0, len)?, g: part(len, len)?, b: part(2 * len, len)?, a })
}

/// A colour as it looks on a surface, with its opacity worked in.
fn over(color: Rgba, surface: Hsla) -> Hsla {
    mix(surface, Rgba { a: 1.0, ..color }.into(), color.a)
}

/// Removes comments and trailing commas, which many theme files have and JSON does not allow.
fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(next) = chars.next() {
        if quoted {
            out.push(next);
            match next {
                '\\' => out.extend(chars.next()),
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match (next, chars.peek()) {
            ('/', Some('/')) => while chars.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            ('}' | ']', _) => {
                let end = out.trim_end().len();
                if out[..end].ends_with(',') {
                    out.truncate(end - 1);
                }
                out.push(next);
            }
            _ => {
                quoted = next == '"';
                out.push(next);
            }
        }
    }
    out
}

fn json(value: &Value) -> Result<Vec<Found>, &'static str> {
    if let Some(schemes) = value.get("schemes").and_then(Value::as_array) {
        let found: Vec<_> = schemes.iter().filter_map(|scheme| windows_terminal(scheme.as_object()?)).collect();
        return if found.is_empty() { Err("There are no colour schemes in this file.") } else { Ok(found) };
    }
    let Some(object) = value.as_object() else { return Err(NOTHING) };
    if ["colors", "tokenColors", "workbench.colorCustomizations"].iter().any(|key| object.contains_key(*key)) {
        return one(vscode(object));
    }
    if object.contains_key("base00") || object.get("palette").is_some_and(|palette| palette.get("base00").is_some()) {
        let palette = object.get("palette").and_then(Value::as_object).unwrap_or(object);
        let texts = palette.iter().filter_map(|(key, value)| Some((key.to_lowercase(), value.as_str()?.to_owned())));
        let name = ["name", "scheme"].iter().find_map(|key| object.get(*key)?.as_str()).unwrap_or_default();
        return one(base16(name, &texts.collect()));
    }
    if object.contains_key("black") || object.contains_key("brightBlack") {
        return one(windows_terminal(object));
    }
    Err(NOTHING)
}

fn vscode(theme: &Map<String, Value>) -> Option<Found> {
    let colors = ["colors", "workbench.colorCustomizations"].iter().find_map(|key| theme.get(*key)?.as_object());
    let raw = |key: &str| color(colors?.get(key)?.as_str()?);
    let bg: Hsla = ["editor.background", "terminal.background", "sideBar.background", "panel.background"]
        .iter()
        .find_map(|key| raw(key))
        .map(|color| Rgba { a: 1.0, ..color }.into())?;
    let rules: Vec<(String, Rgba)> = theme
        .get("tokenColors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|rule| {
            let color = color(rule.pointer("/settings/foreground")?.as_str()?)?;
            let scope = match rule.get("scope")? {
                Value::String(scope) => scope.clone(),
                Value::Array(scopes) => scopes.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(","),
                _ => return None,
            };
            Some((scope, color))
        })
        .collect();
    // The whole scope first, then a part of a longer one: "comment" before "comment.line".
    let code = |name: &str| {
        let scopes = |scope: &str| scope.split(',').map(|part| part.trim().to_owned()).collect::<Vec<_>>();
        rules
            .iter()
            .find(|(scope, _)| scopes(scope).iter().any(|part| part == name))
            .or_else(|| {
                rules.iter().find(|(scope, _)| {
                    scopes(scope).iter().any(|part| part.strip_prefix(name).is_some_and(|rest| rest.starts_with('.')))
                })
            })
            .map(|(_, color)| *color)
    };
    // Names with a dot at the start are parts of code, the others are parts of the window.
    let wanted: [(&str, &[&str]); 18] = [
        ("text", &["editor.foreground", "foreground"]),
        ("raised", &["sideBar.background", "editorWidget.background", "panel.background", "activityBar.background"]),
        ("lifted", &["list.activeSelectionBackground", "list.hoverBackground", "editor.lineHighlightBackground"]),
        ("line", &["sideBar.border", "panel.border", "editorGroup.border", "tab.border"]),
        ("line_strong", &["input.border", "contrastBorder", "editorWidget.border", "dropdown.border"]),
        ("muted", &["descriptionForeground", "sideBar.foreground", "tab.inactiveForeground"]),
        ("faint", &["#comment", "editorLineNumber.foreground", "disabledForeground"]),
        ("accent", &["button.background", "activityBarBadge.background", "badge.background", "focusBorder"]),
        ("leaf", &["gitDecoration.addedResourceForeground", "terminal.ansiGreen", "#string"]),
        ("lime", &["textLink.foreground", "progressBar.background", "terminal.ansiBlue", "#entity.name.function"]),
        ("sky", &["terminal.ansiCyan", "#support.function", "#support.type", "#entity.name.type"]),
        ("violet", &["terminal.ansiMagenta", "#keyword", "#storage"]),
        ("amber", &["editorWarning.foreground", "list.warningForeground", "terminal.ansiYellow"]),
        (
            "coral",
            &["editorError.foreground", "errorForeground", "list.errorForeground", "terminal.ansiRed", "#invalid"],
        ),
        ("bark", &["#constant.numeric", "#constant", "terminal.ansiBrightYellow"]),
        ("added", &["diffEditor.insertedLineBackground", "diffEditor.insertedTextBackground"]),
        ("removed", &["diffEditor.removedLineBackground", "diffEditor.removedTextBackground"]),
        ("moss", &["terminal.ansiBrightGreen"]),
    ];
    let roles = wanted.into_iter().filter_map(|(role, keys)| {
        let color = keys.iter().find_map(|key| match key.strip_prefix('#') {
            Some(scope) => code(scope),
            None => raw(key),
        })?;
        // Fully clear means "not drawn" in these files.
        (color.a > 0.02).then(|| (role, over(color, bg)))
    });
    let name = theme.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
    Some(Found { name, format: "VS Code theme", bg, roles: roles.collect() })
}

/// The sixteen colours of a terminal, in their usual order.
const TERMINAL: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];

fn terminal(
    name: &str,
    format: &'static str,
    bg: Option<Rgba>,
    text: Option<Rgba>,
    selection: Option<Rgba>,
    slot: impl Fn(usize) -> Option<Rgba>,
) -> Option<Found> {
    let bg: Hsla = Rgba { a: 1.0, ..bg? }.into();
    let solid = |color: Rgba| over(color, bg);
    let pick = |ix: usize| slot(ix).or_else(|| slot(ix + 8)).map(solid);
    let mut roles = BTreeMap::new();
    let mut set = |role: &'static str, color: Option<Hsla>| {
        if let Some(color) = color {
            roles.insert(role, color);
        }
    };
    set("text", text.map(solid).or_else(|| pick(if tint::oklab(bg)[0] < 0.6 { 7 } else { 0 })));
    set("lifted", selection.map(solid));
    set("coral", pick(1));
    set("leaf", pick(2));
    set("amber", pick(3));
    set("lime", pick(4));
    set("accent", pick(4));
    set("violet", pick(5));
    set("sky", pick(6));
    set("faint", slot(8).map(solid));
    // Terminals have no brown or orange, which lies between their red and yellow.
    set("bark", pick(1).zip(pick(3)).map(|(red, yellow)| mix(yellow, red, 0.4)));
    Some(Found { name: name.to_owned(), format, bg, roles })
}

fn windows_terminal(scheme: &Map<String, Value>) -> Option<Found> {
    let get = |key: &str| color(scheme.get(key)?.as_str()?);
    // This format calls magenta purple.
    let word = |ix: usize| if ix == 5 { "purple" } else { TERMINAL[ix] };
    let slot = |ix: usize| {
        if ix < 8 {
            return get(word(ix)).or_else(|| get(TERMINAL[ix]));
        }
        let word = word(ix - 8);
        get(&format!("bright{}{}", word[..1].to_uppercase(), &word[1..]))
    };
    let name = scheme.get("name").and_then(Value::as_str).unwrap_or_default();
    terminal(name, "Windows Terminal scheme", get("background"), get("foreground"), get("selectionBackground"), slot)
}

fn base16(name: &str, values: &BTreeMap<String, String>) -> Option<Found> {
    let get = |slot: &str| values.get(&format!("base{slot}")).and_then(|value| color(value)).map(Hsla::from);
    let bg = get("00")?;
    let wanted: [(&str, &[&str]); 14] = [
        ("raised", &["01"]),
        ("lifted", &["02"]),
        ("faint", &["03"]),
        ("muted", &["04"]),
        ("text", &["05", "06"]),
        ("coral", &["08"]),
        ("bark", &["09", "0f"]),
        ("amber", &["0a"]),
        ("leaf", &["0b"]),
        ("sky", &["0c"]),
        ("lime", &["0d"]),
        ("accent", &["0d"]),
        ("violet", &["0e"]),
        ("moss", &["14"]),
    ];
    let roles =
        wanted.into_iter().filter_map(|(role, slots)| Some((role, slots.iter().find_map(|slot| get(slot))?))).collect();
    let format = if values.contains_key("base10") { "base24 scheme" } else { "base16 scheme" };
    Some(Found { name: name.to_owned(), format, bg, roles })
}

/// iTerm2 keeps each colour as a list of parts between 0 and 1. Newer files hold both modes.
fn iterm(text: &str) -> Result<Vec<Found>, &'static str> {
    let mut colors: BTreeMap<&str, Rgba> = BTreeMap::new();
    let mut rest = text;
    while let Some((name, after)) = between(rest, "<key>", "</key>") {
        rest = after;
        if !name.contains("Color") {
            continue;
        }
        let Some((parts, after)) = between(rest, "<dict>", "</dict>") else { break };
        rest = after;
        let part = |wanted: &str| {
            let (_, after) = parts.split_once(&format!("<key>{wanted} Component</key>"))?;
            let (_, after) = after.split_once('>')?;
            after.split('<').next()?.trim().parse::<f32>().ok().filter(|part| part.is_finite())
        };
        if let (Some(r), Some(g), Some(b)) = (part("Red"), part("Green"), part("Blue")) {
            let [r, g, b] = [r, g, b].map(|part| part.clamp(0.0, 1.0));
            colors.insert(name, Rgba { r, g, b, a: 1.0 });
        }
    }
    if colors.is_empty() {
        return Err(NOTHING);
    }
    let mode = |suffix: &str| {
        let get = |name: &str| colors.get(format!("{name}{suffix}").as_str()).copied();
        let slot = |ix: usize| get(&format!("Ansi {ix} Color"));
        terminal("", "iTerm2 colours", get("Background Color"), get("Foreground Color"), get("Selection Color"), slot)
    };
    let both: Vec<_> = [" (Dark)", " (Light)"].into_iter().filter_map(mode).collect();
    if both.is_empty() { one(mode("")) } else { Ok(both) }
}

/// The text between two marks, and everything after them.
fn between<'a>(text: &'a str, from: &str, to: &str) -> Option<(&'a str, &'a str)> {
    let (_, after) = text.split_once(from)?;
    after.split_once(to)
}

/// Formats with one value on each line: YAML, TOML, and the plain lists of Ghostty and Kitty.
fn lines(text: &str) -> Result<Vec<Found>, &'static str> {
    let mut values: BTreeMap<String, String> = BTreeMap::new();
    let mut section = String::new();
    let mut title = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(note) = line.strip_prefix("##").or_else(|| line.strip_prefix('#')) {
            if let Some(name) = note.trim().strip_prefix("name:") {
                title = name.trim().to_owned();
            }
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|line| line.split(']').next()) {
            section = name.trim_matches(['[', ' ']).to_lowercase() + ".";
            continue;
        }
        let Some(at) = line.find(['=', ':', ' ', '\t']) else { continue };
        let (key, value) = line.split_at(at);
        let value = value.trim_start_matches([' ', '\t', '=', ':']);
        let key = format!("{section}{}", key.trim().trim_matches('"').to_lowercase());
        if let Some(inner) = value.strip_prefix('{') {
            for pair in inner.trim_end_matches('}').split(',') {
                if let Some((name, value)) = pair.split_once('=') {
                    values.insert(format!("{key}.{}", name.trim().to_lowercase()), unquoted(value));
                }
            }
            continue;
        }
        // Ghostty repeats one key: "palette = 3=#ffcc00".
        if key == "palette"
            && let Some((slot, value)) = value.split_once('=')
        {
            values.insert(format!("color{}", slot.trim()), unquoted(value));
            continue;
        }
        values.insert(key, unquoted(value));
    }
    if values.contains_key("base00") {
        let name = ["name", "scheme"].iter().find_map(|key| values.get(*key)).cloned().unwrap_or_default();
        return one(base16(&name, &values));
    }
    let get = |key: &str| values.get(key).and_then(|value| color(value));
    if values.keys().any(|key| key.starts_with("colors.")) {
        let slot = |ix: usize| {
            let set = if ix < 8 { "normal" } else { "bright" };
            get(&format!("colors.{set}.{}", TERMINAL[ix % 8]))
        };
        let [bg, text] = ["background", "foreground"].map(|key| get(&format!("colors.primary.{key}")));
        return one(terminal(&title, "Alacritty colours", bg, text, get("colors.selection.background"), slot));
    }
    if ["background", "foreground", "color1", "color0"].iter().any(|key| get(key).is_some()) {
        let selection = get("selection-background").or_else(|| get("selection_background"));
        let format = if text.contains("palette") { "Ghostty theme" } else { "Kitty theme" };
        let slot = |ix: usize| get(&format!("color{ix}"));
        return one(terminal(&title, format, get("background"), get("foreground"), selection, slot));
    }
    Err(NOTHING)
}

/// A value without its quotes and without a comment after it.
fn unquoted(value: &str) -> String {
    let value = value.trim();
    for quote in ['"', '\''] {
        if let Some(inner) = value.strip_prefix(quote) {
            return inner.split(quote).next().unwrap_or_default().to_owned();
        }
    }
    value.split(" #").next().unwrap_or_default().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::to_hex;

    fn single(text: &str) -> Found {
        let mut found = read(text).unwrap();
        assert_eq!(found.len(), 1);
        found.remove(0)
    }

    fn role(found: &Found, role: &str) -> String {
        found.roles.get(role).map(|color| to_hex(*color)).unwrap_or_default()
    }

    #[test]
    fn reads_a_vs_code_theme_with_comments_and_trailing_commas() {
        let found = single(
            r##"// made by hand
            {
              "name": "Test // not a comment",
              "type": "dark",
              "colors": {
                "editor.background": "#102030", /* the window */
                "editor.foreground": "#EEE",
                "sideBar.background": "#0c1824",
                "button.background": "#4080ff",
                "editorError.foreground": "#ff000080",
                "contrastBorder": "#00000000",
                "terminal.ansiGreen": "nonsense",
              },
              "tokenColors": [
                { "settings": { "foreground": "#ffffff" } },
                { "scope": "comment.line, string.quoted", "settings": { "foreground": "#556677" } },
                { "scope": ["string", "keyword.control"], "settings": { "foreground": "#88cc66" }, },
              ],
            }"##,
        );
        assert_eq!((found.name.as_str(), found.format), ("Test // not a comment", "VS Code theme"));
        assert!(found.dark());
        assert_eq!(to_hex(found.bg), "#102030");
        assert_eq!(role(&found, "text"), "#eeeeee");
        assert_eq!(role(&found, "raised"), "#0c1824");
        assert_eq!(role(&found, "accent"), "#4080ff");
        assert_eq!(role(&found, "coral"), "#881018");
        assert_eq!(role(&found, "faint"), "#556677");
        assert_eq!(role(&found, "leaf"), "#88cc66");
        assert_eq!(role(&found, "violet"), "#88cc66");
        assert!(!found.roles.contains_key("line_strong"));
    }

    #[test]
    fn reads_base16_and_base24() {
        let old = "scheme: \"Pond\"\nauthor: \"me\"\nbase00: \"101418\" # window\nbase05: \"d0d4d8\"\nbase08: \"cc5544\"\nbase0B: \"77aa55\"\nbase0D: \"5588cc\"";
        let found = single(old);
        assert_eq!((found.name.as_str(), found.format), ("Pond", "base16 scheme"));
        assert_eq!(role(&found, "leaf"), "#77aa55");
        assert_eq!(role(&found, "lime"), "#5588cc");
        assert!(!found.roles.contains_key("violet"));

        let new = "system: base24\nname: Pond day\nvariant: light\npalette:\n  base00: \"#f8f8f4\"\n  base05: '#202428'\n  base10: '#ffffff'\n  base14: '#336622'";
        let found = single(new);
        assert_eq!((found.name.as_str(), found.format, found.dark()), ("Pond day", "base24 scheme", false));
        assert_eq!(role(&found, "moss"), "#336622");
        assert_eq!(to_hex(single(r##"{"name":"J","palette":{"base00":"#010203"}}"##).bg), "#010203");
    }

    #[test]
    fn reads_iterm_colours_and_both_of_its_modes() {
        let entry = |name: &str, r: &str| {
            format!(
                "<key>{name}</key>\n<dict><key>Color Space</key><string>sRGB</string>\n<key>Blue Component</key><real>0.2</real>\n<key>Green Component</key>\n<real>0</real><key>Red Component</key><integer>{r}</integer></dict>"
            )
        };
        let file = |entries: &[String]| {
            format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>{}</dict></plist>", entries.concat())
        };
        let found = single(&file(&[entry("Ansi 1 Color", "1"), entry("Background Color", "0")]));
        assert_eq!(to_hex(found.bg), "#000033");
        assert_eq!(role(&found, "coral"), "#ff0033");
        let both = read(&file(&[entry("Background Color (Dark)", "0"), entry("Background Color (Light)", "1")]));
        assert_eq!(both.unwrap().len(), 2);
        assert!(read(&file(&[entry("Ansi 1 Color", "1")])).is_err());
        assert!(read("<html><body>Hello</body></html>").is_err());
        assert!(read("<plist><dict><key>Background Color</key><dict>").is_err());
    }

    #[test]
    fn reads_windows_terminal_schemes_and_whole_settings() {
        let scheme = r##"{"name":"Quay","background":"#0B0F14","foreground":"#D8DEE6","purple":"#AA88DD","blue":"#5599EE","black":"#000000","brightBlack":"#667788","brightRed":"#EE7766"}"##;
        let found = single(scheme);
        assert_eq!(found.name, "Quay");
        assert_eq!(role(&found, "violet"), "#aa88dd");
        assert_eq!(role(&found, "faint"), "#667788");
        assert_eq!(role(&found, "coral"), "#ee7766");
        let settings =
            format!(r##"{{ "profiles": {{}}, "schemes": [{scheme}, 7, {{"name":"no window"}}, {scheme},] }}"##);
        assert_eq!(read(&settings).unwrap().len(), 2);
        assert!(read(r#"{"schemes":[]}"#).is_err());
    }

    #[test]
    fn reads_alacritty_ghostty_and_kitty() {
        let alacritty = "# Colors\n[window]\nopacity = 1\n[colors.primary]\nbackground = \"#1a1b1c\"\nforeground = '0xdddddd'\n[colors.normal]\nred = \"#cc6655\" # warm\n[colors.bright]\ngreen = \"#77cc88\"";
        let found = single(alacritty);
        assert_eq!((found.format, to_hex(found.bg)), ("Alacritty colours", "#1a1b1c".to_owned()));
        assert_eq!((role(&found, "text"), role(&found, "coral")), ("#dddddd".into(), "#cc6655".into()));
        assert_eq!(role(&found, "leaf"), "#77cc88");
        let inline = "[colors]\nprimary = { background = \"#fafafa\", foreground = \"#222222\" }";
        assert_eq!(role(&single(inline), "text"), "#222222");

        let ghostty = "palette = 1=#cc5555\npalette = 4=#5577cc\nbackground = 11151a\nforeground = e0e0e0\nselection-background = 223344";
        let found = single(ghostty);
        assert_eq!((found.format, role(&found, "lime")), ("Ghostty theme", "#5577cc".into()));
        assert_eq!(role(&found, "lifted"), "#223344");

        let kitty = "# vim:ft=kitty\n## name: Night quay\nbackground #11151a\nforeground   #e0e0e0\ncolor2 #55aa66";
        let found = single(kitty);
        assert_eq!((found.name.as_str(), found.format), ("Night quay", "Kitty theme"));
        assert_eq!(role(&found, "leaf"), "#55aa66");
    }

    #[test]
    fn broken_input_is_an_error_and_never_a_crash() {
        let samples = [
            "",
            "   ",
            "hello there",
            "{",
            "{\"colors\": {\"editor.background\": \"#10",
            "{\"colors\": 5}",
            "{\"colors\": {}, \"tokenColors\": 3}",
            "[1, 2]",
            "[colors.primary]\nforeground = \"#ffffff\"",
            "base00: zzzzzz",
            "color1 #ff0000",
            "palette = \npalette = =\n= =\n{ = {",
            "/* never closed",
            "// é",
            "<key>Background Color</key>",
            "<",
        ];
        for sample in samples {
            assert!(read(sample).is_err(), "{sample}");
        }
        assert!(color("#ééé").is_none() && color("#12345").is_none() && color("").is_none());
    }

    #[test]
    fn every_cut_of_a_file_is_survived() {
        let file = "/* ü */ {\"name\":\"ü\\\"\",\"colors\":{\"editor.background\":\"#102030\",},\"tokenColors\":[{\"scope\":\"a\"}]}";
        let plist = "<plist><dict><key>Background Color</key><dict><key>Red Component</key><real>0.5</real></dict></dict></plist>";
        for text in [file, plist] {
            for (at, _) in text.char_indices() {
                let _ = read(&text[..at]);
                let _ = read(&text[at..]);
            }
        }
        assert!(read(file).is_ok());
    }
}
