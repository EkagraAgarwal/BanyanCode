//! Splits what the user asked for into parts and looks for a trace of each one.

use rustc_hash::FxHashSet;

use super::log::{Check, Deed, Ran, is_prose, is_test};
use super::words::{Sentence, Word, bag, sentences, shared};
use super::{Evidence, evidence};
use crate::insight::case::Case;
use crate::model::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Trace {
    /// Steps in the log seem to work on it.
    Found,
    /// Worked on, but a check that talks about it failed last.
    Failing,
    /// Done, but the log does not show all that was asked.
    Partly,
    /// An answer or a delegated task mentions it. No step seems to do it.
    Mentioned,
    Missing,
    /// A limit such as "keep it small". The log cannot say whether it holds.
    Judge,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub text: String,
    pub session: Id,
    pub at: Millis,
    pub trace: Trace,
    pub why: String,
    pub evidence: Vec<Evidence>,
}

#[derive(Clone, Copy, PartialEq)]
enum Want {
    Test,
    Doc,
    Find,
    Run,
    Limit,
    Change,
}

const DOING: &[&str] = &[
    "add",
    "adjust",
    "align",
    "allow",
    "apply",
    "build",
    "bring",
    "bump",
    "change",
    "check",
    "clean",
    "combine",
    "configure",
    "convert",
    "correct",
    "cover",
    "create",
    "cut",
    "delete",
    "deploy",
    "describe",
    "design",
    "disable",
    "document",
    "drop",
    "enable",
    "explain",
    "export",
    "extend",
    "extract",
    "figure",
    "find",
    "fix",
    "generate",
    "get",
    "give",
    "handle",
    "hide",
    "identify",
    "implement",
    "improve",
    "inline",
    "install",
    "introduce",
    "investigate",
    "keep",
    "limit",
    "list",
    "log",
    "look",
    "make",
    "measure",
    "merge",
    "migrate",
    "move",
    "note",
    "optimise",
    "optimize",
    "patch",
    "port",
    "prevent",
    "profile",
    "propose",
    "prove",
    "publish",
    "put",
    "raise",
    "read",
    "reduce",
    "refactor",
    "refresh",
    "reject",
    "remove",
    "rename",
    "replace",
    "reproduce",
    "require",
    "restore",
    "return",
    "revert",
    "review",
    "rewrite",
    "run",
    "save",
    "search",
    "send",
    "set",
    "shorten",
    "show",
    "simplify",
    "speed",
    "split",
    "start",
    "stop",
    "store",
    "summarise",
    "summarize",
    "support",
    "swap",
    "switch",
    "tell",
    "test",
    "trace",
    "tune",
    "turn",
    "update",
    "upgrade",
    "use",
    "validate",
    "verify",
    "wire",
    "wrap",
    "write",
];
const LIMITS: &[&str] = &["keep", "don't", "never", "avoid", "without", "leave", "stay"];
const POLITE: &[&str] = &["please", "also", "then", "now", "and", "just", "finally", "next", "first", "lastly", "so"];

/// The verb a part starts with, past the polite words. "Do not" counts as a limit.
fn opening(words: &[Word]) -> Option<(&str, usize)> {
    let mut ix = words.iter().take_while(|word| POLITE.contains(&word.text.as_str())).count();
    let text = |ix: usize| words.get(ix).map(|word| word.text.as_str()).unwrap_or_default();
    let two = (text(ix), text(ix + 1));
    if ["can", "could", "would", "will"].contains(&two.0) && two.1 == "you" {
        ix += 2;
    }
    if two == ("do", "not") {
        return Some(("don't", ix));
    }
    if ["let's", "to"].contains(&text(ix)) {
        ix += 1;
    }
    ix += words[ix.min(words.len())..].iter().take_while(|word| POLITE.contains(&word.text.as_str())).count();
    let first = text(ix);
    (DOING.contains(&first) || LIMITS.contains(&first)).then_some((words.get(ix)?.text.as_str(), ix))
}

