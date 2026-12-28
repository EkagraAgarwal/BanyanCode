//! One file of the change made ready to draw: colours, changed words and tabs.

use std::ops::Range;

use banyan_client::change::{ChangeLine, FileChange, LineKind};
use banyan_client::git::{Git, Scope};
use banyan_client::read::compare::{At, Shown, changed_words};
use gpui_kit::Hsla;

use super::Work;
use crate::theme::Palette;
use crate::views::desk::parts::{self, Colours};

pub(super) struct Drawn {
    pub shown: Shown,
    /// Colours and changed words, as places in the shown text.
    pub colours: Vec<(Range<usize>, Hsla)>,
    pub words: Vec<Range<usize>>,
}

pub(super) struct Page {
    lines: Vec<Vec<Drawn>>,
    /// Digits of the longest line number.
    pub digits: usize,
}

impl Page {
    pub fn line(&self, hunk: usize, line: usize) -> Option<&Drawn> {
        self.lines.get(hunk)?.get(line)
    }

    pub fn read(work: &Work, file: usize, git: Option<&Git>, scope: Scope, p: Palette) -> Self {
        let Some(change) = work.files.get(file) else { return Self { lines: Vec::new(), digits: 1 } };
        let base = git.and_then(|git| git.base(scope).ok());
        let old_path = change.old_path.as_deref().unwrap_or(&change.path);
        let old = has(change, true)
            .then(|| git.zip(base.as_deref()).and_then(|(git, base)| git.file(Some(base), old_path).ok()))
            .flatten();
        let new = has(change, false).then(|| git.and_then(|git| git.file(None, &change.path).ok())).flatten();
        let old = Side::read(old, change, true, p);
        let new = Side::read(new, change, false, p);
        let mut highest = 0;
        let lines = change
            .hunks
            .iter()
            .enumerate()
            .map(|(hunk, lines)| {
                lines
                    .lines
                    .iter()
                    .enumerate()
                    .map(|(ix, line)| {
                        highest = highest.max(line.old.unwrap_or(0)).max(line.new.unwrap_or(0));
                        let shown = Shown::of(&line.text);
                        let side = if line.kind == LineKind::Removed { &old } else { &new };
                        let place = |range: &Range<usize>| Some(shown.range(range)).filter(|range| !range.is_empty());
                        let colours = side.of(hunk, ix, line);
                        let colours = colours.iter().filter_map(|(range, tone)| Some((place(range)?, *tone))).collect();
                        let words = changed_words(&work.files, &work.found, At { file, hunk, line: ix });
                        let words = words.iter().filter_map(place).collect();
                        Drawn { shown, colours, words }
                    })
                    .collect()
            })
            .collect();
        Self { lines, digits: highest.max(1).ilog10() as usize + 1 }
    }
}

fn number(line: &ChangeLine, old: bool) -> Option<u32> {
    if old { line.old } else { line.new }
}

/// Whether any line needs the colours of this side. Unchanged lines take those of the new file.
fn has(change: &FileChange, old: bool) -> bool {
    change.lines().any(|line| (line.kind == LineKind::Removed) == old)
}

/// The colours of one side of the file.
struct Side {
    colours: Colours,
    /// Where each hunk starts, when only the lines of the change could be coloured.
    parts: Option<Vec<Vec<usize>>>,
}

impl Side {
    fn read(text: Option<String>, change: &FileChange, old: bool, p: Palette) -> Self {
        if let Some(text) = text.filter(|text| fits(text, change, old)) {
            return Self { colours: parts::colours(&text, &change.path, p), parts: None };
        }
        // The file is gone or moved on since, so only what the change itself holds can be trusted.
        let mut text = String::new();
        let mut count = 0;
        let mut places = Vec::new();
        for hunk in &change.hunks {
            let mut lines = Vec::with_capacity(hunk.lines.len());
            for line in &hunk.lines {
                lines.push(count);
                if number(line, old).is_some() {
                    text.push_str(&line.text);
                    text.push('\n');
                    count += 1;
                }
            }
            places.push(lines);
        }
        Self { colours: parts::colours(&text, &change.path, p), parts: Some(places) }
    }

    fn of(&self, hunk: usize, ix: usize, line: &ChangeLine) -> &[(Range<usize>, Hsla)] {
        let at = match &self.parts {
            Some(parts) => parts.get(hunk).and_then(|lines| lines.get(ix)).copied(),
            None => number(line, line.kind == LineKind::Removed).map(|number| number.saturating_sub(1) as usize),
        };
        at.and_then(|at| self.colours.get(at)).map_or(&[], Vec::as_slice)
    }
}

/// Whether the file still holds the lines of the change where the change says they are.
fn fits(text: &str, change: &FileChange, old: bool) -> bool {
    let lines: Vec<&str> = text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
    change.lines().all(|line| {
        let Some(number) = number(line, old) else { return true };
        lines.get(number.saturating_sub(1) as usize).is_some_and(|text| *text == line.text)
    })
}

#[cfg(test)]
mod tests {
    use banyan_client::read::compare::analyze;
    use banyan_client::sample::Sample;

    use super::*;
    use crate::theme::SCHEMES;

    fn work(files: Vec<FileChange>) -> Work {
        let found = analyze(&files);
        let order = found.order(&files);
        Work { files: files.into(), found, order }
    }

    #[test]
    fn a_page_that_does_not_fit_the_disk_colours_its_own_lines() {
        let sample = Sample::make(1_780_000_000_000.0).unwrap();
        let git = Git::open(sample.repo()).unwrap();
        let work = work(git.changes(Scope::Uncommitted).unwrap());
        let p = SCHEMES[0].palette(true);
        let file = work.files.iter().position(|file| file.path == "src/auth/session.ts").unwrap();
        let known = Page::read(&work, file, Some(&git), Scope::Uncommitted, p);
        std::fs::write(sample.repo().join("src/auth/session.ts"), "nothing\nlike\nit\n").unwrap();
        let moved_on = Page::read(&work, file, Some(&git), Scope::Uncommitted, p);
        for (hunk, lines) in work.files[file].hunks.iter().enumerate() {
            for (ix, line) in lines.lines.iter().enumerate() {
                let (a, b) = (known.line(hunk, ix).unwrap(), moved_on.line(hunk, ix).unwrap());
                assert_eq!(a.shown, b.shown);
                assert_eq!(a.colours, b.colours, "{}", line.text);
            }
        }
        assert!(known.lines.iter().flatten().any(|line| !line.words.is_empty()));
    }
}
