//! Standing lines: short sentences the user adds to many prompts, kept as switches.

use std::ops::Range;

/// Opens the block at the end of a draft. It reads as part of the prompt.
pub const HEADER: &str = "How to work:";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum When {
    Before,
    #[default]
    While,
    After,
}

impl When {
    pub const ALL: [Self; 3] = [Self::Before, Self::While, Self::After];

    pub fn title(self) -> &'static str {
        match self {
            Self::Before => "Before it starts",
            Self::While => "While it works",
            Self::After => "Before it finishes",
        }
    }
}

/// Whose file a line or a set is in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Scope {
    /// The user's own, for every project.
    #[default]
    Shared,
    /// The open project's.
    Project,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub when: When,
    pub scope: Scope,
}

/// Lines that are switched on together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Set {
    pub name: String,
    pub lines: Vec<String>,
    pub scope: Scope,
}

/// Every line and set there is, from both files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Book {
    pub lines: Vec<Line>,
    pub sets: Vec<Set>,
}

const STARTERS: &[(When, &str)] = &[
    (When::Before, "Plan first and wait for my yes."),
    (When::Before, "Read the code around the change before you edit."),
    (When::Before, "Ask me when something is unclear."),
    (When::Before, "Do not ask me anything. Decide yourself and tell me what you chose."),
    (When::While, "Keep the change small."),
    (When::While, "Ask before adding a package."),
    (When::While, "Leave code alone that has nothing to do with this."),
    (When::While, "Follow the style of the code around it."),
    (When::While, "Do not commit."),
    (When::While, "Commit each step on its own."),
    (When::After, "Run the tests before you finish."),
    (When::After, "Add a test for what you change."),
    (When::After, "Tell me in a short list what you changed."),
    (When::After, "Say what you did not check."),
];

const STARTER_SETS: &[(&str, &[&str])] = &[
    (
        "Careful",
        &[
            "Plan first and wait for my yes.",
            "Read the code around the change before you edit.",
            "Ask before adding a package.",
            "Do not commit.",
            "Run the tests before you finish.",
            "Say what you did not check.",
        ],
    ),
    (
        "Quick fix",
        &[
            "Do not ask me anything. Decide yourself and tell me what you chose.",
            "Keep the change small.",
            "Leave code alone that has nothing to do with this.",
            "Tell me in a short list what you changed.",
        ],
    ),
];

impl Book {
    /// What there is before the user has a file of their own.
    pub fn starter() -> Self {
        let scope = Scope::Shared;
        Self {
            lines: STARTERS.iter().map(|&(when, text)| Line { text: text.into(), when, scope }).collect(),
            sets: STARTER_SETS
                .iter()
                .map(|(name, lines)| Set {
                    name: (*name).into(),
                    lines: lines.iter().map(|line| (*line).into()).collect(),
                    scope,
                })
                .collect(),
        }
    }

    /// Both files as one. A missing shared file means the starters; the project's file may just not exist.
    pub fn open(shared: Option<&str>, project: Option<&str>) -> Self {
        let mut book = shared.map_or_else(Self::starter, |file| Self::parse(file, Scope::Shared));
        if let Some(project) = project {
            let project = Self::parse(project, Scope::Project);
            for line in project.lines {
                if book.find(&line.text).is_none() {
                    book.lines.push(line);
                }
            }
            for set in project.sets {
                book.sets.retain(|known| known.name != set.name);
                book.sets.push(set);
            }
        }
        book
    }