/// The things asked for in one sentence.
pub fn parts(sentence: &Sentence) -> Vec<String> {
    let words = &sentence.words;
    let mut cuts = vec![0];
    for ix in 1..words.len() {
        let joins = words[ix - 1].pause || ["and", "then"].contains(&words[ix].text.as_str());
        if !joins || opening(&words[ix..]).is_none() {
            continue;
        }
        let long = |from: usize, to: usize| {
            words[from..to].iter().filter(|word| !POLITE.contains(&word.text.as_str())).count() >= 2
        };
        let from = cuts.last().copied().unwrap_or_default();
        if long(from, ix) && long(ix, words.len()) {
            cuts.push(ix);
        }
    }
    let mut parts = Vec::new();
    for (nth, &from) in cuts.iter().enumerate() {
        let to = cuts.get(nth + 1).copied().unwrap_or(words.len());
        let part = &words[from..to];
        let wants = |word: &Word| ["should", "must", "need", "needs", "want", "wants"].contains(&word.text.as_str());
        if opening(part).is_none() && !part.iter().any(wants) {
            continue;
        }
        let skipped = part.iter().take_while(|word| ["and", "then", "also"].contains(&word.text.as_str())).count();
        let Some((first, last)) = part.get(skipped).zip(part.last()) else { continue };
        let end = if nth + 1 == cuts.len() { sentence.text.chars().count() } else { last.to };
        // A quotation has no words of its own, so the text up to the next part is kept whole.
        parts.push(sentence.slice(first.from, end).trim_end_matches('.').to_owned());
    }
    parts
}

fn want(text: &str, words: &[Word]) -> Want {
    let verb = opening(words).map(|(verb, _)| verb).unwrap_or_default();
    let has = |names: &[&str]| words.iter().any(|word| names.contains(&word.text.as_str()));
    if LIMITS.contains(&verb) {
        return Want::Limit;
    }
    if verb == "document"
        || text.to_lowercase().contains("write down")
        || has(&["docs", "readme", "changelog", "runbook", "documentation"])
        || words.iter().filter_map(super::words::file).any(|file| is_prose(&file))
    {
        return Want::Doc;
    }
    if has(&["test", "tests", "spec"]) {
        return if ["run", "rerun", "fix"].contains(&verb) { Want::Run } else { Want::Test };
    }
    match verb {
        "find" | "trace" | "investigate" | "explain" | "look" | "figure" | "identify" | "review" | "profile"
        | "search" | "read" | "check" | "measure" | "summarise" | "summarize" | "tell" | "list" | "propose"
        | "describe" | "reproduce" | "verify" => Want::Find,
        "run" => Want::Run,
        _ => Want::Change,
    }
}

/// Every part of the user's own messages, with what the log shows for it.
pub fn asks(case: &Case, deeds: &[Deed]) -> Vec<Ask> {
    let Some(root) = case.root() else { return Vec::new() };
    let mut asks: Vec<Ask> = Vec::new();
    for message in &root.messages {
        let MessageBody::User { text, .. } = &message.body else { continue };
        let mut context = FxHashSet::default();
        for sentence in sentences(text, false).iter().take(40) {
            for part in parts(sentence) {
                if asks.iter().any(|known| known.text == part) {
                    continue;
                }
                asks.push(trace(case, deeds, &part, message, &root.info.id, &context));
                context.extend(content(&part));
            }
            context.extend(content(&sentence.text));
        }
    }
    asks
}

/// What a part is about: its words without the verb that says what to do.
fn content(text: &str) -> FxHashSet<String> {
    const VAGUE: &[&str] = &[
        "add", "write", "find", "fix", "update", "fast", "faster", "better", "cause", "test", "tests", "document",
        "make", "create", "remove", "change", "move", "keep", "docs", "problem", "issue", "bug", "correct", "sure",
        "check", "bring", "give", "without", "run", "fails", "passes",
    ];
    let mut bag = bag(text);
    bag.retain(|word| !VAGUE.contains(&word.as_str()));
    bag
}

