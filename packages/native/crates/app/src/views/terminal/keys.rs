//! Keys and mouse presses as the byte sequences a program expects.

/// The modifiers that change a key's sequence.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    pub meta: bool,
}

impl Mods {
    /// The xterm modifier parameter: 1 plus shift 1, alt 2, ctrl 4, meta 8.
    pub fn param(self) -> u8 {
        1 + self.shift as u8 + self.alt as u8 * 2 + self.ctrl as u8 * 4 + self.meta as u8 * 8
    }

    pub fn any(self) -> bool {
        self.shift || self.alt || self.ctrl || self.meta
    }
}

/// Terminal modes that change key sequences.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct KeyModes {
    pub app_cursor: bool,
    pub app_keypad: bool,
}

fn csi_mod(out: &mut Vec<u8>, code: &str, final_byte: u8, mods: Mods) {
    out.extend_from_slice(b"\x1b[");
    out.extend_from_slice(code.as_bytes());
    if mods.param() > 1 {
        if !code.is_empty() {
            out.push(b';');
        } else {
            out.extend_from_slice(b"1");
            out.push(b';');
        }
        out.extend_from_slice(mods.param().to_string().as_bytes());
    }
    out.push(final_byte);
}

fn tilde(out: &mut Vec<u8>, code: u8, mods: Mods) {
    out.extend_from_slice(b"\x1b[");
    out.extend_from_slice(code.to_string().as_bytes());
    if mods.param() > 1 {
        out.push(b';');
        out.extend_from_slice(mods.param().to_string().as_bytes());
    }
    out.push(b'~');
}

fn app_or_csi(out: &mut Vec<u8>, plain: u8, app: u8, modes: KeyModes, mods: Mods) {
    if mods.param() > 1 {
        csi_mod(out, "1", plain, mods);
        return;
    }
    if modes.app_cursor {
        out.extend_from_slice(b"\x1bO");
        out.push(app);
    } else {
        out.extend_from_slice(b"\x1b[");
        out.push(plain);
    }
}

/// The bytes for one key press, or nothing when the key has no sequence.
///
/// `key` is the key name (letters are lower case, specials are `up`, `f1`,
/// `pageup` and so on) and `key_char` is what the key would type, when it
/// types something.
pub fn escape_for(key: &str, key_char: Option<&str>, mods: Mods, modes: KeyModes) -> Option<Vec<u8>> {
    let name = key.to_ascii_lowercase();
    let mut out: Vec<u8> = Vec::new();
    let typed = key_char
        .map(|text| text.as_bytes().to_vec())
        .unwrap_or_else(|| if name.chars().count() == 1 { name.as_bytes().to_vec() } else { Vec::new() });

    // Keys with their own sequence in every mode.
    match name.as_str() {
        "enter" | "return" => {
            if mods.alt || mods.meta {
                out.push(0x1b);
            }
            out.push(b'\r');
            return Some(out);
        }
        "tab" => {
            if mods.shift && !mods.ctrl && !mods.alt && !mods.meta {
                return Some(b"\x1b[Z".to_vec());
            }
            if mods.shift || mods.ctrl && (mods.alt || mods.meta) {
                csi_mod(&mut out, "", b'Z', mods);
                return Some(out);
            }
            if mods.alt || mods.meta {
                out.push(0x1b);
            }
            out.push(b'\t');
            return Some(out);
        }
        "backspace" => {
            if mods.ctrl && !mods.alt && !mods.meta {
                return Some(vec![0x08]);
            }
            if mods.alt || mods.meta {
                out.push(0x1b);
            }
            out.push(0x7f);
            return Some(out);
        }
        "escape" => {
            out.push(0x1b);
            if mods.alt || mods.meta {
                out.push(0x1b);
            }
            return Some(out);
        }
        "up" | "arrowup" => {
            app_or_csi(&mut out, b'A', b'A', modes, mods);
            return Some(out);
        }
        "down" | "arrowdown" => {
            app_or_csi(&mut out, b'B', b'B', modes, mods);
            return Some(out);
        }
        "right" | "arrowright" => {
            app_or_csi(&mut out, b'C', b'C', modes, mods);
            return Some(out);
        }
        "left" | "arrowleft" => {
            app_or_csi(&mut out, b'D', b'D', modes, mods);
            return Some(out);
        }
        "home" => {
            app_or_csi(&mut out, b'H', b'H', modes, mods);
            return Some(out);
        }
        "end" => {
            app_or_csi(&mut out, b'F', b'F', modes, mods);
            return Some(out);
        }
        "insert" => {
            tilde(&mut out, 2, mods);
            return Some(out);
        }
        "delete" => {
            tilde(&mut out, 3, mods);
            return Some(out);
        }
        "pageup" => {
            tilde(&mut out, 5, mods);
            return Some(out);
        }
        "pagedown" => {
            tilde(&mut out, 6, mods);
            return Some(out);
        }
        _ => {}
    }

    if let Some(rest) = name.strip_prefix('f')
        && let Ok(number) = rest.parse::<u32>()
    {
        if (1..=35).contains(&number) {
            return Some(function_key(number, mods, modes));
        }
        return None;
    }

    // A key that types: ctrl makes a control byte, alt and meta prefix escape.
    if name == "space" {
        if mods.ctrl {
            out.push(0);
            if mods.alt || mods.meta {
                out.insert(0, 0x1b);
            }
            return Some(out);
        }
        if mods.alt || mods.meta {
            out.push(0x1b);
        }
        out.extend_from_slice(b" ");
        return Some(out);
    }

    if typed.is_empty() {
        return None;
    }

    if mods.ctrl {
        let ch = typed[0] as char;
        let byte = control_byte(ch)?;
        if mods.alt || mods.meta {
            out.push(0x1b);
        }
        out.push(byte);
        return Some(out);
    }

    if mods.alt || mods.meta {
        out.push(0x1b);
    }
    out.extend_from_slice(&typed);
    Some(out)
}