    fn parse(file: &str, scope: Scope) -> Self {
        let mut book = Self::default();
        let mut when = When::default();
        let mut in_sets = false;
        for raw in file.lines() {
            let raw = raw.trim();
            if let Some(title) = raw.strip_prefix("## ") {
                let title = tidy(title);
                if in_sets {
                    book.sets.push(Set { name: title, lines: Vec::new(), scope });
                } else {
                    when = When::ALL.into_iter().find(|when| when.title() == title).unwrap_or_default();
                }
            } else if let Some(title) = raw.strip_prefix("# ") {
                in_sets = title.trim() == "Sets";
            } else if let Some(text) = raw.strip_prefix("- ").map(tidy).filter(|text| !text.is_empty()) {
                if !in_sets && book.find(&text).is_none() {
                    book.lines.push(Line { text, when, scope });
                } else if let Some(set) = book.sets.last_mut().filter(|_| in_sets) {
                    set.lines.push(text);
                }
            }
        }
        book
    }

    /// One of the two files. The project's is empty, and so not kept, when it holds nothing.
    pub fn to_file(&self, scope: Scope) -> String {
        let lines: Vec<_> = self.lines.iter().filter(|line| line.scope == scope).collect();
        let sets: Vec<_> = self.sets.iter().filter(|set| set.scope == scope).collect();
        if scope == Scope::Project && lines.is_empty() && sets.is_empty() {
            return String::new();
        }
        let mut out = String::from("# Standing lines\n");
        for when in When::ALL {
            let texts: Vec<_> = lines.iter().filter(|line| line.when == when).map(|line| line.text.as_str()).collect();
            section(&mut out, when.title(), &texts);
        }
        if !sets.is_empty() {
            out.push_str("\n# Sets\n");
        }
        for set in sets {
            let texts: Vec<_> = set.lines.iter().map(String::as_str).collect();
            section(&mut out, &set.name, &texts);
        }
        out
    }

    pub fn find(&self, text: &str) -> Option<usize> {
        self.lines.iter().position(|line| line.text == text)
    }

    /// The lines in the order they go in a prompt.
    pub fn ordered(&self) -> Vec<&str> {
        When::ALL
            .into_iter()
            .flat_map(|when| self.lines.iter().filter(move |line| line.when == when))
            .map(|line| line.text.as_str())
            .collect()
    }

