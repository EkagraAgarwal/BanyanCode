//! What to say next, read from what the agent did since the last prompt. Plain rules, no model.

mod commands;
mod read;
mod words;

use std::path::PathBuf;

use rustc_hash::FxHashSet;

use self::read::{Act, Did, Work};
use super::Folders;
use crate::model::Message;
use crate::store::RunState;

/// More than this reads like a list of chores.
pub const MOST: usize = 6;
/// From here on a change is worth a review of its own.
const MANY_FILES: usize = 6;
const MANY_EDITS: usize = 5;
const MANY_BARE: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Question,
    Stopped,
    Failure,
    Unchecked,
    Leftover,
    Untested,
    Review,
    Simpler,
    Running,
    Undocumented,
}

impl Kind {
    /// The most useful first.
    pub const ALL: [Self; 10] = [
        Self::Question,
        Self::Stopped,
        Self::Failure,
        Self::Unchecked,
        Self::Leftover,
        Self::Untested,
        Self::Review,
        Self::Simpler,
        Self::Running,
        Self::Undocumented,
    ];

    /// Kept in a file, so it must not change.
    pub fn id(self) -> &'static str {
        match self {
            Self::Question => "question",
            Self::Stopped => "stopped",
            Self::Failure => "failure",
            Self::Unchecked => "unchecked",
            Self::Leftover => "leftover",
            Self::Untested => "untested",
            Self::Review => "review",
            Self::Simpler => "simpler",
            Self::Running => "running",
            Self::Undocumented => "undocumented",
        }
    }

    /// Names the kind when it is hidden.
    pub fn name(self) -> &'static str {
        match self {
            Self::Question => "Questions it asked",
            Self::Stopped => "Work that was cut off",
            Self::Failure => "Failed commands",
            Self::Unchecked => "Changes nobody checked",
            Self::Leftover => "Things it left",
            Self::Untested => "Code without tests",
            Self::Review => "Large changes",
            Self::Simpler => "Files edited again and again",
            Self::Running => "Commands still running",
            Self::Undocumented => "Functions without a description",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: Kind,
    pub title: String,
    /// Why, with the evidence.
    pub why: String,
    /// The whole prompt.
    pub prompt: String,
    /// Meant for a new session, since this one is full.
    pub fresh: bool,
}

/// One session's messages. The first of a look is the shown one, the rest are its subagents.
#[derive(Clone, Copy, Debug)]
pub struct Told<'a> {
    pub title: &'a str,
    pub messages: &'a [Message],
}

pub fn hidden_path(folders: &Folders) -> PathBuf {
    folders.project.join("next-prompts-hidden.txt")
}

/// The kinds a project does not want, one id a line. Lines nobody knows are ignored.
pub fn hidden(file: &str) -> FxHashSet<Kind> {
    Kind::ALL.into_iter().filter(|kind| file.lines().any(|line| line.trim() == kind.id())).collect()
}

pub fn hidden_file(hidden: &FxHashSet<Kind>) -> String {
    Kind::ALL.into_iter().filter(|kind| hidden.contains(kind)).map(|kind| format!("{}\n", kind.id())).collect()
}

/// What to say next, the most useful first. Nothing while the agent still works.
pub fn suggest(told: &[Told], directory: &str, run: RunState) -> Vec<Suggestion> {
    if run.is_live() {
        return Vec::new();
    }
    let Some(work) = Work::read(told, directory, run) else { return Vec::new() };
    let cut = stopped(&work);
    let failure = failure(&work);
    let finished = cut.is_none();
    let checked_failure = failure.as_ref().is_some_and(|(_, check)| *check);
    let mut found = vec![question(&work), cut, failure.map(|(suggestion, _)| suggestion)];
    // Work that was cut off gets there by itself once it goes on.
    if finished {
        found.push(if checked_failure { None } else { unchecked(&work) });
    }
    found.push(leftover(&work));
    if finished {
        found.extend([untested(&work), review(&work), simpler(&work)]);
    }
    found.push(running(&work));
    if finished {
        found.push(undocumented(&work));
    }
    found.into_iter().flatten().collect()
}

