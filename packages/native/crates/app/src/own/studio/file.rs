//! A scheme as a small text file that people can read, edit and send to each other.

use std::fmt::Write;

use crate::own::studio::colour::{self, Hex};
use crate::own::studio::draft::{Draft, SEEDS, Side, known, seed_of};
use crate::settings::CustomScheme;
use crate::theme::{self, ROLES, SCHEMES};

/// Something the reader skipped, and where.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// Counted from 1. Zero is about the whole file.
    pub line: usize,
    pub text: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 { f.write_str(&self.text) } else { write!(f, "Line {}: {}", self.line, self.text) }
    }
}

#[derive(Debug)]
pub struct Read {
    pub name: String,
    pub draft: Draft,
    pub problems: Vec<Problem>,
}

/// The key of a mixed colour in the file: its label, so a reader knows what it is.
fn key_of(role: &str) -> String {
    let label = ROLES.iter().find(|(key, _)| *key == role).map_or(role, |(_, label)| label);
    // The seed already took this word.
    if role == "wood" { "tree_wood".to_owned() } else { plain(label) }
}

fn plain(text: &str) -> String {
    text.trim().trim_matches(['"', '\'']).to_lowercase().replace([' ', '-'], "_")
}

pub fn write(draft: &Draft, name: &str) -> String {
    let mut out = String::from("# BanyanCode colour scheme\n");
    let _ = writeln!(out, "name = {}", name.replace(['\n', '\r'], " ").trim());
    for (title, side) in [("dark", &draft.dark), ("light", &draft.light)] {
        let _ = writeln!(out, "\n[{title}]");
        for (seed, hex) in SEEDS.iter().zip(side.seeds) {
            let _ = writeln!(out, "{} = #{hex:06x}", seed.0);
        }
        if !side.own.is_empty() {
            out.push_str("# These are mixed from the ones above unless they are named here.\n");
        }
        for (role, hex) in &side.own {
            let _ = writeln!(out, "{} = #{hex:06x}", key_of(role));
        }
    }
    out
}

/// `#rrggbb` or `#rgb`, with or without quotes and a remark behind it.
fn color(text: &str) -> Option<Hex> {
    let first = text.split_whitespace().next()?;
    let digits = first.trim_matches(['"', '\'', ',', ';']).trim_start_matches('#');
    if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let long = match digits.len() {
        6 => digits.to_owned(),
        3 => digits.chars().flat_map(|digit| [digit, digit]).collect(),
        _ => return None,
    };
    Hex::from_str_radix(&long, 16).ok()
}

enum Slot {
    Seed(usize),
    Role(&'static str),
}

fn slot(key: &str) -> Option<Slot> {
    if let Some(ix) = SEEDS.iter().position(|seed| seed.0 == key || plain(seed.1) == key) {
        return Some(Slot::Seed(ix));
    }
    let role = ROLES.iter().map(|(role, _)| *role).find(|role| *role == key || key_of(role) == key)?;
    Some(seed_of(role).map_or(Slot::Role(role), Slot::Seed))
}

#[derive(Default)]
struct Found {
    seeds: [Option<Hex>; 10],
    own: Vec<(&'static str, Hex)>,
}

impl Found {
    fn is_empty(&self) -> bool {
        self.own.is_empty() && self.seeds.iter().all(Option::is_none)
    }