    /// Adds a line, or says why not.
    pub fn add(&mut self, text: &str, when: When, scope: Scope) -> Result<String, &'static str> {
        let text = tidy(text);
        if text.is_empty() {
            return Err("Write the line first.");
        }
        if self.find(&text).is_some() {
            return Err("That line is already in the list.");
        }
        self.lines.push(Line { text: text.clone(), when, scope });
        Ok(text)
    }

    /// Changes a line, in the sets that hold it too.
    pub fn edit(&mut self, old: &str, text: &str, when: When, scope: Scope) -> Result<String, &'static str> {
        let text = tidy(text);
        if text.is_empty() {
            return Err("Write the line first, or delete it.");
        }
        if text != old && self.find(&text).is_some() {
            return Err("That line is already in the list.");
        }
        let Some(at) = self.find(old) else { return Err("That line is no longer in the list.") };
        self.lines[at] = Line { text: text.clone(), when, scope };
        for line in self.sets.iter_mut().flat_map(|set| &mut set.lines).filter(|line| *line == old) {
            line.clone_from(&text);
        }
        Ok(text)
    }

    pub fn remove(&mut self, text: &str) {
        self.lines.retain(|line| line.text != text);
        for set in &mut self.sets {
            set.lines.retain(|line| line != text);
        }
    }

    /// Moves a line past its neighbour in the same group.
    pub fn shift(&mut self, text: &str, down: bool) {
        let Some(at) = self.find(text) else { return };
        let when = self.lines[at].when;
        let other = if down {
            (at + 1..self.lines.len()).find(|&ix| self.lines[ix].when == when)
        } else {
            (0..at).rev().find(|&ix| self.lines[ix].when == when)
        };
        if let Some(other) = other {
            self.lines.swap(at, other);
        }
    }

    /// Keeps these lines under a name. A set with a line of the project belongs to the project.
    pub fn save_set(&mut self, name: &str, lines: &[String]) -> Result<Scope, &'static str> {
        let name = tidy(name);
        if name.is_empty() {
            return Err("Give the set a name first.");
        }
        if lines.is_empty() {
            return Err("Switch on at least one line first.");
        }
        let project = lines.iter().any(|text| self.find(text).is_some_and(|at| self.lines[at].scope == Scope::Project));
        let scope = if project { Scope::Project } else { Scope::Shared };
        let set = Set { name, lines: lines.to_vec(), scope };
        match self.sets.iter_mut().find(|known| known.name == set.name) {
            Some(known) => *known = set,
            None => self.sets.push(set),
        }
        Ok(scope)
    }

    /// The lines of a set that still exist, in the order they go in a prompt.
    pub fn of_set(&self, set: &Set) -> Vec<String> {
        self.ordered().into_iter().filter(|line| set.lines.iter().any(|text| text == line)).map(Into::into).collect()
    }

    /// Which lines the block of this draft holds.
    pub fn on(&self, draft: &str) -> Vec<String> {
        let known = self.ordered();
        let block = locate(draft, &known);
        known
            .into_iter()
            .filter(|line| block.as_ref().is_some_and(|block| block.known.iter().any(|text| text == line)))
            .map(Into::into)
            .collect()
    }

    /// The draft with exactly these lines in its block. Words outside the block stay as they are.
    pub fn put(&self, draft: &str, on: &[String]) -> String {
        let known = self.ordered();
        let block = locate(draft, &known);
        let wanted: Vec<&str> = known.iter().copied().filter(|line| on.iter().any(|text| text == line)).collect();
        let own = block.as_ref().map(|block| block.own.clone()).unwrap_or_default();
        let mut fresh = String::new();
        if !wanted.is_empty() || !own.is_empty() {
            fresh.push_str(HEADER);
        }
        for text in wanted {
            fresh.push_str("\n- ");
            fresh.push_str(text);
        }
        for line in own {
            fresh.push('\n');
            fresh.push_str(&line);
        }
        let Some(block) = block else { return super::joined(draft, &fresh) };
        let (before, after) = (&draft[..block.range.start], &draft[block.range.end..]);
        if !fresh.is_empty() {
            return format!("{before}{fresh}{after}");
        }
        let before = before.trim_end_matches(['\n', '\r']);
        let after = after.trim_start_matches(['\n', '\r']);
        if before.is_empty() || after.is_empty() { format!("{before}{after}") } else { format!("{before}\n\n{after}") }
    }

    /// Swaps the text of one line inside the block, after it was edited.
    pub fn renamed(&self, draft: &str, old: &str, new: &str) -> String {
        let mut known = self.ordered();
        known.push(old);
        let Some(block) = locate(draft, &known) else { return draft.into() };
        let bullet = format!("- {old}");
        let fresh: Vec<String> = draft[block.range.clone()]
            .split('\n')
            .map(|line| if line.trim_end() == bullet { format!("- {new}") } else { line.to_owned() })
            .collect();
        format!("{}{}{}", &draft[..block.range.start], fresh.join("\n"), &draft[block.range.end..])
    }
}

fn section(out: &mut String, title: &str, texts: &[&str]) {
    if texts.is_empty() {
        return;
    }
    out.push_str(&format!("\n## {title}\n\n"));
    for text in texts {
        out.push_str(&format!("- {text}\n"));
    }
}

