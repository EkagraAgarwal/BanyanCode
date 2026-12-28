//! Hunks of a unified diff.

use super::{Fresh, Source, Span};

/// One change with the lines around it, as the diff writes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub header: String,
    /// Where it stands in the new file, or stood in the old one when all of it is gone.
    pub span: Span,
    pub lines: Vec<String>,
    pub added: usize,
    pub removed: usize,
}

impl Hunk {
    fn text(&self) -> String {
        format!("{}\n{}", self.header, self.lines.join("\n"))
    }

    /// The first changed line, to know it by.
    pub fn first(&self) -> &str {
        let changed = |line: &&String| line.starts_with(['+', '-']) && line.len() > 1 && !line[1..].trim().is_empty();
        self.lines.iter().find(changed).or(self.lines.first()).map_or("", String::as_str)
    }
}

pub fn hunks(patch: &str) -> Vec<Hunk> {
    let mut found: Vec<Hunk> = Vec::new();
    for line in patch.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(span) = header(line) {
            found.push(Hunk { header: line.to_owned(), span, lines: Vec::new(), added: 0, removed: 0 });
            continue;
        }
        let Some(hunk) = found.last_mut() else { continue };
        if line.starts_with("diff --git ") {
            break;
        }
        hunk.added += usize::from(line.starts_with('+'));
        hunk.removed += usize::from(line.starts_with('-'));
        hunk.lines.push(line.to_owned());
    }
    found
}

/// The new file's lines in "@@ -12,4 +12,8 @@", or the old one's when none are left.
fn header(line: &str) -> Option<Span> {
    let (ranges, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let side = |side: &str| -> Option<(usize, usize)> {
        let (start, count) = side.split_once(',').unwrap_or((side, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    let (old, new) = (side(old)?, side(new)?);
    let (start, count) = if new.1 == 0 { old } else { new };
    let first = start.max(1);
    Some(Span::new(first, first.saturating_add(count.saturating_sub(1))))
}

/// The chosen hunks of one file as one diff.
pub fn chosen<'a>(hunks: impl Iterator<Item = &'a Hunk>) -> String {
    hunks.map(Hunk::text).collect::<Vec<_>>().join("\n")
}

/// Compares a piece of a diff with the changes as they are now.
pub fn against_changes(source: &Source, body: &str, now: &[Hunk]) -> Fresh {
    let shape = |hunk: &Hunk| {
        let text = hunk.lines.join("\n");
        if body.contains(super::BLANK) { super::blank(&text) } else { text }
    };
    let old = hunks(body);
    let standing: Vec<String> = now.iter().map(shape).collect();
    if !old.is_empty() && old.iter().all(|hunk| standing.contains(&hunk.lines.join("\n"))) {
        return Fresh::Same;
    }
    let near = |hunk: &&Hunk| old.iter().any(|o| o.span.first <= hunk.span.last && hunk.span.first <= o.span.last);
    let text = chosen(now.iter().filter(near));
    if text.is_empty() {
        return Fresh::Gone;
    }
    let text = if body.contains(super::BLANK) { super::blank(&text) } else { text };
    Fresh::Changed(source.clone(), text)
}