    fn side(&self, title: &str, dark: bool, problems: &mut Vec<Problem>) -> Side {
        let mut side = Side::from_palette(&SCHEMES[0].palette(dark));
        let missing: Vec<_> =
            SEEDS.iter().zip(&self.seeds).filter(|(_, seed)| seed.is_none()).map(|(seed, _)| seed.0).collect();
        for (into, seed) in side.seeds.iter_mut().zip(self.seeds) {
            *into = seed.unwrap_or(*into);
        }
        side.own.extend(self.own.iter().copied());
        if !missing.is_empty() {
            let text = format!("[{title}] has no {}. Those come from Neutral.", missing.join(", "));
            problems.push(Problem { line: 0, text });
        }
        side
    }
}

/// The largest scheme text that will be read, pasted or opened.
pub const LARGEST: usize = 256 * 1024;

/// Reads the text file or the app's JSON export. Skips what it does not know and says so.
pub fn read(text: &str) -> Result<Read, String> {
    if text.len() > LARGEST {
        return Err("That text is too long to be a scheme file.".to_owned());
    }
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Err("There is no text to read.".to_owned());
    }
    if text.trim_start().starts_with('{') {
        return read_json(text);
    }
    let mut name = String::new();
    let mut problems = Vec::new();
    let mut sides = [Found::default(), Found::default()];
    let mut section: Option<usize> = None;
    let mut lost = false;
    for (ix, line) in text.lines().enumerate() {
        let (line_number, line) = (ix + 1, line.trim());
        let mut problem = |text: String| problems.push(Problem { line: line_number, text });
        if line.is_empty() || line.starts_with(['#', ';']) || line.starts_with("//") {
            continue;
        }
        if let Some(title) = line.strip_prefix('[') {
            let title = plain(title.split(']').next().unwrap_or_default());
            section = match title.as_str() {
                "dark" => Some(0),
                "light" => Some(1),
                _ => None,
            };
            lost = section.is_none();
            if lost {
                problem(format!("[{}] is not a section. Use [dark] or [light].", short(&title)));
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=').or_else(|| line.split_once(':')) else {
            problem(format!("\"{}\" is not a colour line. Write it like text = #ececec.", short(line)));
            continue;
        };
        let key = plain(key);
        if key == "name" {
            name = value.trim().trim_matches('"').trim().to_owned();
            continue;
        }
        if lost {
            continue;
        }
        let Some(section) = section else {
            problem(format!("\"{}\" comes before [dark] or [light], so it was skipped.", short(&key)));
            continue;
        };
        let Some(slot) = slot(&key) else {
            problem(format!("\"{}\" is not a colour this app has.", short(&key)));
            continue;
        };
        let Some(hex) = color(value) else {
            problem(format!("\"{}\" is not a colour. Write it like #1a2b3c.", short(value.trim())));
            continue;
        };
        match slot {
            Slot::Seed(seed) => {
                if sides[section].seeds[seed].replace(hex).is_some() {
                    problem(format!("\"{key}\" is there twice. The last one counts."));
                }
            }
            Slot::Role(role) => sides[section].own.push((role, hex)),
        }
    }
    let [dark, light] = sides;
    let draft = match (dark.is_empty(), light.is_empty()) {
        (true, true) => {
            let reason = problems.first().map(|problem| format!(" {problem}")).unwrap_or_default();
            return Err(format!("There are no colours in this text.{reason}"));
        }
        (false, false) => {
            Draft { dark: dark.side("dark", true, &mut problems), light: light.side("light", false, &mut problems) }
        }
        (false, true) => {
            let dark = dark.side("dark", true, &mut problems);
            problems.push(Problem { line: 0, text: "There is no [light], so it was made to match [dark].".to_owned() });
            Draft { light: dark.counterpart(), dark }
        }
        (true, false) => {
            let light = light.side("light", false, &mut problems);
            problems.push(Problem { line: 0, text: "There is no [dark], so it was made to match [light].".to_owned() });
            Draft { dark: light.counterpart(), light }
        }
    };
    Ok(Read { name, draft, problems })
}

fn read_json(text: &str) -> Result<Read, String> {
    let scheme: CustomScheme =
        serde_json::from_str(text).map_err(|error| format!("Line {}: this is not a scheme export.", error.line()))?;
    let mut problems = Vec::new();
    let mut found = 0;
    let mut side = |colors: &std::collections::BTreeMap<String, String>, dark: bool| {
        let mut palette = SCHEMES[0].palette(dark);
        for (role, hex) in colors {
            let (Some(role), Some(color)) = (known(role), theme::parse_hex(hex)) else {
                let text = format!("\"{}\" was skipped, this app has no such colour.", short(role));
                problems.push(Problem { line: 0, text });
                continue;
            };
            found += 1;
            palette.set(role, colour::hsla(colour::hex(color)));
        }
        Side::from_palette(&palette)
    };
    let draft = Draft { dark: side(&scheme.dark, true), light: side(&scheme.light, false) };
    if found == 0 {
        return Err("That scheme has no colours this app can read.".to_owned());
    }
    Ok(Read { name: scheme.name.trim().to_owned(), draft, problems })
}

fn short(text: &str) -> String {
    let mut cut: String = text.chars().take(24).collect();
    if cut.len() < text.len() {
        cut.push_str("...");
    }
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_back_exactly() {
        for seed in 0..20 {
            let mut draft = Draft::shuffled(seed);
            draft.dark.set("raised", 0x202428);
            draft.light.set("wood", 0x99775a);
            let text = write(&draft, "Early = light");
            let back = read(&text).unwrap();
            assert_eq!(back.problems, []);
            assert_eq!((back.name.as_str(), back.draft), ("Early = light", draft));
        }
    }

    #[test]
    fn every_colour_has_its_own_key() {
        let mut keys: Vec<String> = SEEDS.iter().map(|seed| seed.0.to_owned()).collect();
        keys.extend(ROLES.iter().map(|(role, _)| *role).filter(|role| seed_of(role).is_none()).map(key_of));
        let count = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), count);
    }