/// One line of plain text, whatever was typed or read.
fn tidy(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Block {
    range: Range<usize>,
    known: Vec<String>,
    /// Lines the user wrote into the list themselves.
    own: Vec<String>,
}

/// Finds the block by its first line and at least one line it knows. The last one counts.
fn locate(draft: &str, known: &[&str]) -> Option<Block> {
    let mut at = 0;
    let lines: Vec<(usize, &str)> = draft
        .split('\n')
        .map(|line| {
            let start = at;
            at += line.len() + 1;
            (start, line.trim_end())
        })
        .collect();
    lines.iter().enumerate().rev().filter(|(_, (_, line))| *line == HEADER).find_map(|(ix, (start, _))| {
        let list: Vec<_> = lines[ix + 1..].iter().take_while(|(_, line)| line.starts_with("- ")).collect();
        let (from, last) = *list.last()?;
        let (ours, own): (Vec<_>, Vec<_>) =
            list.iter().map(|(_, line)| *line).partition(|line| known.contains(&&line[2..]));
        (!ours.is_empty()).then(|| Block {
            range: *start..from + last.len(),
            known: ours.into_iter().map(|line| line[2..].to_owned()).collect(),
            own: own.into_iter().map(Into::into).collect(),
        })
    })
}

/// Pairs of lines that ask for opposite things.
pub fn conflicts(on: &[String]) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for (ix, a) in on.iter().enumerate() {
        for b in &on[ix + 1..] {
            if against(a, b) {
                pairs.push((a.clone(), b.clone()));
            }
        }
    }
    pairs
}

fn against(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    let pulls = |yes: fn(&str) -> bool, no: fn(&str) -> bool| (yes(&a) && no(&b)) || (yes(&b) && no(&a));
    pulls(asks, never_asks)
        || pulls(small, wide)
        || pulls(|text| text.contains("add comments"), |text| text.contains("no comments"))
        || refuses(&a, &b)
        || refuses(&b, &a)
}

/// "do not commit" against "commit each step": the same words with and without a no.
fn refuses(no: &str, yes: &str) -> bool {
    let Some(refused) = ["do not ", "never ", "skip "].into_iter().find_map(|head| no.strip_prefix(head)) else {
        return false;
    };
    let count = refused.split(' ').count().min(yes.split(' ').count()).min(2);
    let head = |text: &str| text.split(' ').take(count).collect::<Vec<_>>().join(" ");
    !refused.is_empty() && head(refused) == head(yes)
}

fn never_asks(text: &str) -> bool {
    ["do not ask", "never ask", "without asking", "no questions", "decide yourself", "do not wait"]
        .into_iter()
        .any(|part| text.contains(part))
}

fn asks(text: &str) -> bool {
    !never_asks(text)
        && (text.starts_with("ask ")
            || ["wait for my", "wait for me", "check with me", " ask me", "ask first"]
                .into_iter()
                .any(|part| text.contains(part)))
}

fn small(text: &str) -> bool {
    ["change small", "smallest change", "small change", "only what is needed"]
        .into_iter()
        .any(|part| text.contains(part))
}

fn wide(text: &str) -> bool {
    [
        "refactor freely",
        "rewrite freely",
        "clean up everything",
        "clean up what you see",
        "rewrite as much",
        "change as much",
    ]
    .into_iter()
    .any(|part| text.contains(part))
}

/// Lower case words with single spaces, without the small ones that do not change what is asked.
fn words(text: &str) -> String {
    let text = text.to_lowercase().replace('’', "'").replace("don't", "do not").replace("dont ", "do not ");
    text.split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|word| !word.is_empty() && !matches!(*word, "the" | "a" | "an" | "any" | "please"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The set last used in a project, from the file that remembers it for each.
pub fn last_used(file: &str, project: &str) -> Option<String> {
    let mut lines = file.lines();
    let project = tidy(project);
    lines.find(|line| line.strip_prefix("## ").is_some_and(|line| tidy(line) == project))?;
    lines.find(|line| !line.trim().is_empty()).filter(|line| !line.starts_with('#')).map(tidy)
}

/// The same file with another set for this project, or none.
pub fn remember(file: &str, project: &str, set: Option<&str>) -> String {
    let project = tidy(project);
    let mut out = String::new();
    for part in file.split("## ").skip(1) {
        let (name, set) = part.split_once('\n').unwrap_or((part, ""));
        if tidy(name) != project && !set.trim().is_empty() {
            out.push_str(&format!("## {}\n{}\n\n", tidy(name), tidy(set)));
        }
    }
    if let Some(set) = set {
        out.push_str(&format!("## {project}\n{}\n", tidy(set)));
    }
    out
}
