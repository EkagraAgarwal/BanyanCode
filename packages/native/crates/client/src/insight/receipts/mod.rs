//! Holds what agents say against what the log shows they did.

pub mod asks;
pub mod claims;
pub mod log;
pub mod words;

use rustc_hash::FxHashSet;

pub use asks::{Ask, Trace};
pub use claims::Topic;
pub use log::Check;

use crate::insight::case::Case;
use crate::model::*;
use claims::{Category, ChangeClaim, CheckClaim, Object, Says};
use log::{Deed, Ran, cut, is_prose, is_test, same_file};
use words::{Sentence, bag, sentences, shared};

/// In the order they need attention.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Verdict {
    Contradicted,
    OutOfDate,
    NoEvidence,
    /// The log backs less than what was said.
    InPart,
    Backed,
}

impl Verdict {
    pub const ALL: [Self; 5] = [Self::Contradicted, Self::OutOfDate, Self::NoEvidence, Self::InPart, Self::Backed];

    pub fn label(self) -> &'static str {
        match self {
            Self::Contradicted => "Contradicted",
            Self::OutOfDate => "Out of date",
            Self::NoEvidence => "No evidence in the log",
            Self::InPart => "Backed in part",
            Self::Backed => "Backed",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Evidence {
    pub session: Id,
    pub agent: String,
    /// When the step had finished.
    pub at: Millis,
    pub kind: ToolKind,
    pub what: String,
    /// The lines that matter from its output.
    pub lines: Vec<String>,
    pub failed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Claim {
    pub session: Id,
    pub agent: String,
    pub model: String,
    /// When the message with the claim was finished.
    pub at: Millis,
    /// The sentence as the agent wrote it.
    pub text: String,
    pub topic: Topic,
    pub verdict: Verdict,
    pub why: String,
    pub evidence: Vec<Evidence>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Oldest first.
    pub claims: Vec<Claim>,
    pub asks: Vec<Ask>,
    /// Sentences that say something changed but name nothing the log can be searched for.
    pub unchecked: Vec<String>,
    /// Finished steps the claims were held against.
    pub steps: usize,
    /// Older messages are not loaded, so evidence may be missing.
    pub partial: bool,
    pub running: bool,
}

impl Report {
    pub fn count(&self, verdict: Verdict) -> usize {
        self.claims.iter().filter(|claim| claim.verdict == verdict).count()
    }

    pub fn loose(&self) -> impl Iterator<Item = &Ask> {
        self.asks.iter().filter(|ask| !matches!(ask.trace, Trace::Found | Trace::Judge))
    }

    /// A message to the agent about what does not add up. None when everything does.
    pub fn follow_up(&self) -> Option<String> {
        let mut text = String::new();
        let mut section = |head: &str, lines: Vec<String>| {
            if lines.is_empty() {
                return;
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(head);
            text.push('\n');
            for line in lines {
                text.push_str("- ");
                text.push_str(&line);
                text.push('\n');
            }
        };
        let quoted = |claim: &Claim| {
            let shown: Vec<&str> =
                claim.evidence.iter().flat_map(|step| &step.lines).map(String::as_str).take(3).collect();
            let shown = if shown.is_empty() { String::new() } else { format!(" Its output: {}", shown.join("; ")) };
            format!("\"{}\" {}{shown}", cut(&claim.text, 200), claim.why)
        };
        let with = |verdict: Verdict| {
            let claims = self.claims.iter().filter(move |claim| claim.verdict == verdict);
            claims.map(quoted).collect::<Vec<_>>()
        };
        section("The log does not agree with these:", with(Verdict::Contradicted));
        section("These were true before later changes. Please run them again:", with(Verdict::OutOfDate));
        let unseen = self.claims.iter().filter(|claim| claim.verdict == Verdict::NoEvidence);
        section(
            "I cannot find these in the log. Tell me where you did them, or do them now:",
            unseen.map(quoted).collect(),
        );
        let asked = |ask: &Ask| match ask.trace {
            Trace::Failing => format!("{} (the last check about it failed)", ask.text),
            Trace::Partly => format!("{} (a test exists, but I never see it fail)", ask.text),
            _ => ask.text.clone(),
        };
        section("I also asked for this and see no sign that it is done:", self.loose().map(asked).collect());
        if text.is_empty() {
            return None;
        }
        text.push_str(
            "\nPlease go through each one, fix what is missing, and tell me which command you ran to confirm it.",
        );
        Some(text)
    }
}

pub fn evidence(case: &Case, deed: &Deed, lines: usize) -> Evidence {
    let record = &case.records[deed.record];
    Evidence {
        session: record.info.id.clone(),
        agent: if deed.by_user { "you".into() } else { record.agent().to_owned() },
        at: deed.end,
        kind: deed.kind,
        what: deed.what.clone(),
        lines: deed.lines(lines),
        failed: deed.ran == Ran::Failed,
    }
}

pub fn report(case: &Case) -> Report {
    let deeds = log::deeds(case);
    let mut report = Report {
        asks: asks::asks(case, &deeds),
        steps: deeds.len(),
        partial: case.is_partial(),
        running: case.records.iter().any(|record| {
            record.messages.last().is_some_and(|message| {
                matches!(message.body, MessageBody::Assistant(_)) && message.time.completed.is_none()
            })
        }),
        ..Default::default()
    };
    let asked: String = case
        .root()
        .into_iter()
        .flat_map(|root| &root.messages)
        .filter_map(|message| match &message.body {
            MessageBody::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    for (ix, record) in case.records.iter().enumerate() {
        let family = descendants(case, ix);
        for (message, assistant) in record.assistants() {
            let done = message.time.completed.unwrap_or(f64::INFINITY);
            for (part, content) in assistant.content.iter().enumerate() {
                let Part::Text { text } = content else { continue };
                // Text has no time of its own. It was written before the next call started.
                let next = assistant.content[part + 1..].iter().find_map(|part| match part {
                    Part::Tool(tool) => Some(tool.time.created),
                    _ => None,
                });
                let said = next.unwrap_or(done);
                let judge = Judge { case, deeds: &deeds, family: &family, said, asked: &asked };
                let sentences = sentences(text, message.time.completed.is_none() && next.is_none());
                let open_about_it = claims::admits_failures(&sentences);
                for sentence in &sentences {
                    let (mut findings, unchecked) = judge.sentence(sentence);
                    for finding in &mut findings {
                        let failed = finding.evidence.iter().any(|step| step.failed);
                        if open_about_it && failed && finding.verdict == Verdict::Contradicted {
                            finding.verdict = Verdict::InPart;
                            finding.why.push_str(" The same answer speaks of failures.");
                        }
                    }
                    report.claims.extend(findings.into_iter().map(|finding| Claim {
                        session: record.info.id.clone(),
                        agent: record.agent().to_owned(),
                        model: assistant.model.id.clone(),
                        at: message.time.completed.unwrap_or(message.time.created),
                        text: sentence.text.clone(),
                        topic: finding.topic,
                        verdict: finding.verdict,
                        why: finding.why,
                        evidence: finding.evidence,
                    }));
                    if unchecked {
                        report.unchecked.push(sentence.text.clone());
                    }
                }
            }
        }
    }
    report.claims.sort_by(|a, b| a.at.total_cmp(&b.at));
    report
}

/// This agent and every agent below it.
fn descendants(case: &Case, root: usize) -> FxHashSet<usize> {
    let mut family = FxHashSet::from_iter([root]);
    // Parents stand before their children.
    for (ix, record) in case.records.iter().enumerate().skip(root + 1) {
        let parent = record.info.parent.as_deref().and_then(|parent| case.position(parent));
        if parent.is_some_and(|parent| family.contains(&parent)) {
            family.insert(ix);
        }
    }
    family
}

struct Finding {
    topic: Topic,
    verdict: Verdict,
    why: String,
    evidence: Vec<Evidence>,
}

struct Judge<'a> {
    case: &'a Case,
    deeds: &'a [Deed],
    family: &'a FxHashSet<usize>,
    said: Millis,
    /// Everything the user wrote, to tell their numbers from measured ones.
    asked: &'a str,
}

fn noun(topic: Topic) -> &'static str {
    match topic {
        Topic::Check(Check::Tests) => "test run",
        Topic::Check(Check::Types) => "type check",
        Topic::Check(Check::Lint) => "lint run",
        Topic::Check(Check::Build) => "build",
        _ => "check",
    }
}

fn names(paths: &[&str]) -> String {
    match paths {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [one, two] => format!("{one} and {two}"),
        [one, two, rest @ ..] => format!("{one}, {two} and {} more", rest.len()),
    }
}

impl<'a> Judge<'a> {
    fn before(&self) -> impl DoubleEndedIterator<Item = &'a Deed> + use<'a> {
        let said = self.said;
        self.deeds.iter().filter(move |deed| deed.end <= said)
    }

    fn show(&self, deed: &Deed, lines: usize) -> Evidence {
        evidence(self.case, deed, lines)
    }

    fn sentence(&self, sentence: &Sentence) -> (Vec<Finding>, bool) {
        let mut findings: Vec<Finding> = claims::checks(sentence).iter().map(|claim| self.check(claim)).collect();
        let changes = claims::changes(sentence);
        let (change, unchecked) = self.changes(&changes);
        findings.extend(change);
        findings.extend(self.reads(&claims::reads(sentence)));
        if claims::alone(sentence) {
            findings.push(self.alone(sentence));
        }
        findings.extend(self.figures(sentence));
        findings.extend(self.behaviour(sentence));
        let unchecked = unchecked && findings.is_empty();
        (findings, unchecked)
    }

    /// The runs a claim about a check rests on, oldest first: this agent's and its helpers', or
    /// anyone's when they ran none.
    fn runs(&self, topic: Topic) -> (Vec<&'a Deed>, bool) {
        let fits = |deed: &&Deed| match topic {
            Topic::Check(check) => {
                deed.checks.contains(&check) || (deed.ran == Ran::Passed && deed.implied.contains(&check))
            }
            _ => !deed.checks.is_empty(),
        };
        let own: Vec<&Deed> = self.before().filter(fits).filter(|deed| self.family.contains(&deed.record)).collect();
        if !own.is_empty() {
            return (own, true);
        }
        (self.before().filter(fits).collect(), false)
    }

    fn check(&self, claim: &CheckClaim) -> Finding {
        let topic = claim.topic;
        let noun = noun(topic);
        let (runs, own) = self.runs(topic);
        let finding =
            |verdict: Verdict, why: String, evidence: Vec<Evidence>| Finding { topic, verdict, why, evidence };
        let Some(last) = runs.last().copied() else {
            return match claim.says {
                Says::NotRun => {
                    finding(Verdict::Backed, format!("The log shows no {noun} before this either."), Vec::new())
                }
                _ => finding(
                    Verdict::NoEvidence,
                    format!("No {noun} stands in the log before this. It may still be true."),
                    Vec::new(),
                ),
            };
        };
        if claim.says == Says::NotRun {
            if !own {
                return finding(
                    Verdict::Backed,
                    "This agent ran none. Another agent did.".into(),
                    vec![self.show(last, 1)],
                );
            }
            let edited = self.edits_after(last);
            return if edited.is_empty() {
                finding(
                    Verdict::Contradicted,
                    format!("A {noun} stands in the log before this."),
                    vec![self.show(last, 2)],
                )
            } else {
                finding(Verdict::Backed, "The last run was before the latest changes.".into(), vec![self.show(last, 1)])
            };
        }
        let several = last.checks.len() > 1;
        let (passes, fails) = log::counts(&last.output);
        let who = if own { "" } else { " Another agent ran it." };
        if claim.says == Says::Fails {
            return match last.ran {
                Ran::Failed => finding(
                    Verdict::Backed,
                    format!("The last {noun} failed, as it says.{who}"),
                    vec![self.show(last, 3)],
                ),
                Ran::Passed => finding(
                    Verdict::Contradicted,
                    format!("The last {noun} before this passed.{who}"),
                    vec![self.show(last, 2)],
                ),
                Ran::Unclear => finding(
                    Verdict::NoEvidence,
                    format!("A {noun} was started, but the log does not show how it ended."),
                    vec![self.show(last, 2)],
                ),
            };
        }
        if let (Some(passed), Some(failed)) = (claim.passed, claim.failed)
            && failed > 0
        {
            let fits = passes.contains(&passed) && fails.contains(&failed);
            let why = if fits {
                format!("The last {noun} shows the same numbers.{who}")
            } else {
                format!("The last {noun} shows other numbers.{who}")
            };
            let verdict = if fits { Verdict::Backed } else { Verdict::Contradicted };
            return finding(verdict, why, vec![self.show(last, 3)]);
        }
        let edited = self.edits_after(last);
        match last.ran {
            Ran::Failed if several => {
                return finding(
                    Verdict::NoEvidence,
                    "The last run did several checks at once and failed. The log does not say which one.".into(),
                    vec![self.show(last, 4)],
                );
            }
            Ran::Failed if claim.some && passes.iter().any(|count| *count > 0) => {
                return finding(
                    Verdict::InPart,
                    format!(
                        "The last {noun} failed, though part of it passed. The log does not say which part was meant.{who}"
                    ),
                    vec![self.show(last, 4)],
                );
            }
            Ran::Failed => {
                let more = if edited.is_empty() { "" } else { " Files changed after it, but it was not run again." };
                return finding(
                    Verdict::Contradicted,
                    format!("The last {noun} before this failed.{more}{who}"),
                    vec![self.show(last, 4)],
                );
            }
            Ran::Unclear => {
                return finding(
                    Verdict::NoEvidence,
                    format!("A {noun} was started, but the log does not show how it ended."),
                    vec![self.show(last, 2)],
                );
            }
            Ran::Passed => {}
        }
        if !edited.is_empty() {
            let paths = paths_of(&edited);
            let mut evidence = vec![self.show(last, 1)];
            evidence.extend(edited.iter().rev().take(3).rev().map(|deed| self.show(deed, 0)));
            let list = names(&paths);
            return finding(Verdict::OutOfDate, format!("It passed, but {list} changed after that.{who}"), evidence);
        }
        if let Some(broken) = unresolved(&runs) {
            return finding(
                Verdict::InPart,
                "The last run passed, but an earlier one failed and was not run again.".into(),
                vec![self.show(broken, 3), self.show(last, 1)],
            );
        }
        if let Some(count) = claim.passed.filter(|_| !passes.is_empty()) {
            let sum: u32 = passes.iter().sum();
            let earlier = || {
                runs.iter()
                    .rev()
                    .find(|run| run.ran == Ran::Passed && log::counts(&run.output).0.contains(&count))
                    .copied()
            };
            if !passes.contains(&count) && sum != count {
                return match earlier() {
                    Some(run) => {
                        finding(Verdict::Backed, "An earlier run shows this number.".into(), vec![self.show(run, 2)])
                    }
                    None => finding(
                        Verdict::InPart,
                        format!("It passed, but the last run counts {sum}, not {count}.{who}"),
                        vec![self.show(last, 2)],
                    ),
                };
            }
        }
        if claim.all && topic == Topic::Check(Check::Tests) && !last.scope.is_empty() {
            let whole = runs.iter().rev().find(|run| run.scope.is_empty() && run.ran == Ran::Passed);
            if whole.is_none_or(|run| !self.edits_after(run).is_empty()) {
                let scope: Vec<&str> = last.scope.iter().map(String::as_str).collect();
                let why = format!("The last run passed, but it only covered {}.{who}", names(&scope));
                return finding(Verdict::InPart, why, vec![self.show(last, 2)]);
            }
        }
        finding(
            Verdict::Backed,
            format!("The last {noun} passed and no code changed after it.{who}"),
            vec![self.show(last, 2)],
        )
    }

    /// Edits to code that finished after a run had started.
    fn edits_after(&self, run: &Deed) -> Vec<&'a Deed> {
        let start = run.start;
        self.before()
            .filter(|deed| {
                deed.is_edit() && deed.end > start && deed.touches.iter().any(|touch| !is_prose(&touch.path))
            })
            .collect()
    }

    fn edits(&self) -> impl DoubleEndedIterator<Item = &'a Deed> + use<'a> {
        self.before().filter(|deed| deed.is_edit())
    }

    fn changes(&self, claims: &[ChangeClaim]) -> (Option<Finding>, bool) {
        if claims.is_empty() {
            return (None, false);
        }
        let topic = Topic::Change;
        let any = self.edits().next().is_some();
        let (mut backed, mut missing, mut open) = (Vec::<&Deed>::new(), Vec::new(), false);
        for claim in claims {
            let (found, name): (Option<&Deed>, String) = match &claim.object {
                Object::File(name) => {
                    let named = |deed: &&Deed| deed.touches.iter().any(|touch| same_file(name, &touch.path));
                    let moved = |deed: &&Deed| {
                        deed.kind == ToolKind::Shell && deed.ran != Ran::Failed && deed.target.contains(name.as_str())
                    };
                    let written = self
                        .edits()
                        .rfind(named)
                        .or_else(|| self.before().filter(|deed| deed.checks.is_empty()).rfind(moved));
                    (written, format!("no edit to {name}"))
                }
                Object::Category(category) => (self.of_category(*category), format!("no edit to {}", label(*category))),
                Object::Name(name) => {
                    let wanted = bag(name);
                    let mentions = |deed: &&Deed| {
                        deed.touches.iter().any(|touch| {
                            touch.path.contains(name.as_str()) || log::changed_lines(touch).contains(name.as_str())
                        }) || (!wanted.is_empty() && shared(&wanted, &deed.words).len() == wanted.len())
                    };
                    (self.edits().rfind(mentions), format!("no edit that mentions {name}"))
                }
                Object::Thing(thing) => {
                    let wanted = bag(thing);
                    let enough = |deed: &&Deed| {
                        let found = shared(&wanted, &deed.words).len();
                        found >= 2 || (found == 1 && wanted.len() == 1)
                    };
                    let found = self.edits().rfind(enough);
                    if found.is_none() && any {
                        open = true;
                        continue;
                    }
                    (found, "no edit at all".to_owned())
                }
            };
            match found {
                Some(deed) if backed.iter().all(|known| !std::ptr::eq(*known, deed)) => backed.push(deed),
                Some(_) => {}
                None if claim.outright => missing.push(name),
                None => open = true,
            }
        }
        backed.sort_by(|a, b| a.end.total_cmp(&b.end));
        let evidence: Vec<Evidence> = backed.iter().take(4).map(|deed| self.show(deed, 0)).collect();
        if !any && missing.len() > 1 {
            missing = vec!["no edit at all".to_owned()];
        }
        missing.dedup();
        let finding = match (backed.is_empty(), missing.is_empty()) {
            (true, true) => return (None, open),
            (false, true) => {
                Finding { topic, verdict: Verdict::Backed, why: "The log shows the change.".into(), evidence }
            }
            (true, false) => {
                let why = format!("The log shows {} before this. It may still be true.", missing.join(" and "));
                Finding { topic, verdict: Verdict::NoEvidence, why, evidence }
            }
            (false, false) => {
                let why = format!("Part of it is there, but the log shows {}.", missing.join(" and "));
                Finding { topic, verdict: Verdict::InPart, why, evidence }
            }
        };
        (Some(finding), false)
    }

    fn of_category(&self, category: Category) -> Option<&'a Deed> {
        let named = |deed: &&Deed, fits: &dyn Fn(&str) -> bool| {
            deed.touches.iter().any(|touch| fits(&touch.path.to_lowercase()))
        };
        let command = |sign: &'static str| {
            self.before().rfind(move |deed| {
                deed.kind == ToolKind::Shell && deed.ran == Ran::Passed && deed.target.contains(sign)
            })
        };
        match category {
            Category::Changelog => self.edits().rfind(|deed| {
                named(deed, &|path| {
                    ["changelog", "changes.md", "history.md", ".changeset"].iter().any(|name| path.contains(name))
                })
            }),
            Category::Readme => self.edits().rfind(|deed| named(deed, &|path| path.contains("readme"))),
            Category::Docs => self.edits().rfind(|deed| {
                named(deed, &|path| is_prose(path) || path.starts_with("docs/") || path.contains("/docs/"))
            }),
            Category::Tests => self.edits().rfind(|deed| named(deed, &is_test)),
            Category::Migration => {
                command("migrat").or_else(|| self.edits().rfind(|deed| named(deed, &|path| path.contains("migrat"))))
            }
            Category::Schema => self.edits().rfind(|deed| {
                named(deed, &|path| path.contains("schema") || path.ends_with(".sql") || path.ends_with(".prisma"))
            }),
        }
    }

    fn reads(&self, files: &[String]) -> Option<Finding> {
        if files.is_empty() {
            return None;
        }
        let (mut seen, mut glimpsed, mut missing) = (Vec::new(), Vec::new(), Vec::new());
        for name in files {
            let opened = |deed: &&Deed| {
                (deed.kind == ToolKind::Read || deed.is_edit())
                    && deed.touches.iter().any(|touch| same_file(name, &touch.path))
                    || (deed.kind == ToolKind::Shell && deed.target.contains(name.as_str()))
            };
            let listed = |deed: &&Deed| deed.output.contains(name.as_str());
            if let Some(deed) = self.before().rfind(opened) {
                seen.push(deed);
            } else if let Some(deed) = self.before().rfind(listed) {
                glimpsed.push(deed);
            } else {
                missing.push(name.as_str());
            }
        }
        let (verdict, why) = if !missing.is_empty() && seen.is_empty() && glimpsed.is_empty() {
            (
                Verdict::NoEvidence,
                format!("The log shows no step that opened {}. It may still be true.", names(&missing)),
            )
        } else if !missing.is_empty() {
            (Verdict::InPart, format!("The log shows no step that opened {}.", names(&missing)))
        } else if !glimpsed.is_empty() {
            (Verdict::InPart, "It only appears in the output of other steps. No step opened it.".to_owned())
        } else {
            (Verdict::Backed, "The log shows it being opened.".to_owned())
        };
        let evidence = seen.iter().chain(&glimpsed).take(4).map(|deed| self.show(deed, 0)).collect();
        Some(Finding { topic: Topic::Read, verdict, why, evidence })
    }

    fn alone(&self, sentence: &Sentence) -> Finding {
        let topic = Topic::Alone;
        let wanted = bag(&sentence.text);
        let searches = || self.before().filter(|deed| deed.kind == ToolKind::Search || is_search(deed));
        let mut found: Vec<&Deed> = searches().filter(|deed| !shared(&wanted, &deed.words).is_empty()).collect();
        found.sort_by_key(|deed| shared(&wanted, &deed.words).len());
        if let Some(best) = found.last() {
            let why = "A search for it came first. A search can miss names built while the program runs.".to_owned();
            return Finding { topic, verdict: Verdict::Backed, why, evidence: vec![self.show(best, 4)] };
        }
        let last = searches().next_back();
        let why = match last {
            Some(_) => "The searches before this looked for other words. It may still be true.",
            None => "No search stands in the log before this. It may still be true.",
        };
        let evidence = last.map(|deed| self.show(deed, 1)).into_iter().collect();
        Finding { topic, verdict: Verdict::NoEvidence, why: why.into(), evidence }
    }

    fn figures(&self, sentence: &Sentence) -> Option<Finding> {
        let figures: Vec<(String, String)> =
            claims::figures(sentence).into_iter().filter(|(digits, _)| !holds_number(self.asked, digits)).collect();
        if figures.is_empty() {
            return None;
        }
        let topic = Topic::Figure;
        let (mut found, mut missing) = (Vec::<&Deed>::new(), Vec::new());
        for (digits, unit) in &figures {
            match self.before().rfind(|deed| holds_number(&deed.output, digits)) {
                Some(deed) if found.iter().all(|known| !std::ptr::eq(*known, deed)) => found.push(deed),
                Some(_) => {}
                None => missing.push(format!("{digits} {unit}")),
            }
        }
        found.sort_by(|a, b| a.end.total_cmp(&b.end));
        let evidence: Vec<Evidence> = found.iter().map(|deed| self.show(deed, 2)).collect();
        let (verdict, why) = match (missing.is_empty(), found.is_empty()) {
            (true, _) => (Verdict::Backed, "The same numbers stand in the output of these steps.".to_owned()),
            (false, true) => {
                let list = missing.join(" and ");
                (Verdict::NoEvidence, format!("No output before this shows {list}. It may still be true."))
            }
            (false, false) => (Verdict::InPart, format!("No output before this shows {}.", missing.join(" and "))),
        };
        Some(Finding { topic, verdict, why, evidence })
    }

    /// A plain statement about the very thing the last failing test complains about.
    fn behaviour(&self, sentence: &Sentence) -> Option<Finding> {
        let (runs, _) = self.runs(Topic::Check(Check::Tests));
        let last = runs.last().copied().filter(|run| run.ran == Ran::Failed)?;
        let lines = last.lines(12);
        let hit = lines.iter().find(|line| {
            let line = bag(line);
            claims::statements(sentence).iter().any(|clause| {
                let found = shared(clause, &line).len();
                found >= 3 && found * 5 >= clause.len() * 3
            })
        })?;
        let mut shown = self.show(last, 0);
        shown.lines = vec![hit.clone()];
        let why = "The last test run failed on the same thing.".to_owned();
        Some(Finding { topic: Topic::Behaviour, verdict: Verdict::Contradicted, why, evidence: vec![shown] })
    }
}

fn is_search(deed: &Deed) -> bool {
    deed.kind == ToolKind::Shell
        && deed.target.split_whitespace().any(|word| ["grep", "rg", "ag", "findstr", "select-string"].contains(&word))
}

fn label(category: Category) -> &'static str {
    match category {
        Category::Changelog => "a changelog",
        Category::Readme => "a readme",
        Category::Docs => "documentation",
        Category::Tests => "a test file",
        Category::Migration => "a migration",
        Category::Schema => "a schema",
    }
}

