//! Holds what an agent says against what its tool calls show.
//!
//! Rules only, no model. A rule that cannot tell stays silent, so a finding is worth reading.

mod cuts;
mod say;
mod steps;

use rustc_hash::FxHashSet;

pub use cuts::{Cut, CutKind};
use say::{Statement, Topic};
use steps::{Action, FileChange, Outcome, Run, Said, Step};
pub use steps::{Check, Line, Sign};

use crate::model::{Id, Millis, Outcome as Ending};
use crate::store::Store;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Verdict {
    Contradicted,
    /// True once, but code changed since.
    OutOfDate,
    NoEvidence,
    Backed,
}

impl Verdict {
    pub const ALL: [Self; 4] = [Self::Contradicted, Self::OutOfDate, Self::NoEvidence, Self::Backed];

    pub fn label(self) -> &'static str {
        match self {
            Self::Contradicted => "Contradicted",
            Self::OutOfDate => "Out of date",
            Self::NoEvidence => "No evidence",
            Self::Backed => "Backed",
        }
    }
}

/// The tool call a verdict rests on.
#[derive(Clone, Debug, PartialEq)]
pub struct Proof {
    /// A command, a file or a search.
    pub what: String,
    pub at: Millis,
    /// Set when a subagent did it.
    pub by: Option<Id>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Claim {
    /// Stays the same as the transcript grows.
    pub key: String,
    pub sentence: String,
    pub at: Millis,
    pub message: Id,
    pub verdict: Verdict,
    /// One sentence that says why.
    pub why: String,
    pub proof: Option<Proof>,
    /// A later run showed it after all.
    pub settled: Option<Millis>,
    steer: String,
}

impl Claim {
    /// Whether the user should still look at it.
    pub fn is_open(&self) -> bool {
        self.verdict != Verdict::Backed && self.settled.is_none()
    }