    #[test]
    fn mistakes_are_named_by_line_and_cost_only_themselves() {
        let text = "\u{feff}name: \"Mine\"\r\ntext = #ffffff\r\n[Dark]\r\nWindow = #123  # a remark\r\ntext=#zzzzzz\r\nblah\r\nnope = #ffffff\r\ntext = 'ABCDEF'\r\ntext = #fefefe\r\n[night]\r\nwindow = #ffffff\r\n[light]\r\nwindow = #ffffff";
        let read = read(text).unwrap();
        assert_eq!(read.name, "Mine");
        assert_eq!(read.draft.dark.seeds[0], 0x112233);
        assert_eq!(read.draft.dark.seeds[1], 0xfefefe);
        assert_eq!(read.draft.light.seeds[0], 0xffffff);
        let lines: Vec<_> = read.problems.iter().map(|problem| problem.line).collect();
        assert_eq!(lines, [2, 5, 6, 7, 9, 10, 0, 0]);
        assert_eq!(read.problems[1].to_string(), "Line 5: \"#zzzzzz\" is not a colour. Write it like #1a2b3c.");
    }

    #[test]
    fn one_mode_is_enough() {
        let read = read("[light]\nwindow = #fdf6e3\nmain_action = #268bd2\n").unwrap();
        assert!(colour::is_dark(read.draft.dark.seeds[0]));
        assert_eq!(read.draft.light.seeds[0], 0xfdf6e3);
    }

    #[test]
    fn text_without_colours_is_refused_in_words() {
        for text in ["", "  \n", "hello", "{", "{}", "[dark]\n", "name = x", "[1, 2]"] {
            assert!(read(text).is_err(), "{text}");
        }
        assert_eq!(read("{\n\"name\": 3 }").unwrap_err(), "Line 2: this is not a scheme export.");
    }

    #[test]
    fn the_settings_export_opens_as_well() {
        let mut draft = Draft::shuffled(9);
        draft.dark.set("faint", 0x9a9a9a);
        let json = serde_json::to_string_pretty(&draft.scheme("Shared")).unwrap();
        let back = read(&json).unwrap();
        assert_eq!((back.name.as_str(), &back.draft), ("Shared", &draft));
        let partial = read(r##"{"name":"","dark":{"bg":"#000000","spare":"#ffffff"}}"##).unwrap();
        assert_eq!((partial.draft.dark.seeds[0], partial.problems.len()), (0, 1));
    }
}
