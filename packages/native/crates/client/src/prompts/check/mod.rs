//! Reads a draft and points out what it leaves open, by rules alone: no model reads it.
//!
//! A rule should stay quiet unless a wrong guess is likely. Better to miss one than to nag.

mod find;
mod jobs;
mod orders;
mod places;
mod read;
mod secrets;
mod wording;

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;

use serde::{Deserialize, Serialize};

pub use places::{Named, Seen, look, searches};
pub use secrets::hint;

use read::Reading;

/// What a finding is about. The order is what a wrong guess would cost, worst first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Secret,
    Blank,
    MissingFile,
    Contradiction,
    ManyFiles,
    ErrorText,
    Pointer,
    Place,
    ManyJobs,
    Done,
    Mixed,
    Unit,
    Test,
    Vague,
    Look,
    Paste,
    Date,
    Capitals,
}

impl Kind {
    /// The checks that can be switched off, with what each looks for.
    pub const ALL: [(Self, &'static str); 18] = [
        (Self::Secret, "Keys, tokens and passwords"),
        (Self::Blank, "Blanks that are not filled in"),
        (Self::MissingFile, "Files that are not in the project"),
        (Self::ManyFiles, "File names that more than one file has"),
        (Self::Contradiction, "Two wishes that rule each other out"),
        (Self::ErrorText, "An error without its text"),
        (Self::Pointer, "\"It\" or \"this\" with nothing before it"),
        (Self::Place, "No file or part of the app named"),
        (Self::ManyJobs, "Several jobs in one prompt"),
        (Self::Done, "No way to tell when it is done"),
        (Self::Test, "No test or check"),
        (Self::Mixed, "A question and a job together"),
        (Self::Unit, "Numbers without a unit"),
        (Self::Vague, "Words that can mean many things"),
        (Self::Look, "Interface work without its states"),
        (Self::Paste, "Very long pasted text"),
        (Self::Date, "Dates such as \"last week\""),
        (Self::Capitals, "Whole sentences in capitals"),
    ];

    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|(kind, _)| *kind == self).map_or("", |(_, label)| label)
    }

    /// Worth stopping for, rather than a guess that is easy to correct later.
    pub fn costly(self) -> bool {
        self <= Self::Pointer
    }
}

/// How the draft reads as a whole, which decides what it owes the agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Asks {
    #[default]
    Nothing,
    /// Wants an answer, no change.
    Answer,
    /// Wants something changed or made.
    Change,
}

/// One press: a few edits to the draft, first to last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fix {
    pub label: String,
    pub edits: Vec<(Range<usize>, String)>,
}

impl Fix {
    fn put(label: impl Into<String>, range: Range<usize>, with: impl Into<String>) -> Self {
        Self { label: label.into(), edits: vec![(range, with.into())] }
    }

    /// The draft with this fix in it, or `None` when it no longer fits the text.
    pub fn apply(&self, text: &str) -> Option<String> {
        let mut out = String::with_capacity(text.len() + 80);
        let mut at = 0;
        for (range, with) in &self.edits {
            out.push_str(text.get(at..range.start)?);
            text.get(range.clone())?;
            out.push_str(with);
            at = range.end;
        }
        out.push_str(text.get(at..)?);
        Some(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub kind: Kind,
    pub range: Range<usize>,
    /// Counted from 1.
    pub line: usize,
    /// The words it is about, with a little of the text on both sides. A secret is cut short here.
    pub before: String,
    pub quote: String,
    pub after: String,
    /// What an agent would have to guess.
    pub says: String,
    pub fixes: Vec<Fix>,
}

impl Finding {
    /// Stays the same while the rest of the draft changes, so that a dismissed one stays away.
    pub fn key(&self) -> String {
        format!("{:?} {}", self.kind, self.quote.to_lowercase())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub asks: Asks,
    pub findings: Vec<Finding>,
}

/// What is known besides the draft.
#[derive(Clone, Debug, Default)]
pub struct Around {
    /// The session has messages already, so "it" may be clear from them.
    pub talking: bool,
    /// What the project says about the paths in the draft. Paths that are not here yet are left alone.
    pub files: HashMap<String, Seen>,
}

/// The files the draft names, so that the project can be asked about them.
pub fn paths(text: &str) -> Vec<Named> {
    places::named(text, &Reading::of(text))
}

pub fn check(text: &str, around: &Around, off: &BTreeSet<Kind>) -> Report {
    if text.trim().is_empty() {
        return Report::default();
    }
    let reading = Reading::of(text);
    let mut report = find::all(text, &reading, around);
    report.findings.retain(|finding| !off.contains(&finding.kind));
    report.findings.sort_by_key(|finding| (finding.kind, finding.range.start));
    report
}

/// The checks the user switched off for good, as kept in a small file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Off {
    pub off: BTreeSet<Kind>,
}

impl Off {
    /// Reads the file's text. Checks this version does not know are left out, not an error.
    pub fn parse(text: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
        let names = value.get("off").and_then(|off| off.as_array()).cloned().unwrap_or_default();
        Ok(Self { off: names.into_iter().filter_map(|name| serde_json::from_value(name).ok()).collect() })
    }

    pub fn text(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
}