fn question(work: &Work) -> Option<Suggestion> {
    let asked = words::questions(&work.said);
    let first = asked.first()?;
    let title = if asked.len() == 1 { "Answer its question" } else { "Answer its questions" };
    let why = match asked.len() {
        1 => format!("It ended with: \"{}\"", words::short(first, 160)),
        count => format!("It ended with {count} questions. The first: \"{}\"", words::short(first, 140)),
    };
    let prompt = asked.iter().map(|asked| format!("On \"{asked}\": ")).collect::<Vec<_>>().join("\n\n");
    Some(Suggestion { kind: Kind::Question, title: title.into(), why, prompt, fresh: false })
}

fn stopped(work: &Work) -> Option<Suggestion> {
    let end = work.end.as_ref()?;
    let long = matches!(end, read::End::Full(_));
    let (title, why) = match end {
        read::End::Stopped => ("Carry on where it stopped", "You stopped it before it was done.".to_owned()),
        read::End::Failed(error) => {
            ("Try again from here", format!("It stopped with an error: \"{}\"", words::short(error, 160)))
        }
        read::End::Full(error) => (
            "Carry on in a new session",
            format!("The conversation got too long for the model: \"{}\"", words::short(error, 140)),
        ),
        read::End::Cut => {
            ("Let it finish its answer", "Its last answer hit the length limit and breaks off.".to_owned())
        }
    };
    let mut prompt = match end {
        read::End::Full(_) => {
            "Carry on with work that another session began. That conversation got too long.".to_owned()
        }
        read::End::Cut => {
            "Your last answer was cut off. Go on exactly where it ended, without repeating it.".to_owned()
        }
        _ => "You were cut off before the end. Carry on from where you were.".to_owned(),
    };
    if matches!(end, read::End::Cut) {
        return Some(Suggestion { kind: Kind::Stopped, title: title.into(), why, prompt, fresh: false });
    }
    if !work.asked.is_empty() {
        prompt.push_str(&format!("\n\nThe task:\n\n{}", words::quoted(&words::short(&work.asked, 1_200))));
    }
    let files = work.files();
    if !files.is_empty() {
        prompt.push_str(&format!("\n\nFiles changed so far:\n\n{}", listed(&files)));
    }
    if let Some(command) = work.commands().last() {
        let result = if command.failed { "it failed" } else { "it went through" };
        prompt.push_str(&format!("\n\nThe last command was `{}`, and {result}.", words::one_line(&command.what, 200)));
    }
    prompt.push_str(if files.is_empty() {
        "\n\nNo file was changed yet."
    } else if long {
        "\n\nRead those files first. Then say in two sentences what is still missing, and finish it."
    } else {
        "\n\nLook at the files as they are now, since a change may be half done. Then finish what is missing."
    });
    Some(Suggestion { kind: Kind::Stopped, title: title.into(), why, prompt, fresh: long })
}

/// The last command that failed and did not go through later, and whether it was a test or a check.
fn failure(work: &Work) -> Option<(Suggestion, bool)> {
    let commands: Vec<&Act> = work.commands().collect();
    let open: Vec<&Act> = commands
        .iter()
        .enumerate()
        .filter(|(ix, act)| {
            act.failed
                && !commands::only_looks(&act.what)
                && !commands[ix + 1..].iter().any(|later| !later.failed && commands::same_job(&act.what, &later.what))
        })
        .map(|(_, act)| *act)
        .collect();
    let act = open.iter().rev().find(|act| act.check).or(open.last()).copied()?;
    let lines = words::telling(&act.output, &act.what);
    let command = words::one_line(&act.what, 300);
    let by = act.by.as_ref().map(|by| format!(" in \"{}\"", words::short(by, 50))).unwrap_or_default();
    let why = match lines.first() {
        Some(line) => format!("`{}` failed{by}: {}", words::short(&command, 70), words::short(line, 120)),
        None => format!("`{}` failed{by}, and it was not run again.", words::short(&command, 70)),
    };
    let mut prompt = format!("This still fails:\n\n```\n{command}\n```");
    if !lines.is_empty() {
        prompt.push_str(&format!("\n\nIt printed:\n\n```\n{}\n```", lines.join("\n")));
    }
    prompt.push_str(if act.check {
        "\n\nFind the cause and fix it there. Do not weaken or skip the check. Then run the same command again and show me that it passes."
    } else {
        "\n\nFind out why, fix the cause, and run the same command again. If it is no longer needed, say so in one sentence."
    });
    let title = if act.check { "Fix this failure" } else { "Sort out this command" };
    Some((Suggestion { kind: Kind::Failure, title: title.into(), why, prompt, fresh: false }, act.check))
}

