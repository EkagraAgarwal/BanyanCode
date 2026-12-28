//! What gets in the way of a shortcut, and who wins, in plain words.

use gpui_kit::SharedString;

use super::stroke::{Keys, Stroke};

/// An action with its shortcuts as they stand.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub label: SharedString,
    pub keys: Vec<Keys>,
    /// Differs from what the app comes with.
    pub changed: bool,
    /// Comes from an optional feature.
    pub own: bool,
}

/// A shortcut this screen does not manage: the ones of text fields and menus.
#[derive(Clone, Debug, PartialEq)]
pub struct Fixed {
    pub keys: Keys,
    pub action: String,
    /// Only works while typing in a text field.
    pub typing: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// Something stops working, as opposed to something worth knowing.
    pub warn: bool,
    pub text: String,
    /// Actions that lost these keys to this one.
    pub losers: Vec<String>,
}

/// Every shortcut in the order it is bound. GPUI prefers later ones: a chord is only reachable when it
/// comes after the short shortcut it starts with, and the user's own choice beats a default.
pub fn ordered(rows: &[Row]) -> Vec<(&Keys, &Row)> {
    let mut all: Vec<(&Keys, &Row)> =
        rows.iter().flat_map(|row| row.keys.iter().map(move |keys| (keys, row))).collect();
    all.sort_by_key(|(keys, row)| (keys.0.len(), row.changed));
    all
}

pub fn problems(row: &Row, keys: &Keys, rows: &[Row], fixed: &[Fixed]) -> Vec<Problem> {
    let mut found = Vec::new();
    let mut say = |warn, text: String| found.push(Problem { warn, text, losers: Vec::new() });
    let all = ordered(rows);
    let winner = all.iter().rev().find(|(other, _)| *other == keys).map(|(_, winner)| *winner);
    let same: Vec<&Row> =
        all.iter().filter(|(other, owner)| *other == keys && owner.id != row.id).map(|(_, owner)| *owner).collect();
    match winner.filter(|_| !same.is_empty()) {
        Some(winner) if winner.id == row.id => {
            say(true, format!("{} is also set for {}. This one wins.", keys.label(), names(&same)));
        }
        Some(winner) => {
            say(true, format!("{} is also set for \"{}\", which wins.", keys.label(), winner.label));
        }
        None => {}
    }
    if let Some(problem) = found.first_mut().filter(|_| winner.is_some_and(|winner| winner.id == row.id)) {
        problem.losers = same.iter().map(|row| row.id.clone()).collect();
    }
    let mut say = |warn, text: String| found.push(Problem { warn, text, losers: Vec::new() });
    let longer: Vec<&Row> = all
        .iter()
        .filter(|(other, _)| other.0.len() > keys.0.len() && other.starts(&keys.0))
        .map(|(_, owner)| *owner)
        .collect();
    if !longer.is_empty() {
        say(false, format!("{} also starts {}, so it waits a second before it runs.", keys.label(), names(&longer)));
    }
    if keys.0.len() > 1
        && let Some((first, owner)) = all.iter().find(|(other, _)| other.0.len() == 1 && keys.starts(&other.0))
    {
        say(false, format!("Press the second key within a second, or {} runs \"{}\".", first.label(), owner.label));
    }
    for other in fixed {
        let whole = other.keys == *keys;
        if !whole && !(keys.0.len() > 1 && keys.starts(&other.keys.0)) {
            continue;
        }
        let Some((use_for, vital)) = purpose(&other.action, other.typing) else { continue };
        let pressed = other.keys.label();
        if whole {
            let text = format!("Text fields use {pressed} for {use_for}. While you type, this shortcut wins.");
            say(vital, text);
        } else {
            say(false, format!("Text fields use {pressed} for {use_for}, which will wait a second for the next key."));
        }
        break;
    }
    if let Some(first) = keys.0.first() {
        if let Some((use_for, vital)) = terminal(first).filter(|(_, vital)| *vital || keys.0.len() == 1) {
            say(
                vital && keys.0.len() == 1,
                format!(
                    "Programs in the terminal use {} to {use_for}. This shortcut takes it.",
                    Keys(vec![first.clone()]).label()
                ),
            );
        }
        if let Some(owner) = system(first, std::env::consts::OS) {
            say(true, format!("{owner} usually keeps this for itself, so it may never reach the app."));
        }
    }
    found
}

fn names(rows: &[&Row]) -> String {
    let mut names: Vec<String> = rows.iter().map(|row| format!("\"{}\"", row.label)).collect();
    names.dedup();
    if names.len() > 2 {
        let more = names.len() - 1;
        return format!("{} and {more} more", names[0]);
    }
    names.join(" and ")
}

/// What a built-in shortcut is for, and whether losing it hurts. Nothing for ones nobody misses.
fn purpose(action: &str, typing: bool) -> Option<(&'static str, bool)> {
    if !typing {
        return None;
    }
    let known = match action.rsplit("::").next().unwrap_or_default() {
        "Copy" => ("copying", true),
        "Cut" => ("cutting", true),
        "Paste" => ("pasting", true),
        "Undo" => ("undo", true),
        "Redo" => ("redo", false),
        "SelectAll" => ("selecting everything", true),
        "Search" => ("finding text", false),
        "Replace" => ("replacing text", false),
        "MoveToPreviousWord" | "MoveToNextWord" => ("moving by a word", false),
        "DeleteToPreviousWordStart" | "DeleteToNextWordEnd" => ("deleting a word", false),
        "Indent" | "Outdent" => ("indenting", false),
        _ => return None,
    };
    Some(known)
}