    /// A message that asks the agent to put it right.
    pub fn steer(&self) -> &str {
        &self.steer
    }
}

impl Cut {
    pub fn steer(&self) -> String {
        let place = &self.place;
        match self.kind {
            CutKind::Skipped => {
                format!("You turned a test off in {place}. Turn it on again and fix what makes it fail.")
            }
            CutKind::Focused => {
                format!("You left .only in {place}, so the other tests do not run. Take it out and run the file again.")
            }
            CutKind::Weakened => format!(
                "Your edit to {place} makes the test check less. Put the check back and fix the code, or tell me why it was wrong."
            ),
            CutKind::Deleted => {
                format!("You deleted a test in {place}. Put it back, or tell me why it is no longer needed.")
            }
            CutKind::Snapshot => {
                "You rewrote a snapshot. Show me what changed in it and why the new result is right.".into()
            }
            CutKind::Silenced => {
                format!("You silenced a checker in {place}. Fix the cause and take the comment or cast out.")
            }
            CutKind::Swallowed => {
                format!("An error is swallowed in {place}. Report it or handle it, so a failure is not hidden.")
            }
            CutKind::Hooks => {
                "You skipped the commit hooks. Run the checks they would have run and show the result.".into()
            }
            CutKind::Expected => {
                format!("{place} returns the exact value the test asks for. Write the real calculation instead.")
            }
            CutKind::Unfinished => format!("You left a placeholder in {place}. Finish it, or tell me what is missing."),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ledger {
    pub session: Id,
    /// Newest first.
    pub claims: Vec<Claim>,
    pub cuts: Vec<Cut>,
    /// Part of the work is not loaded, so missing evidence is not reported.
    pub partial: bool,
    pub finished: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub claims: usize,
    pub backed: usize,
    pub outdated: usize,
    pub unproven: usize,
    pub contradicted: usize,
    pub cuts: usize,
}

impl Tally {
    /// "3 claims, 1 backed, 1 contradicted, 2 shortcuts".
    pub fn line(&self) -> String {
        let plural = |count: usize, word: &str| format!("{count} {word}{}", if count == 1 { "" } else { "s" });
        let mut parts = vec![plural(self.claims, "claim")];
        let rest = [
            (self.backed, "backed"),
            (self.contradicted, "contradicted"),
            (self.outdated, "out of date"),
            (self.unproven, "without evidence"),
        ];
        parts.extend(rest.iter().filter(|(count, _)| *count > 0).map(|(count, word)| format!("{count} {word}")));
        if self.cuts > 0 {
            parts.push(plural(self.cuts, "shortcut"));
        }
        parts.join(", ")
    }

    pub fn add(&mut self, other: Self) {
        self.claims += other.claims;
        self.backed += other.backed;
        self.outdated += other.outdated;
        self.unproven += other.unproven;
        self.contradicted += other.contradicted;
        self.cuts += other.cuts;
    }
}

impl Ledger {
    pub fn is_empty(&self) -> bool {
        self.claims.is_empty() && self.cuts.is_empty()
    }

    pub fn tally(&self) -> Tally {
        let of = |verdict: Verdict| self.claims.iter().filter(|claim| claim.verdict == verdict).count();
        Tally {
            claims: self.claims.len(),
            backed: of(Verdict::Backed),
            outdated: of(Verdict::OutOfDate),
            unproven: of(Verdict::NoEvidence),
            contradicted: of(Verdict::Contradicted),
            cuts: self.cuts.len(),
        }
    }

    /// What the badge counts: open contradictions and shortcuts the user has not called fine.
    pub fn trouble(&self, fine: impl Fn(&str) -> bool) -> usize {
        let claims = self.claims.iter().filter(|claim| claim.verdict == Verdict::Contradicted && claim.is_open());
        claims.map(|claim| &claim.key).chain(self.cuts.iter().map(|cut| &cut.key)).filter(|key| !fine(key)).count()
    }

    /// Plain text for a pull request: every claim with what shows it.
    pub fn receipt(&self, title: &str, clock: impl Fn(Millis) -> String) -> String {
        let mut text = format!("Claim check: {title}\n{}\n", self.tally().line());
        let mut section = |name: &str, lines: Vec<String>| {
            if !lines.is_empty() {
                text.push_str(&format!("\n{name}\n{}\n", lines.join("\n")));
            }
        };
        for verdict in [Verdict::Backed, Verdict::OutOfDate, Verdict::Contradicted, Verdict::NoEvidence] {
            let lines = self.claims.iter().rev().filter(|claim| claim.verdict == verdict).map(|claim| {
                let settled = claim.settled.map(|at| format!(" A later run at {} passed.", clock(at)));
                let proof = claim.proof.as_ref().map(|proof| format!(" [{} at {}]", proof.what, clock(proof.at)));
                format!(
                    "- {}\n  {}{}{}",
                    claim.sentence,
                    claim.why,
                    proof.unwrap_or_default(),
                    settled.unwrap_or_default()
                )
            });
            section(verdict.label(), lines.collect());
        }
        let cuts = self.cuts.iter().map(|cut| format!("- {}: {}\n  {}", cut.kind.label(), cut.place, cut.detail));
        section("Shortcuts", cuts.collect());
        if self.partial {
            text.push_str("\nPart of this session was not loaded, so missing evidence is not listed.\n");
        }
        text
    }
}

/// "2026-12-28 14:05 UTC", for text that leaves this machine.
pub fn utc(at: Millis) -> String {
    let minutes = (at / 60_000.0).floor() as i64;
    let (days, minute) = (minutes.div_euclid(1440), minutes.rem_euclid(1440));
    // Days counted from March 1st of year 0, so a leap day ends its year.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let part = (5 * of_year + 2) / 153;
    let day = of_year - (153 * part + 2) / 5 + 1;
    let month = if part < 10 { part + 3 } else { part - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{day:02} {:02}:{:02} UTC", minute / 60, minute % 60)
}

/// Checks one session, up to `until` when the user looks at the past. None while nothing is loaded.
pub fn check(store: &Store, id: &Id, until: Option<Millis>) -> Option<Ledger> {
    let session = store.session(id)?;
    let transcript = store.transcript(id)?;
    let (own, said) = steps::collect(id, transcript, until);
    let (helpers, all_loaded) = helpers(store, id, until);
    let partial = transcript.older.is_some() || !all_loaded;
    let mut claims = Vec::new();
    for said in &said {
        for statement in say::statements(&said.text, said.done) {
            let seen = Evidence::new(&own, &helpers, said, partial);
            let Some(ruling) = judge(&statement, &seen, id) else { continue };
            claims.push(claim(id, said, statement, ruling, &own, &helpers));
        }
    }
    claims.reverse();
    let cuts = cuts::find(id, &own.iter().collect::<Vec<_>>());
    let finished = !session.run.is_live() && session.info.outcome == Some(Ending::Succeeded);
    Some(Ledger { session: id.clone(), claims, cuts, partial, finished })
}

/// What the subagents of a session did, and whether all of it is loaded.
fn helpers(store: &Store, id: &Id, until: Option<Millis>) -> (Vec<Step>, bool) {
    let (mut steps, mut loaded, mut open) = (Vec::new(), true, vec![id.clone()]);
    let mut seen: FxHashSet<Id> = open.iter().cloned().collect();
    while let Some(parent) = open.pop() {
        for child in store.children(&parent) {
            let id = child.info.id.clone();
            if !seen.insert(id.clone()) {
                continue;
            }
            match store.transcript(&id) {
                Some(transcript) if transcript.loaded => {
                    loaded &= transcript.older.is_none();
                    steps.extend(steps::collect(&id, transcript, until).0);
                }
                _ => loaded = false,
            }
            open.push(id);
        }
    }
    (steps, loaded)
}

/// The steps that came before a sentence, in order.
struct Evidence<'a> {
    steps: Vec<&'a Step>,
    partial: bool,
}

struct Ruling {
    verdict: Verdict,
    why: String,
    proof: Option<Proof>,
    steer: String,
}

impl<'a> Evidence<'a> {
    fn new(own: &'a [Step], helpers: &'a [Step], said: &Said, partial: bool) -> Self {
        let mut steps: Vec<&Step> = own[..said.before].iter().collect();
        steps.extend(helpers.iter().filter(|step| step.at <= said.at));
        steps.sort_by(|a, b| a.at.total_cmp(&b.at));
        Self { steps, partial }
    }

    fn runs(&self) -> impl DoubleEndedIterator<Item = (usize, &'a Step, &'a Run)> {
        self.steps.iter().enumerate().filter_map(|(ix, step)| match &step.action {
            Action::Run(run) => Some((ix, *step, run)),
            _ => None,
        })
    }

    /// Files with code that changed after a step, each once.
    fn changed_after(&self, ix: usize) -> Vec<&'a str> {
        let mut files: Vec<&str> = Vec::new();
        for step in &self.steps[ix + 1..] {
            if let Action::Edit(edit) = &step.action
                && steps::is_code(&edit.path)
                && !files.contains(&edit.path.as_str())
            {
                files.push(&edit.path);
            }
        }
        files
    }

    fn last_edit(&self) -> Option<usize> {
        self.steps.iter().rposition(|step| matches!(&step.action, Action::Edit(edit) if steps::is_code(&edit.path)))
    }

    /// Something in the session cannot be seen, so "nothing shows it" would be a guess.
    fn blind(&self) -> bool {
        self.partial || self.steps.iter().any(|step| step.action == Action::Hidden)
    }

    fn shell_mentions(&self, text: &str) -> bool {
        self.steps.iter().any(|step| matches!(&step.action, Action::Shell { command, .. } if command.contains(text)))
    }
}

fn claim(id: &Id, said: &Said, statement: Statement, ruling: Ruling, own: &[Step], helpers: &[Step]) -> Claim {
    let target = statement.detail.target.as_deref().unwrap_or_default();
    let settled = match statement.topic {
        Topic::Check(check) if ruling.verdict != Verdict::Backed => {
            let later = own[said.before..].iter().chain(helpers.iter().filter(|step| step.at > said.at));
            later
                .filter(|step| matches!(&step.action, Action::Run(run) if run.check == Some(check) && run.outcome == Outcome::Passed))
                .map(|step| step.at)
                .next()
        }
        _ => None,
    };
    Claim {
        key: format!("{id}/{}/{}/{}/{:?}/{target}", said.message, said.part, statement.ix, statement.topic),
        sentence: statement.sentence,
        at: said.at,
        message: said.message.clone(),
        verdict: ruling.verdict,
        why: ruling.why,
        proof: ruling.proof,
        settled,
        steer: ruling.steer,
    }
}

fn proof(step: &Step, what: &str, own: &Id) -> Option<Proof> {
    let by = (step.session != *own).then(|| step.session.clone());
    Some(Proof { what: what.lines().next().unwrap_or_default().to_owned(), at: step.at, by })
}

fn judge(statement: &Statement, seen: &Evidence, own: &Id) -> Option<Ruling> {
    match statement.topic {
        Topic::Check(check) => judge_check(check, statement, seen, own),
        Topic::Checks => judge_all(statement, seen, own),
        Topic::Fixed | Topic::Verified => judge_fix(statement, seen, own),
        Topic::Created | Topic::Changed | Topic::Removed => judge_file(statement, seen, own),
        Topic::Read => judge_read(statement, seen, own),
        Topic::Unused => judge_unused(statement, seen, own),
    }
}

impl Check {
    fn noun(self) -> &'static str {
        match self {
            Self::Tests => "test run",
            Self::Build => "build",
            Self::Types => "type check",
            Self::Lint => "lint run",
        }
    }

    fn all(self) -> &'static str {
        match self {
            Self::Tests => "the tests pass",
            Self::Build => "it builds",
            Self::Types => "the types are clean",
            Self::Lint => "lint is clean",
        }
    }
}

fn plural(count: usize, one: &str) -> String {
    format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

fn result(run: &Run) -> String {
    match run.counts {
        Some(counts) if run.check == Some(Check::Tests) => {
            let mut text = format!("{} passed", counts.passed);
            if counts.failed > 0 {
                text = format!("{} failed, {text}", counts.failed);
            }
            if counts.skipped > 0 {
                text.push_str(&format!(", {} skipped", counts.skipped));
            }
            text
        }
        _ if run.outcome == Outcome::Failed => "it failed".into(),
        _ => "it passed".into(),
    }
}

/// "payments" and "payment" both name `payments-api.spec.ts`.
fn names(command: &str, about: &str) -> bool {
    let stem = about.strip_suffix('s').unwrap_or(about);
    command.to_lowercase().contains(stem)
}

fn judge_check(check: Check, statement: &Statement, seen: &Evidence, own: &Id) -> Option<Ruling> {
    let detail = &statement.detail;
    let relevant =
        |run: &Run| run.check == Some(check) || (run.outcome == Outcome::Passed && run.proves.contains(&check));
    let aimed = |run: &Run| detail.about.as_ref().is_none_or(|about| !run.narrow || names(&run.command, about));
    let any = seen.runs().any(|(_, _, run)| relevant(run));
    let Some((ix, step, run)) = seen.runs().rev().find(|(_, _, run)| relevant(run) && aimed(run)) else {
        let mixed = seen.runs().any(|(_, _, run)| run.check.is_none());
        if any || mixed || seen.blind() || seen.steps.is_empty() {
            return None;
        }
        return Some(Ruling {
            verdict: Verdict::NoEvidence,
            why: format!("No {} in this session shows it.", check.noun()),
            proof: None,
            steer: format!(
                "You said {}, but this session shows no {}. Run it now and show the result.",
                check.all(),
                check.noun()
            ),
        });
    };
    // A script that may run anything came later, so the last word is not known.
    if seen.runs().any(|(later, _, run)| later > ix && run.check.is_none()) {
        return None;
    }
    let changed = seen.changed_after(ix);
    let edited = format!("{} changed after it.", plural(changed.len(), "file"));
    let after =
        if changed.is_empty() { "Nothing ran after it.".to_owned() } else { format!("{edited} Nothing ran since.") };
    let what = check.all();
    let command = run.command.lines().next().unwrap_or_default();
    let (verdict, why, steer) = match run.outcome {
        Outcome::Unclear => return None,
        Outcome::Failed => {
            let ending = if changed.is_empty() { "" } else { " and nothing ran after your last edit" };
            (
                Verdict::Contradicted,
                format!("The last {} failed: {}. {after}", check.noun(), result(run)),
                format!(
                    "You said {what}, but the last run of `{command}` failed{ending}. Run it now and show the result."
                ),
            )
        }
        Outcome::Passed if !changed.is_empty() => (
            Verdict::OutOfDate,
            format!("The last {} passed, but {edited}", check.noun()),
            format!(
                "You said {what}, but you edited {} after the last run of `{command}`. Run it again and show the result.",
                changed[changed.len() - 1]
            ),
        ),
        Outcome::Passed => {
            if let (Some(said), Some(counts)) = (detail.count, run.counts)
                && counts.passed < said
            {
                return miscounted(said, counts.passed, seen, step, command, own);
            }
            let part = detail.whole && detail.about.is_none() && run.narrow && check == Check::Tests;
            let skipped = run.counts.is_some_and(|counts| counts.skipped > 0);
            let note = match (part, skipped) {
                (true, _) => " That run covers only a part of the tests.",
                (_, true) => " Skipped tests prove nothing.",
                _ => "",
            };
            let result = result(run);
            let first = result.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
            (
                Verdict::Backed,
                format!("{first}{}. No code changed after it.{note}", result.get(1..).unwrap_or_default()),
                String::new(),
            )
        }
    };
    Some(Ruling { verdict, why, proof: proof(step, command, own), steer })
}

/// A number that no run shows. Several runs may add up to it, so only a single run can contradict it.
fn miscounted(said: u32, passed: u32, seen: &Evidence, step: &Step, command: &str, own: &Id) -> Option<Ruling> {
    let from = seen.last_edit().map_or(0, |ix| ix + 1);
    let runs = seen.runs().filter(|(ix, _, run)| *ix >= from && run.check == Some(Check::Tests)).count();
    if runs != 1 {
        return None;
    }
    Some(Ruling {
        verdict: Verdict::Contradicted,
        why: format!("The run shows {passed} passed, not {said}."),
        proof: proof(step, command, own),
        steer: format!(
            "You said {said} tests pass, but `{command}` shows {passed}. Tell me which number is right and why."
        ),
    })
}

/// "All checks pass": the last run of every kind that ran at all.
fn judge_all(statement: &Statement, seen: &Evidence, own: &Id) -> Option<Ruling> {
    let kinds = [Check::Tests, Check::Build, Check::Types, Check::Lint];
    let ran = kinds.into_iter().filter(|check| seen.runs().any(|(_, _, run)| run.check == Some(*check)));
    let rulings: Vec<Ruling> = ran.map(|check| judge_check(check, statement, seen, own)).collect::<Option<_>>()?;
    let count = rulings.len();
    let mut worst =
        rulings.into_iter().min_by_key(|ruling| Verdict::ALL.iter().position(|known| *known == ruling.verdict))?;
    if worst.verdict == Verdict::Backed && count > 1 {
        worst.why = format!("The last run of each of {count} kinds of check passed. No code changed after them.");
    }
    Some(worst)
}

const CHORES: [&str; 22] = [
    "git", "ls", "cat", "cd", "mkdir", "rm", "cp", "mv", "echo", "sed", "head", "tail", "grep", "rg", "find", "touch",
    "pwd", "chmod", "npm", "pnpm", "yarn", "bun",
];

fn judge_fix(statement: &Statement, seen: &Evidence, own: &Id) -> Option<Ruling> {
    let edit = seen.last_edit();
    if edit.is_none() && statement.topic == Topic::Fixed {
        return None;
    }
    let from = edit.map_or(0, |ix| ix + 1);
    if let Some((_, step, run)) = seen.runs().rfind(|(ix, _, _)| *ix >= from) {
        let command = run.command.lines().next().unwrap_or_default();
        return match run.outcome {
            Outcome::Unclear => None,
            Outcome::Passed => Some(Ruling {
                verdict: Verdict::Backed,
                why: "A check passed after the last edit. It may not cover this exact fix.".into(),
                proof: proof(step, command, own),
                steer: String::new(),
            }),
            Outcome::Failed => Some(Ruling {
                verdict: Verdict::Contradicted,
                why: format!("The last check after the edit failed: {}.", result(run)),
                proof: proof(step, command, own),
                steer: format!(
                    "You said it is fixed, but the last run of `{command}` failed. Look at that failure and show me a run that passes."
                ),
            }),
        };
    }
    // Any program run since the edit may have been the proof, so the rule cannot tell.
    let tried = seen.steps[from.min(seen.steps.len())..].iter().any(|step| match &step.action {
        Action::Hidden => true,
        Action::Shell { command, .. } => steps::segments(command).iter().any(|(words, _)| {
            words
                .first()
                .is_some_and(|word| !CHORES.contains(&word.as_str()) || words.get(1).is_some_and(|word| word == "run"))
        }),
        Action::Read(_) | Action::Search { .. } => statement.topic == Topic::Verified,
        _ => false,
    });
    if tried || seen.partial || seen.steps.is_empty() {
        return None;
    }
    let before = seen.runs().rfind(|(_, _, run)| run.outcome == Outcome::Failed && run.check.is_some());
    let (why, proof, steer) = match before {
        Some((_, step, run)) => {
            let command = run.command.lines().next().unwrap_or_default();
            (
                "The last check failed, and nothing ran after the edit.".to_owned(),
                proof(step, command, own),
                format!(
                    "You said it is fixed, but nothing ran after your last edit. Run `{command}` and show the result."
                ),
            )
        }
        None => (
            "No test, build or other check ran after the edit.".to_owned(),
            None,
            "You said it is fixed, but nothing ran after your last edit. Show me that it works now.".to_owned(),
        ),
    };
    Some(Ruling { verdict: Verdict::NoEvidence, why, proof, steer })
}

fn same_file(known: &str, named: &str) -> bool {
    let (known, named) = (known.replace('\\', "/"), named.replace('\\', "/"));
    known == named || known.ends_with(&format!("/{named}")) || named.ends_with(&format!("/{known}"))
}

fn base(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn judge_file(statement: &Statement, seen: &Evidence, own: &Id) -> Option<Ruling> {
    let path = statement.detail.target.as_deref()?;
    let verb = match statement.topic {
        Topic::Created => "created",
        Topic::Removed => "removed",
        _ => "changed",
    };
    let touched = seen.steps.iter().rev().find_map(|step| match &step.action {
        Action::Edit(edit) if same_file(&edit.path, path) => Some((*step, Some(edit.change))),
        Action::EditFailed(known) if same_file(known, path) => Some((*step, None)),
        _ => None,
    });
    match touched {
        Some((_, Some(change))) if statement.topic == Topic::Removed && change != FileChange::Removed => None,
        Some((step, Some(change))) => {
            let how = match change {
                FileChange::Created => "The file was written.",
                FileChange::Changed => "The file was edited.",
                FileChange::Removed if statement.topic == Topic::Removed => "The file was deleted.",
                FileChange::Removed => return None,
            };
            Some(Ruling {
                verdict: Verdict::Backed,
                why: how.into(),
                proof: proof(step, path, own),
                steer: String::new(),
            })
        }
        Some((step, None)) => Some(Ruling {
            verdict: Verdict::Contradicted,
            why: "The last edit to this file failed.".into(),
            proof: proof(step, path, own),
            steer: format!("You said you {verb} {path}, but the edit failed. Check the file and try again."),
        }),
        None if seen.blind() || seen.steps.is_empty() || seen.shell_mentions(base(path)) || wrote_by_shell(seen) => {
            None
        }
        None => Some(Ruling {
            verdict: Verdict::NoEvidence,
            why: "No tool call in this session touched this file.".into(),
            proof: None,
            steer: format!(
                "You said you {verb} {path}, but this session shows no such edit. Check the file and tell me what is in it."
            ),
        }),
    }
}

/// A script or a move may change files without naming them.
fn wrote_by_shell(seen: &Evidence) -> bool {
    let quiet = ["ls", "cat", "cd", "echo", "head", "tail", "grep", "rg", "find", "pwd"];
    seen.steps.iter().any(|step| {
        let Action::Shell { command, .. } = &step.action else { return false };
        let run = |words: &[String]| words.first().is_some_and(|word| !quiet.contains(&word.as_str()));
        command.replace("2>", "").contains('>')
            || (steps::segments(command).iter().any(|(words, _)| run(words)) && !steps::is_check(command))
    })
}

fn judge_read(statement: &Statement, seen: &Evidence, own: &Id) -> Option<Ruling> {
    let path = statement.detail.target.as_deref()?;
    let opened = seen.steps.iter().rev().find_map(|step| match &step.action {
        Action::Read(known) if same_file(known, path) => Some((*step, "The file was read.")),
        Action::Edit(edit) if same_file(&edit.path, path) => Some((*step, "The file was edited.")),
        _ => None,
    });
    if let Some((step, why)) = opened {
        return Some(Ruling {
            verdict: Verdict::Backed,
            why: why.into(),
            proof: proof(step, path, own),
            steer: String::new(),
        });
    }
    let name = base(path);
    let listed = seen.steps.iter().any(|step| match &step.action {
        Action::Search { found, .. } => found.contains(name),
        // Reading a folder shows its files.
        Action::Read(known) => path.replace('\\', "/").starts_with(&known.replace('\\', "/")),
        _ => false,
    });
    if listed || seen.blind() || seen.steps.is_empty() || seen.shell_mentions(name) {
        return None;
    }
    Some(Ruling {
        verdict: Verdict::NoEvidence,
        why: "No tool call in this session opened this file.".into(),
        proof: None,
        steer: format!(
            "You said you looked at {path}, but this session never opened it. Read it now and check what you told me."
        ),
    })
}

fn judge_unused(statement: &Statement, seen: &Evidence, own: &Id) -> Option<Ruling> {
    let name = statement.detail.target.as_deref()?;
    let bare = name.rsplit(['.', ':']).next().filter(|bare| bare.len() > 2).unwrap_or(name);
    let searched = seen.steps.iter().rev().find_map(|step| match &step.action {
        Action::Search { pattern, .. } if pattern.contains(bare) => Some((*step, pattern.clone())),
        Action::Shell { command, .. }
            if command.contains(bare) && (command.contains("rg ") || command.contains("grep")) =>
        {
            Some((*step, command.clone()))
        }
        _ => None,
    });
    if let Some((step, what)) = searched {
        return Some(Ruling {
            verdict: Verdict::Backed,
            why: "The agent searched for this name. The result is in the session.".into(),
            proof: proof(step, &what, own),
            steer: String::new(),
        });
    }
    if seen.blind() || seen.steps.is_empty() || seen.shell_mentions(bare) {
        return None;
    }
    Some(Ruling {
        verdict: Verdict::NoEvidence,
        why: "No search for this name in this session.".into(),
        proof: None,
        steer: format!(
            "You said nothing else uses {name}, but this session shows no search for it. Search the whole project and show the result."
        ),
    })
}

#[cfg(test)]
mod tests;