fn unchecked(work: &Work) -> Option<Suggestion> {
    let last = work.edits().filter(|act| read::is_code(&act.what)).last()?;
    let before = work.acts.iter().rfind(|act| act.check);
    if before.is_some_and(|check| check.at >= last.at) {
        return None;
    }
    let after = before.map_or(0., |check| check.at);
    let mut files: Vec<&str> = Vec::new();
    for act in work.edits().filter(|act| act.at > after && read::is_code(&act.what)) {
        if !files.contains(&act.what.as_str()) {
            files.push(&act.what);
        }
    }
    let names = words::and(&files, 3);
    let (why, how) = match before {
        Some(check) => {
            let command = words::one_line(&check.what, 200);
            (
                format!("{names} changed after the last check, `{}`.", words::short(&command, 60)),
                format!("Run `{command}` again"),
            )
        }
        None => (
            format!("{names} changed, and no test or check ran."),
            "Run the project's tests, type check and lint for what you touched".to_owned(),
        ),
    };
    let prompt = format!(
        "You changed these files and nothing was checked since:\n\n{}\n\n{how}. Fix what comes up, and run it once more until it is clean. Then show me the last result.",
        bullets(&files)
    );
    Some(Suggestion { kind: Kind::Unchecked, title: "Check the last changes".into(), why, prompt, fresh: false })
}

fn leftover(work: &Work) -> Option<Suggestion> {
    let said = words::left_open(&work.said);
    let marks = read::marks(work);
    let why = match (said.first(), marks.first()) {
        (Some(first), _) => format!("It said: \"{}\"", words::short(first, 160)),
        (None, Some((file, line))) => format!("It wrote this into {file}: \"{}\"", words::short(line, 120)),
        (None, None) => return None,
    };
    let mut left: Vec<String> = said.iter().map(|said| words::quoted(said)).collect();
    left.extend(marks.iter().map(|(file, line)| format!("> {file}: {}", words::short(line, 160))));
    let (these, them) = if left.len() == 1 { ("this", "it") } else { ("these", "one of them") };
    let prompt = format!(
        "You left {these} open:\n\n{}\n\nDo it now, and check that it works. If {them} should stay as it is, say why in one sentence.",
        left.join("\n>\n")
    );
    Some(Suggestion { kind: Kind::Leftover, title: "Finish what it left".into(), why, prompt, fresh: false })
}

fn untested(work: &Work) -> Option<Suggestion> {
    let files = work.files();
    if files.iter().any(|did| read::is_test(&did.path)) {
        return None;
    }
    let code: Vec<&Did> = files.into_iter().filter(|did| read::is_code(&did.path) && !did.deleted).collect();
    // A line or two is seldom worth a test, and sizes that nobody reported count as large.
    let added: Option<u64> = code.iter().map(|did| did.added).sum();
    if code.is_empty() || added.is_some_and(|added| added < 5) {
        return None;
    }
    let names: Vec<&str> = code.iter().map(|did| did.path.as_str()).collect();
    let prompt = format!(
        "You changed this code but no test:\n\n{}\n\nAdd tests for the new behaviour next to the ones the project has, in their style: the normal case, the edges, and what must be refused. Make sure each test fails without your change. Then run them.",
        bullets(&names)
    );
    let why = format!("{} changed, and no test file did.", words::and(&names, 3));
    Some(Suggestion { kind: Kind::Untested, title: "Ask for tests".into(), why, prompt, fresh: false })
}

