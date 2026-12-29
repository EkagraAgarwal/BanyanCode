//! Shortcuts as a small text file, one action per line: `OpenPalette = main-k or main-shift-p`.

use std::collections::BTreeMap;

use super::clash::Row;
use super::stroke::Keys;

const NONE: &str = "none";

pub fn write(rows: &[Row]) -> String {
    let mut text = String::from(
        "# BanyanCode shortcuts. One action per line, \"or\" between several shortcuts.\n\
         # \"main\" is cmd on a Mac and ctrl elsewhere. Two keys in a row make a chord.\n",
    );
    for row in rows {
        let keys: Vec<String> = row.keys.iter().map(Keys::text).collect();
        let keys = if keys.is_empty() { NONE.to_owned() } else { keys.join(" or ") };
        text.push_str(&format!("\n# {}\n{} = {keys}\n", row.label, row.id));
    }
    text
}

#[derive(Debug, Default, PartialEq)]
pub struct Read {
    pub keys: BTreeMap<String, Vec<Keys>>,
    /// Lines that name nothing here or hold no usable shortcut.
    pub skipped: usize,
}

/// Takes what it understands. Actions may be named by id or by the words on screen.
pub fn read(text: &str, rows: &[Row], mac: bool) -> Read {
    let mut found = Read::default();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let Some((name, keys)) = line.split_once('=') else {
            found.skipped += 1;
            continue;
        };
        let name = name.trim().trim_matches('"');
        let short = name.rsplit("::").next().unwrap_or(name);
        let Some(row) = rows.iter().find(|row| row.id == short || row.label.to_lowercase() == name.to_lowercase())
        else {
            found.skipped += 1;
            continue;
        };
        let keys = keys.trim().trim_matches('"');
        let entry = found.keys.entry(row.id.clone()).or_default();
        if keys.is_empty() || keys.eq_ignore_ascii_case(NONE) {
            continue;
        }
        for part in keys.split(" or ") {
            match Keys::parse(part, mac).filter(Keys::is_usable) {
                Some(keys) if entry.contains(&keys) => {}
                Some(keys) => entry.push(keys),
                None => found.skipped += 1,
            }
        }
        if entry.is_empty() {
            // Only broken keys: better the shortcut it had than none.
            found.keys.remove(&row.id);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Row> {
        let row = |id: &str, label: &str, keys: &[&str]| Row {
            id: id.into(),
            label: label.to_owned().into(),
            keys: keys.iter().filter_map(|text| Keys::parse(text, false)).collect(),
            changed: false,
            own: false,
        };
        vec![
            row("OpenPalette", "Command palette", &["main-k", "main-shift-p"]),
            row("StopAgent", "Stop the agent", &["main-="]),
            row("focus.toggle", "Focus mode", &[]),
        ]
    }

    #[test]
    fn a_written_file_reads_back_the_same() {
        let rows = rows();
        let read = read(&write(&rows), &rows, false);
        assert_eq!(read.skipped, 0);
        for row in &rows {
            assert_eq!(read.keys[&row.id], row.keys);
        }
    }

    #[test]
    fn a_messy_file_gives_what_it_can() {
        let text = "\u{feff}# mine\nbanyan::OpenPalette = Ctrl+P\nstop the agent=\"alt-q or wat or p\"\nNope = main-1\ngarbage\n\
                    Focus mode = zzz";
        let read = read(text, &rows(), false);
        assert_eq!(read.keys.len(), 2);
        assert_eq!(read.keys["OpenPalette"][0].text(), "main-p");
        assert_eq!(read.keys["StopAgent"].iter().map(Keys::text).collect::<Vec<_>>(), ["alt-q"]);
        assert_eq!(read.skipped, 6);
    }

    #[test]
    fn none_takes_a_shortcut_away() {
        assert_eq!(read("OpenPalette = none", &rows(), false).keys["OpenPalette"], []);
    }
}