fn control_byte(ch: char) -> Option<u8> {
    match ch {
        '@' | ' ' => Some(0),
        'a'..='z' => Some(ch as u8 - b'a' + 1),
        'A'..='Z' => Some(ch as u8 - b'A' + 1),
        '[' => Some(27),
        '\\' => Some(28),
        ']' => Some(29),
        '^' => Some(30),
        '_' => Some(31),
        '?' => Some(127),
        '/' => None,
        _ => None,
    }
}

fn function_key(number: u32, mods: Mods, _modes: KeyModes) -> Vec<u8> {
    let mut out = Vec::new();
    match number {
        1..=4 => {
            let letter = b"PQRS"[number as usize - 1];
            if mods.param() > 1 {
                csi_mod(&mut out, "1", letter, mods);
            } else {
                out.extend_from_slice(b"\x1bO");
                out.push(letter);
            }
        }
        5..=12 => {
            let code = [15, 17, 18, 19, 20, 21, 23, 24][(number - 5) as usize];
            tilde(&mut out, code, mods);
        }
        _ => {}
    }
    out
}

/// Modifier bits for a mouse report: shift 4, alt 8, ctrl 16.
pub fn mouse_modifiers(mods: Mods) -> u8 {
    mods.shift as u8 * 4 + mods.alt as u8 * 8 + mods.ctrl as u8 * 16
}

/// One mouse report. `code` already carries the button and modifier bits;
/// `col` and `row` are zero based.
pub fn mouse_escape(code: u8, col: usize, row: usize, pressed: bool, sgr: bool, utf8: bool) -> Vec<u8> {
    if sgr {
        let tail = if pressed { 'M' } else { 'm' };
        return format!("\x1b[<{};{};{}{}", code, col + 1, row + 1, tail).into_bytes();
    }
    let button = if pressed { code } else { code % 32 + 3 };
    let mut out = vec![0x1b, b'[', b'M', button + 32];
    let coordinate = |value: usize| -> Vec<u8> {
        let v = (value + 1).min(223) + 32;
        if utf8 && v >= 128 {
            let mut buf = [0u8; 4];
            char::from_u32(v as u32).unwrap_or_default().encode_utf8(&mut buf).as_bytes().to_vec()
        } else {
            vec![v as u8]
        }
    };
    out.extend(coordinate(col));
    out.extend(coordinate(row));
    out
}

/// Text pasted into the terminal, wrapped for bracketed paste when asked.
/// Escape bytes are dropped so pasted text cannot drive the program.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let clean: String = text.chars().filter(|ch| *ch != '\x1b').collect();
    if bracketed {
        let mut out = b"\x1b[200~".to_vec();
        out.extend_from_slice(clean.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        clean.into_bytes()
    }
}