fn review(work: &Work) -> Option<Suggestion> {
    let files = work.files();
    if files.len() < MANY_FILES {
        return None;
    }
    let added: u64 = files.iter().filter_map(|did| did.added).sum();
    let size =
        if added > 0 { format!(", with about {} new lines", super::grouped(added as usize)) } else { String::new() };
    let prompt = format!(
        "Review your changes before I read them:\n\n{}\n\nGo through the diff of each file as if someone else wrote it. Look for mistakes, cases that are not handled, leftovers from things you tried, and changes the task did not need. Fix what you find. Then give me one line for each file: what changed and why, and mark the ones I should read closely.",
        listed(&files)
    );
    let why = format!("{} files changed{size}.", files.len());
    Some(Suggestion { kind: Kind::Review, title: "Have it review its work".into(), why, prompt, fresh: false })
}

fn simpler(work: &Work) -> Option<Suggestion> {
    let (file, times) = work
        .files()
        .into_iter()
        .filter(|did| read::is_code(&did.path))
        .map(|did| (did.path.as_str(), did.times))
        .max_by_key(|(_, times)| *times)
        .filter(|(_, times)| *times >= MANY_EDITS)?;
    let prompt = format!(
        "You edited {file} {times} times. Step back and read the whole file as it is now.\n\nWrite down in a few sentences what it has to do. Then say whether there is a simpler way to do it: fewer cases, fewer flags, less state. If there is, rewrite it that way without changing what it does, and run the checks again. If it is already as simple as it can be, leave it and say why."
    );
    Some(Suggestion {
        kind: Kind::Simpler,
        title: "Ask for a simpler way".into(),
        why: format!("{file} was edited {times} times, which often means it was patched rather than thought through."),
        prompt,
        fresh: false,
    })
}

fn running(work: &Work) -> Option<Suggestion> {
    let commands: Vec<String> = work.running().map(|act| words::one_line(&act.what, 200)).collect();
    let first = commands.first()?;
    let why = match commands.len() {
        1 => format!("`{}` was started in the background and did not end.", words::short(first, 90)),
        count => format!(
            "{count} commands were started in the background and did not end, such as `{}`.",
            words::short(first, 70)
        ),
    };
    let names: Vec<String> = commands.iter().map(|command| format!("`{command}`")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let prompt = format!(
        "You started this in the background and it may still run:\n\n{}\n\nStop what is no longer needed. For what has to stay, tell me what it is for, where it listens and how I stop it.",
        bullets(&names)
    );
    Some(Suggestion { kind: Kind::Running, title: "Tidy up what still runs".into(), why, prompt, fresh: false })
}

fn undocumented(work: &Work) -> Option<Suggestion> {
    let bare = read::bare_functions(work);
    if bare.len() < MANY_BARE {
        return None;
    }
    let names: Vec<String> = bare.iter().map(|(name, file)| format!("`{name}` in {file}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let first: Vec<&str> = bare.iter().map(|(name, _)| name.as_str()).collect();
    let prompt = format!(
        "These new public functions have no description:\n\n{}\n\nAdd one short sentence to each, in the style the project uses: what it does for the caller, and what it returns or refuses when that is not obvious. Do not repeat the name in other words, and do not add comments inside the functions.",
        bullets(&names)
    );
    Some(Suggestion {
        kind: Kind::Undocumented,
        title: "Describe the new functions".into(),
        why: format!("{} new public functions have no description: {}.", bare.len(), words::and(&first, 3)),
        prompt,
        fresh: false,
    })
}

fn bullets(items: &[&str]) -> String {
    const SHOWN: usize = 40;
    let mut lines: Vec<String> = items.iter().take(SHOWN).map(|item| format!("- {item}")).collect();
    if items.len() > SHOWN {
        lines.push(format!("- and {} more", items.len() - SHOWN));
    }
    lines.join("\n")
}

fn listed(files: &[&Did]) -> String {
    let lines: Vec<String> = files
        .iter()
        .map(|did| match (did.deleted, did.added, did.removed) {
            (true, ..) => format!("{} (deleted)", did.path),
            (_, Some(added), Some(removed)) => format!("{} (+{added} -{removed})", did.path),
            _ => did.path.clone(),
        })
        .collect();
    bullets(&lines.iter().map(String::as_str).collect::<Vec<_>>())
}