/// What shells and terminal programs do with a ctrl key.
fn terminal(stroke: &Stroke) -> Option<(&'static str, bool)> {
    let control = if super::stroke::MAC { stroke.ctrl && !stroke.main } else { stroke.main };
    if !control || stroke.alt || stroke.shift || stroke.system {
        return None;
    }
    let known = match stroke.key.as_str() {
        "c" => ("stop", true),
        "d" => ("end their input", true),
        "z" => ("pause", true),
        "r" => ("search your history", false),
        "a" => ("go to the start of the line", false),
        "e" => ("go to the end of the line", false),
        "w" => ("delete a word", false),
        "u" => ("clear the line", false),
        "k" => ("cut the rest of the line", false),
        "l" => ("clear the screen", false),
        _ => return None,
    };
    Some(known)
}

/// Who takes these keys before any app sees them.
fn system(stroke: &Stroke, os: &str) -> Option<&'static str> {
    let Stroke { main, ctrl, alt, shift, system, .. } = *stroke;
    let key = stroke.key.as_str();
    match os {
        "macos" => {
            let taken = (main && !alt && !ctrl && matches!(key, "tab" | "space" | "q" | "h" | "m" | "`"))
                || (main && shift && matches!(key, "3" | "4" | "5"))
                || (main && alt && matches!(key, "escape" | "d"))
                || (ctrl && matches!(key, "space" | "up" | "down" | "left" | "right"));
            taken.then_some("macOS")
        }
        "windows" => {
            let taken = system
                || (alt && !main && matches!(key, "tab" | "f4" | "space" | "escape"))
                || (main && key == "escape")
                || (main && alt && matches!(key, "delete" | "tab"));
            taken.then_some("Windows")
        }
        _ => {
            let taken = system
                || (alt && !main && matches!(key, "tab" | "f4" | "f2" | "space"))
                || (main && alt && matches!(key, "t" | "delete" | "up" | "down" | "left" | "right"));
            taken.then_some("The desktop")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(text: &str) -> Keys {
        Keys::parse(text, false).unwrap()
    }

    fn row(id: &str, texts: &[&str], changed: bool) -> Row {
        Row {
            id: id.into(),
            label: id.to_owned().into(),
            keys: texts.iter().map(|text| keys(text)).collect(),
            changed,
            own: false,
        }
    }

    fn said(rows: &[Row], ix: usize, fixed: &[Fixed]) -> Vec<Problem> {
        problems(&rows[ix], &rows[ix].keys[0], rows, fixed)
    }

    #[test]
    fn the_changed_one_wins_a_tie_and_both_are_told() {
        let rows = [row("Mine", &["main-shift-n"], true), row("Stock", &["main-shift-n"], false)];
        assert_eq!(ordered(&rows).last().unwrap().1.id, "Mine");
        let (mine, stock) = (said(&rows, 0, &[]), said(&rows, 1, &[]));
        assert!(mine[0].warn && mine[0].text.ends_with("This one wins."));
        assert_eq!((mine[0].losers.as_slice(), stock[0].losers.len()), (&["Stock".to_owned()][..], 0));
        assert!(stock[0].warn && stock[0].text.ends_with("\"Mine\", which wins."));
    }

    #[test]
    fn chords_bind_after_the_short_shortcut_they_start_with() {
        let rows = [row("Chord", &["main-j main-t"], true), row("Short", &["main-j"], true)];
        let order: Vec<_> = ordered(&rows).into_iter().map(|(_, row)| row.id.as_str()).collect();
        assert_eq!(order, ["Short", "Chord"]);
        assert!(said(&rows, 1, &[])[0].text.contains("waits a second"));
        assert!(said(&rows, 0, &[])[0].text.contains("within a second"));
        assert!(said(&rows, 0, &[]).iter().chain(&said(&rows, 1, &[])).all(|problem| !problem.warn));
    }

    #[test]
    fn text_fields_and_the_terminal_are_named() {
        let copy = Fixed { keys: keys("main-c"), action: "input::Copy".into(), typing: true };
        let rows = [row("A", &["main-c"], true), row("B", &["main-c x"], true)];
        let whole = problems(&rows[0], &rows[0].keys[0], &rows[..1], std::slice::from_ref(&copy));
        assert!(whole.iter().any(|problem| problem.warn && problem.text.contains("copying")));
        let chord = problems(&rows[1], &rows[1].keys[0], &rows[1..], &[copy]);
        assert!(chord.iter().any(|problem| !problem.warn && problem.text.contains("copying")));
    }

    #[test]
    fn a_free_shortcut_has_nothing_to_say() {
        let rows = [row("A", &["main-shift-y"], true), row("B", &["main-k"], false)];
        assert_eq!(said(&rows, 0, &[]), []);
    }

    #[test]
    fn systems_keep_their_own_keys() {
        let of = |text: &str, os: &str| system(&Stroke::parse(text, os == "macos").unwrap(), os);
        assert_eq!(of("alt-f4", "windows"), Some("Windows"));
        assert_eq!(of("super-e", "linux"), Some("The desktop"));
        assert_eq!(of("cmd-q", "macos"), Some("macOS"));
        for os in ["windows", "linux", "macos"] {
            assert_eq!(of("main-shift-p", os), None);
        }
    }
}