/// Whether the key only types a character: the input method owns these.
pub fn is_plain_char(key: &str, key_char: Option<&str>, mods: Mods) -> bool {
    if mods.any() || key_char.is_none() {
        return false;
    }
    let name = key.to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "enter"
            | "tab"
            | "escape"
            | "backspace"
            | "delete"
            | "insert"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "up"
            | "down"
            | "left"
            | "right"
            | "space"
    ) {
        return name == "space";
    }
    match name.strip_prefix('f') {
        Some(rest) => rest.parse::<u32>().is_err(),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(ctrl: bool, alt: bool, shift: bool) -> Mods {
        Mods { ctrl, alt, shift, meta: false }
    }
    fn plain() -> KeyModes {
        KeyModes::default()
    }
    fn esc(key: &str, ch: Option<&str>, m: Mods) -> Vec<u8> {
        escape_for(key, ch, m, plain()).unwrap()
    }

    #[test]
    fn plain_specials() {
        assert_eq!(esc("enter", None, Mods::default()), b"\r");
        assert_eq!(esc("tab", None, Mods::default()), b"\t");
        assert_eq!(esc("backspace", None, Mods::default()), vec![0x7f]);
        assert_eq!(esc("escape", None, Mods::default()), vec![0x1b]);
        assert_eq!(esc("up", None, Mods::default()), b"\x1b[A");
        assert_eq!(esc("home", None, Mods::default()), b"\x1b[H");
        assert_eq!(esc("delete", None, Mods::default()), b"\x1b[3~");
        assert_eq!(esc("pageup", None, Mods::default()), b"\x1b[5~");
        assert_eq!(esc("f1", None, Mods::default()), b"\x1bOP");
        assert_eq!(esc("f5", None, Mods::default()), b"\x1b[15~");
        assert_eq!(esc("f12", None, Mods::default()), b"\x1b[24~");
    }

    #[test]
    fn application_cursor_mode() {
        let app = KeyModes { app_cursor: true, app_keypad: false };
        assert_eq!(escape_for("up", None, Mods::default(), app).unwrap(), b"\x1bOA");
        assert_eq!(escape_for("home", None, Mods::default(), app).unwrap(), b"\x1bOH");
        // A modifier still uses the numbered form.
        assert_eq!(escape_for("up", None, mods(true, false, false), app).unwrap(), b"\x1b[1;5A");
    }

    #[test]
    fn modified_specials() {
        assert_eq!(esc("up", None, mods(true, false, false)), b"\x1b[1;5A");
        assert_eq!(esc("up", None, mods(false, false, true)), b"\x1b[1;2A");
        assert_eq!(esc("delete", None, mods(true, false, true)), b"\x1b[3;6~");
        assert_eq!(esc("f1", None, mods(false, true, false)), b"\x1b[1;3P");
        assert_eq!(esc("f5", None, mods(true, false, false)), b"\x1b[15;5~");
        assert_eq!(esc("tab", None, mods(false, false, true)), b"\x1b[Z");
    }

    #[test]
    fn control_and_alt_chars() {
        assert_eq!(esc("c", Some("c"), mods(true, false, false)), vec![3]);
        assert_eq!(esc("z", Some("z"), mods(true, false, false)), vec![26]);
        assert_eq!(esc("[", Some("["), mods(true, false, false)), vec![27]);
        assert_eq!(esc("space", Some(" "), mods(true, false, false)), vec![0]);
        assert_eq!(esc("c", Some("c"), mods(false, true, false)), b"\x1bc");
        assert_eq!(esc("C", Some("C"), mods(false, false, true)), b"C");
        assert_eq!(esc("backspace", None, mods(true, false, false)), vec![8]);
    }

    #[test]
    fn mouse_reports() {
        assert_eq!(mouse_escape(0, 0, 0, true, false, false), vec![0x1b, b'[', b'M', 32, 33, 33]);
        assert_eq!(mouse_escape(0, 4, 2, false, false, false), vec![0x1b, b'[', b'M', 35, 37, 35]);
        assert_eq!(mouse_escape(64, 9, 4, true, true, false), b"\x1b[<64;10;5M");
        assert_eq!(mouse_escape(64, 9, 4, false, true, false), b"\x1b[<64;10;5m");
    }

    #[test]
    fn paste_is_wrapped_and_sanitised() {
        assert_eq!(paste_bytes("hi\n", true), b"\x1b[200~hi\n\x1b[201~");
        assert_eq!(paste_bytes("a\x1bb", false), b"ab");
    }

    #[test]
    fn plain_chars_are_left_to_ime() {
        assert!(is_plain_char("a", Some("a"), Mods::default()));
        assert!(is_plain_char("f", Some("f"), Mods::default()));
        assert!(!is_plain_char("f1", None, Mods::default()));
        assert!(!is_plain_char("a", Some("a"), mods(true, false, false)));
        assert!(!is_plain_char("enter", Some("\n"), Mods::default()));
    }
}
