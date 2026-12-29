//! Keys as text: `main-shift-p`, or two of them for a chord. "main" is cmd on a Mac and ctrl elsewhere,
//! so one file works on both.

use gpui_kit::component::kbd::Kbd;
use gpui_kit::{Keystroke, Modifiers};

pub const MAC: bool = cfg!(target_os = "macos");

const NAMED: &[&str] = &[
    "enter",
    "escape",
    "space",
    "tab",
    "backspace",
    "delete",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "up",
    "down",
    "left",
    "right",
    // The Windows names for the browser and menu keys.
    "back",
    "forward",
    "menu",
];

/// One press: held keys and the key itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Stroke {
    pub main: bool,
    /// The ctrl key of a Mac. Elsewhere ctrl is the main key.
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// The Windows or super key. On a Mac that one is the main key.
    pub system: bool,
    pub function: bool,
    pub key: String,
}

impl Stroke {
    /// Reads `main-k`, `ctrl-shift-p`, `Ctrl+Shift+P` and the like. Nothing for anything else.
    pub fn parse(text: &str, mac: bool) -> Option<Self> {
        let text = text.trim();
        let last = text.chars().next_back()?;
        let joined = text[..text.len() - last.len_utf8()].replace('+', "-");
        let joined = format!("{joined}{last}");
        let mut rest = joined.as_str();
        let mut stroke = Self::default();
        while let Some((held, tail)) = rest.split_once('-').filter(|(held, tail)| !held.is_empty() && !tail.is_empty())
        {
            match held.trim().to_ascii_lowercase().as_str() {
                "main" | "mod" | "secondary" => stroke.main = true,
                "ctrl" | "control" if mac => stroke.ctrl = true,
                "ctrl" | "control" => stroke.main = true,
                "cmd" | "command" | "super" | "win" | "meta" if mac => stroke.main = true,
                "cmd" | "command" | "super" | "win" | "meta" => stroke.system = true,
                "alt" | "option" | "opt" => stroke.alt = true,
                "shift" => stroke.shift = true,
                "fn" => stroke.function = true,
                _ => return None,
            }
            rest = tail;
        }
        stroke.key = key_name(rest)?;
        Some(unshift(stroke))
    }

    pub fn of(typed: &Keystroke, mac: bool) -> Option<Self> {
        let held = typed.modifiers;
        // On Windows AltGr arrives as ctrl+alt. When it types a character (the key on the cap
        // is not the character that came out) that press is typing, not a shortcut.
        if !mac
            && held.control
            && held.alt
            && typed.key_char.as_deref().is_some_and(|typed_char| typed_char != typed.key.as_str())
        {
            return None;
        }
        let mut stroke = Self {
            main: if mac { held.platform } else { held.control },
            ctrl: mac && held.control,
            alt: held.alt,
            shift: held.shift,
            system: !mac && held.platform,
            function: held.function,
            key: key_name(&typed.key)?,
        };
        if stroke.key.len() == 1 && stroke.key.as_bytes()[0].is_ascii_uppercase() {
            stroke.shift = true;
            stroke.key = stroke.key.to_ascii_lowercase();
        }
        Some(unshift(stroke))
    }

    pub fn keystroke(&self, mac: bool) -> Keystroke {
        Keystroke {
            modifiers: Modifiers {
                control: if mac { self.ctrl } else { self.main },
                platform: if mac { self.main } else { self.system },
                alt: self.alt,
                shift: self.shift,
                function: self.function,
            },
            key: self.key.clone(),
            key_char: None,
        }
    }

    fn join(&self, main: &str, system: &str) -> String {
        let held = [
            (self.main, main),
            (self.ctrl, "ctrl"),
            (self.alt, "alt"),
            (self.shift, "shift"),
            (self.system, system),
            (self.function, "fn"),
        ];
        let mut text = String::new();
        for (_, name) in held.into_iter().filter(|(on, _)| *on) {
            text.push_str(name);
            text.push('-');
        }
        text + &self.key
    }

    /// True for a key that would otherwise type or move something.
    fn is_plain(&self) -> bool {
        let function_key = self.key.len() > 1 && self.key.starts_with('f') && self.key[1..].parse::<u8>().is_ok();
        !(self.main || self.ctrl || self.alt || self.system || function_key)
    }
}

/// The unshifted key under a shifted punctuation or digit character, on a US layout.
/// Windows reports the shifted character and drops the shift flag, so `:`` would never
/// match the `;` a binding names without this.
fn shifted_base(key: &str) -> Option<&'static str> {
    Some(match key {
        "!" => "1",
        "@" => "2",
        "#" => "3",
        "$" => "4",
        "%" => "5",
        "^" => "6",
        "&" => "7",
        "*" => "8",
        "(" => "9",
        ")" => "0",
        "_" => "-",
        "+" => "=",
        "{" => "[",
        "}" => "]",
        "|" => "\\",
        ":" => ";",
        "\"" => "'",
        "<" => ",",
        ">" => ".",
        "?" => "/",
        "~" => "`",
        _ => return None,
    })
}

fn unshift(mut stroke: Stroke) -> Stroke {
    if let Some(base) = shifted_base(&stroke.key) {
        stroke.shift = true;
        stroke.key = base.to_owned();
    }
    stroke
}

