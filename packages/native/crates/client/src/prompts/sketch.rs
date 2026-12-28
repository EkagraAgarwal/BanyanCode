//! Where layout sketches are kept, and the passage one becomes in the draft.

use std::path::PathBuf;

use super::{Folders, slug};

/// The file of a session's sketch.
pub fn file(folders: &Folders, key: &str) -> PathBuf {
    folders.shared.join("sketches").join(format!("{}.txt", slug(key)))
}

/// The forms the user wants, as one passage. Empty when there is nothing to say.
pub fn passage(drawing: Option<&str>, words: Option<&str>) -> String {
    let drawing = drawing.filter(|text| !text.trim().is_empty());
    let words = words.map(str::trim).filter(|text| !text.is_empty());
    match (drawing, words) {
        (Some(drawing), Some(words)) => {
            format!(
                "Use this layout. The sketch is rough: it shows what goes where, not exact sizes.\n\n\
                 ```text\n{drawing}\n```\n\nThe same in words:\n\n{words}"
            )
        }
        (Some(drawing), None) => {
            format!(
                "Use this layout. The sketch is rough: it shows what goes where, not exact sizes.\n\n\
                 ```text\n{drawing}\n```"
            )
        }
        (None, Some(words)) => format!("Use this layout. Sizes are rough.\n\n{words}"),
        (None, None) => String::new(),
    }
}

/// The draft with the passage in it once: an older version of it is replaced where it stands.
/// `None` when the draft does not hold the older version any more.
pub fn replaced(draft: &str, before: &str, after: &str) -> Option<String> {
    let before = before.trim();
    if before.is_empty() {
        return None;
    }
    let at = draft.find(before)?;
    Some([&draft[..at], after.trim(), &draft[at + before.len()..]].concat())
}
