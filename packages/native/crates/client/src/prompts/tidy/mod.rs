//! Makes pasted logs and output smaller without losing what they say.
//!
//! Everything here is a pure function over lines and takes time in proportion to the text.

mod paste;
mod sample;
mod steps;

pub use paste::{Kind, Section, everything, pasted};
pub use sample::SAMPLE;
pub use steps::{blanks, cut, dedent, fold, paths, plain, prefixes, traces};

use super::Size;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Step {
    Plain,
    Prefixes,
    Paths,
    Traces,
    Fold,
    Cut,
    Dedent,
    Blanks,
    Fence,
}

impl Step {
    /// In the order they run: each one makes the next find more.
    pub const ALL: [Self; 9] = [
        Self::Plain,
        Self::Prefixes,
        Self::Paths,
        Self::Traces,
        Self::Fold,
        Self::Cut,
        Self::Dedent,
        Self::Blanks,
        Self::Fence,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Prefixes => "prefixes",
            Self::Paths => "paths",
            Self::Traces => "traces",
            Self::Fold => "fold",
            Self::Cut => "cut",
            Self::Dedent => "dedent",
            Self::Blanks => "blanks",
            Self::Fence => "fence",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Plain => "Remove colour codes",
            Self::Prefixes => "Cut shared times and starts",
            Self::Paths => "Shorten project paths",
            Self::Traces => "Shorten stack traces",
            Self::Fold => "Fold repeated lines",
            Self::Cut => "Cut the long middle",
            Self::Dedent => "Trim shared indentation",
            Self::Blanks => "Collapse blank lines",
            Self::Fence => "Put a fence around it",
        }
    }

    /// What it takes and what it keeps, in a sentence or two.
    pub fn about(self) -> &'static str {
        match self {
            Self::Plain => "Takes out colour codes. A progress bar that drew itself again keeps only its last state.",
            Self::Prefixes => "When every line starts with a time or the same words, those are noted once at the top.",
            Self::Paths => "Paths inside the project become relative to its folder.",
            Self::Traces => "Keeps the first frames and those in your own code.",
            Self::Fold => {
                "Says how often a line repeats, also when only its numbers differ. The first and last one stay."
            }
            Self::Cut => "Very long output keeps both ends, and lines with errors in between.",
            Self::Dedent => "Takes away the indentation that every line has.",
            Self::Blanks => "One blank line stays where there were several.",
            Self::Fence => "Shows the model where the paste starts and ends.",
        }
    }

    /// Code is not a log: two lines that differ by a number both matter there.
    fn suits(self, kind: Kind) -> bool {
        kind == Kind::Log || matches!(self, Self::Plain | Self::Paths | Self::Dedent | Self::Blanks)
    }

    fn run(self, lines: &[String], project: &str) -> Vec<String> {
        match self {
            Self::Plain => plain(lines),
            Self::Prefixes => prefixes(lines),
            Self::Paths => paths(lines, project),
            Self::Traces => traces(lines, project),
            Self::Fold => fold(lines),
            Self::Cut => cut(lines),
            Self::Dedent => dedent(lines),
            Self::Blanks => blanks(lines),
            Self::Fence => fenced(lines),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tidied {
    pub text: String,
    pub before: Size,
    pub after: Size,
    /// Characters each step takes away, or would. Negative when it adds some.
    pub saved: Vec<(Step, isize)>,
}

/// Runs the chosen steps over the pasted parts of a text. Everything outside them stays as it is.
pub fn tidy(text: &str, sections: &[Section], on: &[Step], project: &str) -> Tidied {
    let mut saved: Vec<(Step, isize)> = Step::ALL.iter().map(|&step| (step, 0)).collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for section in sections {
        let Some(inside) = text.get(section.range.clone()).filter(|_| section.range.start >= at) else { continue };
        out.push_str(&text[at..section.range.start]);
        at = section.range.end;
        let mut lines: Vec<String> = inside.split('\n').map(|line| line.trim_end_matches('\r').to_owned()).collect();
        for (step, saved) in &mut saved {
            if !step.suits(section.kind) || (*step == Step::Fence && section.fenced) {
                continue;
            }
            let next = step.run(&lines, project);
            *saved += weight(&lines) - weight(&next);
            if on.contains(step) {
                lines = next;
            }
        }
        out.push_str(&lines.join("\n"));
    }
    out.push_str(&text[at..]);
    Tidied { before: Size::of(text), after: Size::of(&out), text: out, saved }
}

fn weight(lines: &[String]) -> isize {
    let characters: usize = lines.iter().map(|line| line.chars().count() + 1).sum();
    characters.saturating_sub(1) as isize
}

fn fenced(lines: &[String]) -> Vec<String> {
    let first = lines.iter().position(|line| !line.trim().is_empty());
    let last = lines.iter().rposition(|line| !line.trim().is_empty());
    let (Some(first), Some(last)) = (first, last) else { return lines.to_vec() };
    let longest = lines.iter().flat_map(|line| line.split(|c| c != '`')).map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(3.max(longest + 1));
    let mut out = Vec::with_capacity(lines.len() + 2);
    out.extend_from_slice(&lines[..first]);
    out.push(format!("{fence}text"));
    out.extend_from_slice(&lines[first..=last]);
    out.push(fence);
    out.extend_from_slice(&lines[last + 1..]);
    out
}

/// The steps a settings file switches off, one id on each line.
pub fn read_off(text: &str) -> Vec<Step> {
    Step::ALL.into_iter().filter(|step| text.lines().any(|line| line.trim() == step.id())).collect()
}

pub fn write_off(off: &[Step]) -> String {
    off.iter().map(|step| format!("{}\n", step.id())).collect()
}
