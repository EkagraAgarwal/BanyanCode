//! Finds the conflicts git wrote into a file.

use std::collections::HashSet;
use std::ops::Range;

/// One conflict in a file with markers, as ranges of its lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marked {
    /// All lines of the conflict, markers included.
    pub all: Range<usize>,
    pub ours: Range<usize>,
    /// The common ancestor's lines, when the file was merged with `diff3` or `zdiff3`.
    pub base: Option<Range<usize>>,
    pub theirs: Range<usize>,
    /// What git wrote after `<<<<<<<` and `>>>>>>>`.
    pub ours_label: String,
    pub theirs_label: String,
}

/// Lines with their endings, so that joining them gives the text back.
pub fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// A line without its ending.
pub fn bare(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

/// The label when this line is a marker of the given sign. Longer runs are the markers of a merge inside a merge.
fn marker(line: &str, sign: char, size: usize) -> Option<&str> {
    let rest = bare(line).trim_start_matches(sign);
    let run = bare(line).len() - rest.len();
    (run == size && (rest.is_empty() || rest.starts_with(' '))).then(|| rest.trim())
}

/// The text of the two sides as git has them. Lines they hold are content, even when they look like markers.
pub struct Sides<'a> {
    pub ours: Vec<&'a str>,
    pub theirs: Vec<&'a str>,
}

impl Sides<'_> {
    fn knows(&self, line: &str) -> bool {
        let line = bare(line);
        self.ours.contains(&line) || self.theirs.contains(&line)
    }
}

fn holds(text: &[&str], part: &[&str]) -> bool {
    part.is_empty() || text.windows(part.len()).any(|window| window.iter().zip(part).all(|(a, b)| *a == bare(b)))
}

/// Reads the conflicts of a file. `size` is git's `conflict-marker-size`, normally 7.
pub fn parse(lines: &[&str], sides: &Sides, size: usize) -> Vec<Marked> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let Some(ours_label) = marker(lines[at], '<', size).filter(|_| !sides.knows(lines[at])) else {
            at += 1;
            continue;
        };
        let Some(one) = read_one(lines, at, ours_label, sides, size) else {
            at += 1;
            continue;
        };
        at = one.all.end;
        found.push(one);
    }
    found
}

fn read_one(lines: &[&str], start: usize, ours_label: &str, sides: &Sides, size: usize) -> Option<Marked> {
    let (end, theirs_label) = (start + 1..lines.len()).find_map(|ix| {
        let label = marker(lines[ix], '>', size).filter(|_| !sides.knows(lines[ix]))?;
        Some((ix, label))
    })?;
    let base = (start + 1..end).find(|&ix| marker(lines[ix], '|', size).is_some() && !sides.knows(lines[ix]));
    let after = base.map_or(start + 1, |base| base + 1);
    let middles: Vec<usize> = (after..end).filter(|&ix| marker(lines[ix], '=', size) == Some("")).collect();
    let ours = |middle: usize| start + 1..base.unwrap_or(middle);
    // Text may hold the same line of signs, for example under a heading. Then the sides tell which is the marker.
    let middle = middles
        .iter()
        .copied()
        .find(|&ix| holds(&sides.ours, &lines[ours(ix)]) && holds(&sides.theirs, &lines[ix + 1..end]))
        .or(middles.first().copied())?;
    Some(Marked {
        all: start..end + 1,
        ours: ours(middle),
        base: base.map(|base| base + 1..middle),
        theirs: middle + 1..end,
        ours_label: ours_label.to_owned(),
        theirs_label: theirs_label.to_owned(),
    })
}

/// Lines that look like markers and are on neither side, so a merge or a half-done edit left them.
pub fn left_over(lines: &[&str], sides: &Sides, size: usize) -> Vec<usize> {
    let known: HashSet<&str> = sides.ours.iter().chain(&sides.theirs).copied().collect();
    let looks = |line: &str| {
        ['<', '|', '>'].iter().any(|&sign| marker(line, sign, size).is_some()) || marker(line, '=', size) == Some("")
    };
    (0..lines.len()).filter(|&ix| looks(lines[ix]) && !known.contains(bare(lines[ix]))).collect()
}
