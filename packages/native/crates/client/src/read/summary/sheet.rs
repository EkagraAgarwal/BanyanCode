//! A text that is built from facts and that the person may change.

/// Keeps what the person wrote when a newer text comes in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    /// What the shown text was before the person changed it.
    built: String,
    /// The newest text made from the facts.
    latest: String,
    shown: String,
    /// Whether files or test runs changed since `built`, and not only what the person picked.
    changed: bool,
    /// What the person had written before it was replaced.
    replaced: Option<String>,
}

/// What made a newer text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Changes,
    Choices,
}

impl Sheet {
    pub fn shown(&self) -> &str {
        &self.shown
    }

    pub fn edited(&self) -> bool {
        self.shown != self.built
    }

    /// Why the text no longer matches the facts, when the person's own edits kept it from being replaced.
    pub fn stale(&self) -> Option<Cause> {
        let stale = self.edited() && self.latest != self.built;
        stale.then_some(if self.changed { Cause::Changes } else { Cause::Choices })
    }

    /// Takes in a newer text, and shows it unless that would lose the person's edits.
    pub fn offer(&mut self, text: String, cause: Cause) {
        if text == self.latest {
            return;
        }
        self.latest = text;
        self.changed |= cause == Cause::Changes;
        if !self.edited() {
            self.show_latest();
        }
    }

    pub fn typed(&mut self, text: &str) {
        text.clone_into(&mut self.shown);
        // Text typed after a rebuild must not be lost to bringing the older one back.
        self.replaced = None;
    }

    /// Puts the newest text in place of the person's, which `bring_back` can undo.
    pub fn rebuild(&mut self) {
        let mine = self.edited().then(|| self.shown.clone());
        self.show_latest();
        self.replaced = mine;
    }

    pub fn can_bring_back(&self) -> bool {
        self.replaced.is_some()
    }

    pub fn bring_back(&mut self) {
        if let Some(text) = self.replaced.take() {
            self.shown = text;
        }
    }

    fn show_latest(&mut self) {
        self.built.clone_from(&self.latest);
        self.shown.clone_from(&self.latest);
        self.changed = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_text_never_replaces_edits() {
        let mut sheet = Sheet::default();
        sheet.offer("one".into(), Cause::Changes);
        sheet.offer("two".into(), Cause::Changes);
        assert_eq!((sheet.shown(), sheet.stale()), ("two", None));
        sheet.typed("mine");
        assert_eq!(sheet.stale(), None);
        sheet.offer("three".into(), Cause::Choices);
        assert_eq!((sheet.shown(), sheet.stale()), ("mine", Some(Cause::Choices)));
        sheet.offer("four".into(), Cause::Changes);
        assert_eq!((sheet.shown(), sheet.stale()), ("mine", Some(Cause::Changes)));
        sheet.offer("two".into(), Cause::Changes);
        assert_eq!(sheet.stale(), None, "the facts are back to what the text was made from");
    }

    #[test]
    fn a_rebuild_can_be_taken_back() {
        let mut sheet = Sheet::default();
        sheet.offer("one".into(), Cause::Changes);
        sheet.typed("mine");
        sheet.offer("two".into(), Cause::Changes);
        sheet.rebuild();
        assert_eq!((sheet.shown(), sheet.edited(), sheet.can_bring_back()), ("two", false, true));
        sheet.bring_back();
        assert_eq!((sheet.shown(), sheet.can_bring_back()), ("mine", false));
        assert!(sheet.edited());
    }
}