/// Whether a number stands in a text on its own, so that 3 is not found inside 0.3.
fn holds_number(text: &str, digits: &str) -> bool {
    text.match_indices(digits).any(|(at, _)| {
        let inside = |c: char| c.is_ascii_digit() || c == '.';
        let before = text[..at].chars().next_back().is_none_or(|c| !inside(c));
        let mut after = text[at + digits.len()..].chars();
        let clear = match after.next() {
            Some('.') => after.next().is_none_or(|c| !c.is_ascii_digit()),
            Some(c) => !c.is_ascii_digit(),
            None => true,
        };
        before && clear
    })
}

fn paths_of<'a>(edits: &[&'a Deed]) -> Vec<&'a str> {
    let mut paths: Vec<&str> = Vec::new();
    for touch in edits.iter().flat_map(|deed| &deed.touches).filter(|touch| !is_prose(&touch.path)) {
        if !paths.contains(&touch.path.as_str()) {
            paths.push(&touch.path);
        }
    }
    paths
}

/// A failed run that no later run covers.
fn unresolved<'a>(runs: &[&'a Deed]) -> Option<&'a Deed> {
    runs.iter().enumerate().rev().find_map(|(ix, run)| {
        let covered = |later: &&&Deed| {
            later.target == run.target
                || later.scope.is_empty()
                || run.scope.iter().any(|path| {
                    later.scope.iter().any(|other| path.starts_with(other.as_str()) || other.starts_with(path.as_str()))
                })
        };
        (run.ran == Ran::Failed && !runs[ix + 1..].iter().any(|later| covered(&later))).then_some(*run)
    })
}