fn key_name(text: &str) -> Option<String> {
    let name = text.to_lowercase();
    let name = match name.as_str() {
        "esc" => "escape",
        "return" => "enter",
        "del" => "delete",
        "ins" => "insert",
        "pgup" => "pageup",
        "pgdn" | "pgdown" => "pagedown",
        "comma" => ",",
        "period" | "dot" => ".",
        "plus" => "+",
        "minus" => "-",
        "slash" => "/",
        "backquote" | "grave" => "`",
        "apps" => "menu",
        "browserback" => "back",
        "browserforward" => "forward",
        "spacebar" => "space",
        other => other,
    };
    let single = name.chars().count() == 1 && !name.chars().any(|c| c.is_whitespace() || c.is_control());
    let function = name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n));
    (single || function || NAMED.contains(&name)).then(|| name.to_owned())
}

/// One shortcut: a single press, or two in a row.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Keys(pub Vec<Stroke>);

pub const LONGEST: usize = 2;

impl Keys {
    pub fn parse(text: &str, mac: bool) -> Option<Self> {
        let strokes: Option<Vec<Stroke>> = text.split_whitespace().map(|part| Stroke::parse(part, mac)).collect();
        strokes.filter(|strokes| (1..=LONGEST).contains(&strokes.len())).map(Self)
    }

    /// The form kept in settings and files.
    pub fn text(&self) -> String {
        self.0.iter().map(|stroke| stroke.join("main", "super")).collect::<Vec<_>>().join(" ")
    }

    /// The form GPUI reads.
    pub fn binding(&self, mac: bool) -> String {
        let main = if mac { "cmd" } else { "ctrl" };
        self.0.iter().map(|stroke| stroke.join(main, "super")).collect::<Vec<_>>().join(" ")
    }

    /// The form people read: `Ctrl+K Ctrl+T`.
    pub fn label(&self) -> String {
        label(&self.0)
    }

    pub fn starts(&self, strokes: &[Stroke]) -> bool {
        self.0.starts_with(strokes)
    }

    /// A shortcut that starts with a plain letter would make that letter impossible to type.
    pub fn is_usable(&self) -> bool {
        self.0.first().is_some_and(|stroke| !stroke.is_plain())
    }
}

pub fn label(strokes: &[Stroke]) -> String {
    strokes.iter().map(|stroke| Kbd::format(&stroke.keystroke(MAC))).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_key_follows_the_platform() {
        let keys = Keys::parse("main-shift-p", false).unwrap();
        assert_eq!(keys, Keys::parse("Ctrl+Shift+P", false).unwrap());
        assert_eq!(keys.binding(false), "ctrl-shift-p");
        assert_eq!(keys.binding(true), "cmd-shift-p");
        assert_eq!(Keys::parse("ctrl-x", true).unwrap().binding(true), "ctrl-x");
        assert_eq!(Keys::parse("cmd-x", true).unwrap().text(), "main-x");
        assert_eq!(Keys::parse("super-x", false).unwrap().text(), "super-x");
    }

    #[test]
    fn text_survives_a_round_trip() {
        for text in
            ["main-k main-t", "main--", "main-shift-=", "alt-shift-f5", "main-,", "f9", "main-space t", "main-`"]
        {
            for mac in [false, true] {
                assert_eq!(Keys::parse(text, mac).map(|keys| keys.text()).as_deref(), Some(text));
            }
        }
    }

    #[test]
    fn typed_keys_match_their_text() {
        for mac in [false, true] {
            for text in ["main-shift-g", "alt-1", "main-space", "ctrl-x"] {
                let stroke = Stroke::parse(text, mac).unwrap();
                assert_eq!(Stroke::of(&stroke.keystroke(mac), mac), Some(stroke));
            }
        }
        let control = Keystroke { modifiers: Modifiers::default(), key: "control".into(), key_char: None };
        assert_eq!(Stroke::of(&control, false), None);
    }

    #[test]
    fn windows_names_and_shifted_keys_read_the_same() {
        // Windows reports the shifted character without the shift flag.
        let colon = Keystroke {
            modifiers: Modifiers { control: true, ..Default::default() },
            key: ":".into(),
            key_char: Some(":".into()),
        };
        assert_eq!(Stroke::of(&colon, false), Some(Stroke::parse("main-shift-;", false).unwrap()));
        assert_eq!(Keys::parse("ctrl-:", false), Keys::parse("main-shift-;", false));
        assert_eq!(Keys::parse("main-+", false), Keys::parse("main-shift-=", false));
        assert_eq!(Keys::parse("ctrl-P", false), Keys::parse("ctrl-p", false));
        assert_eq!(Keys::parse("main-menu", false).unwrap().0[0].key, "menu");
        assert_eq!(Keys::parse("main-back", false).unwrap().0[0].key, "back");
        // AltGr that types a character is not a shortcut.
        let altgr = Keystroke {
            modifiers: Modifiers { control: true, alt: true, ..Default::default() },
            key: "q".into(),
            key_char: Some("@".into()),
        };
        assert_eq!(Stroke::of(&altgr, false), None);
        let chord = Keystroke {
            modifiers: Modifiers { control: true, alt: true, ..Default::default() },
            key: "q".into(),
            key_char: None,
        };
        assert_eq!(Stroke::of(&chord, false), Stroke::parse("ctrl-alt-q", false));
    }

    #[test]
    fn nonsense_is_refused() {
        for text in ["", "  ", "main-", "banana", "main-banana", "hyper-k", "a b c", "-", "f99"] {
            let keys = Keys::parse(text, false);
            assert!(keys.is_none() || !keys.as_ref().is_some_and(Keys::is_usable), "{text}: {keys:?}");
        }
        assert!(!Keys::parse("p", false).unwrap().is_usable());
        assert!(!Keys::parse("shift-p", false).unwrap().is_usable());
        assert!(!Keys::parse("enter", false).unwrap().is_usable());
        assert!(Keys::parse("f5", false).unwrap().is_usable());
        assert!(Keys::parse("alt-x t", false).unwrap().is_usable());
    }
}
