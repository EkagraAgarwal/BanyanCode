//! What the agents said they did, held against the diff, their own runs and the files on disk.
//!
//! [`Log::read`] collects what one session wrote and ran, and [`report`] judges it. Both only say
//! what was seen: a claim nobody can look up is listed as such.

mod judge;
mod log;
mod parse;
mod text;

use std::ops::Range;

pub use judge::{Disk, count, same_file};
pub use log::{Edit, Log, Outcome, Run, Said, Speaker, checks_of};
pub use parse::{Check, Claim, Kind, Name, NameKind};
pub use text::{Sentence, sentences};

use crate::change::FileChange;
use crate::model::Millis;

/// The order is the order of the list: what is most worth a question comes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verdict {
    Failed,
    /// Said to be untouched or unused, but it is there.
    Present,
    Absent,
    NoRun,
    Stale,
    Differs,
    Shown,
    Unknown,
}

impl Verdict {
    pub fn asks(self) -> bool {
        !matches!(self, Self::Shown | Self::Unknown)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Evidence {
    File {
        path: String,
        line: Option<u32>,
        note: String,
        /// `note` is a line of the file.
        code: bool,
    },
    Edit {
        by: usize,
        at: Millis,
        path: String,
    },
    Run {
        by: usize,
        at: Millis,
        command: String,
        note: String,
        passed: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// Index into `Log::speakers`.
    pub by: usize,
    pub at: Millis,
    /// The whole sentence, with backticks around code.
    pub quote: String,
    /// The bytes of `quote` that were checked.
    pub part: Range<usize>,
    pub verdict: Verdict,
    pub label: &'static str,
    pub detail: String,
    pub evidence: Vec<Evidence>,
}

/// A changed file that no agent wrote the name of.
#[derive(Clone, Debug, PartialEq)]
pub struct Unnamed {
    pub file: FileChange,
    /// Who edited it, when an edit call or a step says so.
    pub by: Vec<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub ask: Vec<Finding>,
    pub unnamed: Vec<Unnamed>,
    pub holds: Vec<Finding>,
    pub unknown: Vec<Finding>,
}

/// The claims in one message, each with the sentence it stands in.
pub fn claims_in(markdown: &str) -> Vec<(String, Claim)> {
    sentences(markdown)
        .iter()
        .flat_map(|sentence| parse::claims(sentence).into_iter().map(|claim| (sentence.text.clone(), claim)))
        .collect()
}

pub fn report(log: &Log, changes: &[FileChange], disk: &Disk) -> Report {
    let facts = judge::Facts { changes, disk, log };
    let mut out = Report::default();
    // The newest first, so of two claims in one group the fresher one leads.
    for said in log.said.iter().rev() {
        for (quote, claim) in claims_in(&said.text) {
            let Some(judged) = facts.judge(&claim, said.by, said.at) else { continue };
            let finding = Finding {
                by: said.by,
                at: said.at,
                quote,
                part: claim.part,
                verdict: judged.verdict,
                label: judged.label,
                detail: judged.detail,
                evidence: judged.evidence,
            };
            let list = match judged.verdict {
                Verdict::Shown => &mut out.holds,
                Verdict::Unknown => &mut out.unknown,
                _ => &mut out.ask,
            };
            // An agent that repeats a sentence is asked about it once.
            if !list
                .iter()
                .any(|known| known.by == finding.by && known.quote == finding.quote && known.part == finding.part)
            {
                list.push(finding);
            }
        }
    }
    out.ask.sort_by_key(|finding| finding.verdict);
    out.unnamed = unnamed(log, changes);
    out
}

fn unnamed(log: &Log, changes: &[FileChange]) -> Vec<Unnamed> {
    let texts: Vec<(String, String)> = log
        .said
        .iter()
        .map(|said| {
            let words: Vec<&str> = said
                .text
                .split(|c: char| !(c.is_alphanumeric() || c == '\''))
                .filter(|word| !word.is_empty())
                .collect();
            (said.text.replace('\\', "/"), format!(" {} ", words.join(" ").to_lowercase()))
        })
        .collect();
    let named = |path: &str| {
        let name = path.rsplit('/').next().unwrap_or(path);
        let spoken = judge::spoken(path).map(|name| format!(" {name} "));
        texts.iter().any(|(text, words)| {
            names(text, name) || spoken.as_ref().is_some_and(|spoken| words.contains(spoken.as_str()))
        })
    };
    changes
        .iter()
        .filter(|file| !named(&file.path) && !file.old_path.as_deref().is_some_and(named))
        .map(|file| {
            let edits = log.edits.iter().map(|edit| (edit.by, edit.path.as_str()));
            let touched = log.touched.iter().map(|(by, path)| (*by, path.as_str()));
            let mut by: Vec<usize> = edits
                .chain(touched)
                .filter(|(_, path)| same_file(path, &file.path) || same_file(&file.path, path))
                .map(|(by, _)| by)
                .collect();
            by.sort_unstable();
            by.dedup();
            Unnamed { file: file.clone(), by }
        })
        .collect()
}

/// Whether `text` holds a file name that is not the end of a longer one.
fn names(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && !after.is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
    })
}

/// A short question to paste to the agent.
pub fn question(finding: &Finding) -> String {
    let quote: String = finding.quote.chars().take(240).collect();
    let quote = if quote.len() < finding.quote.len() { format!("{quote}...") } else { quote };
    let run = finding.evidence.iter().find_map(|evidence| match evidence {
        Evidence::Run { command, .. } => Some(command.as_str()),
        _ => None,
    });
    let ask = match (finding.verdict, run) {
        (Verdict::Failed, Some(run)) => format!("Can you run `{run}` again and show me the result?"),
        (Verdict::Stale, Some(run)) => format!("Can you run `{run}` again on the code as it is now?"),
        (Verdict::NoRun, _) => "Which command did you run, and what did it print?".to_owned(),
        (Verdict::Differs, _) => "Which run does that number come from?".to_owned(),
        (Verdict::Present, _) => "Is that expected?".to_owned(),
        (Verdict::Absent, _) => "Where is that change?".to_owned(),
        _ => "How can I check that?".to_owned(),
    };
    let detail = if finding.verdict == Verdict::Failed { "" } else { finding.detail.trim() };
    let gap = if detail.is_empty() { "" } else { " " };
    format!("You wrote: \"{quote}\"\n\n{detail}{gap}{ask}")
}

pub fn question_about(path: &str) -> String {
    format!("`{path}` changed, but no message mentions it. What changed there, and why?")
}