fn trace(case: &Case, deeds: &[Deed], text: &str, message: &Message, session: &Id, context: &FxHashSet<String>) -> Ask {
    let words = sentences(text, false).into_iter().flat_map(|sentence| sentence.words).collect::<Vec<_>>();
    let want = want(text, &words);
    let subject = content(text);
    let after = message.time.created;
    let later = || deeds.iter().filter(move |deed| deed.start >= after && !deed.by_user);
    let score = |deed: &Deed| {
        let own = shared(&subject, &deed.words).len();
        // Edits by an agent whose task is about this count a little.
        let task = case.records.get(deed.record).filter(|record| record.info.parent.is_some());
        let task = task.map_or(0, |record| shared(&subject, &bag(record.title())).len());
        own * 2 + task
    };
    let ask = |trace: Trace, why: String, found: Vec<&Deed>| Ask {
        text: text.to_owned(),
        session: session.clone(),
        at: message.time.created,
        trace,
        why,
        evidence: found.into_iter().map(|deed| evidence(case, deed, 0)).collect(),
    };
    // The best matching steps, then in the order they happened.
    let best = |fits: &dyn Fn(&Deed) -> bool, floor: usize| {
        let mut found: Vec<(usize, &Deed)> = later()
            .filter(|deed| fits(deed))
            .map(|deed| (score(deed), deed))
            .filter(|(score, _)| *score >= floor)
            .collect();
        found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        let mut seen = FxHashSet::default();
        found.retain(|(_, deed)| seen.insert(deed.what.clone()));
        found.truncate(3);
        found.sort_by(|a, b| a.1.end.total_cmp(&b.1.end));
        found.into_iter().map(|(_, deed)| deed).collect::<Vec<_>>()
    };
    let edits = |fits: fn(&str) -> bool| {
        move |deed: &Deed| deed.is_edit() && deed.touches.iter().any(|touch| fits(&touch.path))
    };
    let looks = |deed: &Deed| matches!(deed.kind, ToolKind::Read | ToolKind::Search | ToolKind::Web | ToolKind::Shell);
    let vague = subject.is_empty();
    let floor = usize::from(!vague);
    let found = match want {
        Want::Limit => {
            let files: FxHashSet<&str> = later()
                .filter(|deed| deed.is_edit())
                .flat_map(|deed| deed.touches.iter().map(|touch| touch.path.as_str()))
                .collect();
            let changed = match files.len() {
                0 => "No file was changed after it.".to_owned(),
                1 => "One file was changed after it.".to_owned(),
                count => format!("{count} files were changed after it."),
            };
            let found = if vague { Vec::new() } else { best(&|deed| deed.is_edit(), 2) };
            return ask(Trace::Judge, format!("The log cannot show whether this holds. {changed}"), found);
        }
        Want::Test => best(&edits(is_test), 0),
        Want::Doc => {
            let docs = best(&edits(is_prose), 0);
            // "Write down" can also be done in the answer, which is looked at below.
            let named = text.to_lowercase().contains("write down");
            if named && !vague { docs.into_iter().filter(|deed| score(deed) > 0).collect() } else { docs }
        }
        Want::Run => best(&|deed| deed.checks.contains(&Check::Tests) || deed.kind == ToolKind::Shell, 0),
        Want::Find => best(&looks, floor),
        Want::Change => best(&|deed| deed.is_edit() || (deed.kind == ToolKind::Shell && deed.checks.is_empty()), floor),
    };
    let found = if found.is_empty() && matches!(want, Want::Change | Want::Find) {
        // "Make it fast" says what "it" is in the sentence before.
        let near = |deed: &&Deed| {
            let fits = if want == Want::Find { looks(deed) } else { deed.is_edit() };
            fits && !shared(context, &deed.words).is_empty()
        };
        let refers =
            vague || words.iter().any(|word| ["it", "them", "this", "that", "cause"].contains(&word.text.as_str()));
        if refers { later().filter(near).take(3).collect() } else { Vec::new() }
    } else {
        found
    };
    if !found.is_empty() {
        let last = later().rfind(|deed| deed.checks.contains(&Check::Tests));
        if let Some(run) = last.filter(|run| run.ran == Ran::Failed)
            && subject.len() >= 2
            && run.lines(6).iter().any(|line| shared(&subject, &bag(line)).len() * 3 >= subject.len().max(4) * 2)
        {
            let mut found = found;
            found.retain(|deed| !std::ptr::eq(*deed, run));
            found.push(run);
            let mut ask = ask(Trace::Failing, "Worked on, but the last check that speaks of it failed.".into(), found);
            if let Some(last) = ask.evidence.last_mut() {
                last.lines = run.lines(3);
            }
            return ask;
        }
        // A test proves the fix only when it was seen to fail first.
        let proof = ["fails without", "fail without", "fails before", "fail before", "failing test"];
        if want == Want::Test && proof.iter().any(|words| text.to_lowercase().contains(words)) {
            let written = found.iter().map(|deed| deed.end).fold(f64::INFINITY, f64::min);
            let mut runs = later().filter(|deed| deed.start >= written && deed.checks.contains(&Check::Tests));
            let why = "A test was written, but the log never shows it failing.";
            match runs.find(|run| run.ran == Ran::Failed) {
                None => return ask(Trace::Partly, why.into(), found),
                Some(run) => {
                    let found = found.into_iter().chain([run]).collect();
                    return ask(Trace::Found, "A test was written, and it was seen failing.".into(), found);
                }
            }
        }
        let why = match want {
            Want::Find => "These steps look into it.",
            Want::Test => "Test files were changed after it.",
            Want::Doc => "Written after it.",
            Want::Run => "Run after it.",
            _ => "These steps seem to work on it.",
        };
        return ask(Trace::Found, why.into(), found);
    }
    if let Some((record, said, line)) = answer(case, after, &subject) {
        let entry = &case.records[record];
        let mut ask =
            ask(Trace::Mentioned, "An answer speaks of it. No step in the log seems to do it.".into(), Vec::new());
        ask.evidence.push(Evidence {
            session: entry.info.id.clone(),
            agent: entry.agent().to_owned(),
            at: said.time.completed.unwrap_or(said.time.created),
            kind: ToolKind::Other,
            what: line,
            lines: Vec::new(),
            failed: false,
        });
        return ask;
    }
    let passed_on = best(&|deed| deed.kind == ToolKind::Agent, 2);
    if !vague && !passed_on.is_empty() {
        return ask(Trace::Mentioned, "Passed on to an agent. No step in the log seems to do it.".into(), passed_on);
    }
    let nothing = later().next().is_none();
    let why = if nothing { "No finished step follows it in the log." } else { "Nothing in the log points to it." };
    ask(Trace::Missing, why.into(), Vec::new())
}

/// The first answer sentence that shares most words with the ask.
fn answer<'a>(case: &'a Case, after: Millis, subject: &FxHashSet<String>) -> Option<(usize, &'a Message, String)> {
    if subject.is_empty() {
        return None;
    }
    case.records.iter().enumerate().find_map(|(ix, record)| {
        record.assistants().filter(|(message, _)| message.time.created >= after).find_map(|(message, assistant)| {
            let said = assistant.content.iter().filter_map(|part| match part {
                Part::Text { text } => Some(text),
                _ => None,
            });
            said.flat_map(|text| sentences(text, message.time.completed.is_none())).find_map(|sentence| {
                let found = shared(subject, &bag(&sentence.text)).len();
                let enough = found >= 3 || found * 5 >= subject.len() * 3;
                enough.then(|| (ix, message, super::log::cut(&sentence.text, 200)))
            })
        })
    })
}
