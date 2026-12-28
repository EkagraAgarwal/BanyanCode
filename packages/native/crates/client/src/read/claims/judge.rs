//! Holds one claim against the diff, the runs and the files on disk.

use std::cell::RefCell;
use std::collections::HashMap;

use super::log::{Log, Outcome, Run, limited_to};
use super::parse::{Check, Claim, Kind, Name, NameKind};
use super::{Evidence, Verdict};
use crate::change::{ChangeLine, FileChange, FileStatus, LineKind};
use crate::git::Git;
use crate::model::Millis;

/// Evidence kept per claim.
const KEEP: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    pub line: u32,
    pub text: String,
}

/// The files as they are now. Searches are kept, because agents repeat themselves.
#[derive(Default)]
pub struct Disk {
    git: Option<Git>,
    files: Vec<String>,
    found: RefCell<HashMap<String, Option<Vec<Hit>>>>,
}

impl Disk {
    pub fn open(git: Option<Git>) -> Disk {
        let files = git.as_ref().and_then(|git| git.files().ok()).unwrap_or_default();
        Disk { git, files, found: RefCell::default() }
    }

    fn file(&self, path: &str) -> Option<&str> {
        self.files.iter().map(String::as_str).find(|file| same_file(file, path))
    }

    /// Lines with this text as a whole word, or nothing when the disk cannot be read.
    fn lines(&self, text: &str) -> Option<Vec<Hit>> {
        if let Some(known) = self.found.borrow().get(text) {
            return known.clone();
        }
        let found = self.search(text);
        self.found.borrow_mut().insert(text.to_owned(), found.clone());
        found
    }

    fn search(&self, text: &str) -> Option<Vec<Hit>> {
        let args = ["grep", "--untracked", "-n", "-I", "-w", "-F", "--no-color", "-e", text, "--", ".", ":!*.lock"];
        let output = match self.git.as_ref()?.read(&args) {
            Ok(output) => output,
            // Finding nothing is an exit code of 1 with nothing said.
            Err(error) if error.starts_with("git failed without") => String::new(),
            Err(_) => return None,
        };
        Some(output.lines().filter_map(hit).collect())
    }
}

fn hit(line: &str) -> Option<Hit> {
    let (path, rest) = line.split_once(':')?;
    let (number, text) = rest.split_once(':')?;
    Some(Hit { path: path.to_owned(), line: number.parse().ok()?, text: snippet(text) })
}

fn snippet(text: &str) -> String {
    text.trim().chars().take(120).collect()
}

/// Whether a mention, which may leave out folders, names this path.
pub fn same_file(path: &str, mention: &str) -> bool {
    path == mention || path.strip_suffix(mention).is_some_and(|head| head.ends_with('/'))
}

pub fn has_word(line: &str, word: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    line.match_indices(word).any(|(at, _)| {
        !line[..at].chars().next_back().is_some_and(part) && !line[at + word.len()..].chars().next().is_some_and(part)
    })
}

/// `sign-in-sheet.tsx` as "sign in sheet", when it has at least two words.
pub fn spoken(path: &str) -> Option<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.split('.').next().unwrap_or(name);
    let mut out = String::new();
    for c in stem.chars() {
        if matches!(c, '-' | '_') || (c.is_uppercase() && out.chars().next_back().is_some_and(char::is_lowercase)) {
            out.push(' ');
        }
        if !matches!(c, '-' | '_') {
            out.extend(c.to_lowercase());
        }
    }
    let out = out.trim().to_owned();
    out.contains(' ').then_some(out)
}

pub fn is_test(path: &str) -> bool {
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    let stem = name.split('.').next().unwrap_or(name);
    parts.iter().any(|part| matches!(*part, "test" | "tests" | "__tests__" | "spec" | "specs" | "e2e"))
        || name.contains(".test.")
        || name.contains(".spec.")
        || stem.ends_with("_test")
        || stem.starts_with("test_")
        || stem.ends_with("Test")
}

/// Changing one of these cannot break a test.
fn is_prose(path: &str) -> bool {
    [".md", ".mdx", ".txt", ".rst"].iter().any(|end| path.ends_with(end))
}

fn starts_test(line: &str) -> bool {
    const STARTS: [&str; 13] = [
        "test(",
        "it(",
        "test.each",
        "it.each",
        "test.only",
        "it.only",
        "describe(",
        "def test",
        "async def test",
        "func Test",
        "#[test]",
        "#[tokio::test",
        "@Test",
    ];
    STARTS.iter().any(|start| line.trim_start().starts_with(start))
}

pub struct Judged {
    pub verdict: Verdict,
    pub label: &'static str,
    pub detail: String,
    pub evidence: Vec<Evidence>,
}

impl Judged {
    fn new(verdict: Verdict, label: &'static str, detail: impl Into<String>) -> Self {
        Self { verdict, label, detail: detail.into(), evidence: Vec::new() }
    }

    fn with(mut self, evidence: Vec<Evidence>) -> Self {
        self.evidence = evidence;
        self.evidence.truncate(KEEP);
        self
    }
}

enum Seen {
    Yes(Vec<Evidence>, Option<String>),
    No(String, Vec<Evidence>),
    /// Its absence would prove nothing.
    Open(String),
}

pub struct Facts<'a> {
    pub changes: &'a [FileChange],
    pub disk: &'a Disk,
    pub log: &'a Log,
}

const SHOWN: &str = "The diff shows it";
const ABSENT: &str = "Not in the diff";
const UNKNOWN: &str = "Cannot be checked here";

impl<'a> Facts<'a> {
    /// Nothing comes back when the sentence turns out to name nothing that can be looked up.
    pub fn judge(&self, claim: &Claim, by: usize, at: Millis) -> Option<Judged> {
        match claim.kind {
            Kind::Passes(check) => Some(self.passes(claim, check, by, at)),
            Kind::Ran(check) => Some(self.ran(claim, check, at)),
            Kind::NoOther | Kind::NoneLeft => Some(self.others(claim)),
            Kind::Untouched => self.untouched(claim),
            Kind::AddTest => Some(self.added_test(claim)),
            Kind::EditTests => Some(self.edited_tests()),
            Kind::Rename => Some(self.renamed(claim)),
            Kind::Create | Kind::Change | Kind::Remove | Kind::Fix | Kind::Now => self.changed(claim),
        }
    }

    fn change(&self, mention: &str) -> Option<&'a FileChange> {
        let mention = mention.replace('\\', "/");
        let mention = mention.strip_prefix("./").unwrap_or(&mention);
        let old = |file: &&FileChange| file.old_path.as_deref().is_some_and(|old| same_file(old, mention));
        self.changes
            .iter()
            .find(|file| file.path == mention)
            .or_else(|| self.changes.iter().find(|file| same_file(&file.path, mention)))
            .or_else(|| self.changes.iter().find(old))
            // An absolute path ends with the relative one.
            .or_else(|| self.changes.iter().find(|file| same_file(mention, &file.path)))
    }

    /// Files whose name is spoken in these words: "the sign-in sheet".
    fn spoken_file(&self, words: &[String]) -> Option<String> {
        let said = format!(" {} ", words.join(" ").replace(['-', '_'], " "));
        let fits = |path: &str| spoken(path).is_some_and(|name| said.contains(&format!(" {name} ")));
        let changed = self.changes.iter().map(|file| file.path.as_str());
        let edited = self.log.edits.iter().map(|edit| edit.path.as_str());
        changed.chain(edited).find(|path| fits(path)).map(str::to_owned)
    }

    fn edits_of(&self, path: &str) -> Vec<Evidence> {
        let mut out: Vec<Evidence> = Vec::new();
        for edit in
            self.log.edits.iter().rev().filter(|edit| same_file(&edit.path, path) || same_file(path, &edit.path))
        {
            if !out.iter().any(|known| matches!(known, Evidence::Edit { by, .. } if *by == edit.by)) {
                out.push(Evidence::Edit { by: edit.by, at: edit.at, path: edit.path.clone() });
            }
        }
        out
    }

    fn whole(file: &FileChange) -> Evidence {
        let line = file.lines().find(|line| line.kind == LineKind::Added).and_then(|line| line.new);
        let note = match file.status {
            FileStatus::Added => "New file".to_owned(),
            FileStatus::Deleted => "Deleted".to_owned(),
            FileStatus::Renamed => format!("Was {}", file.old_path.as_deref().unwrap_or("another file")),
            FileStatus::Modified => format!("+{} −{}", file.added(), file.removed()),
        };
        let line = line.filter(|_| file.status != FileStatus::Deleted);
        Evidence::File { path: file.path.clone(), line, note, code: false }
    }

    fn line(file: &FileChange, line: &ChangeLine) -> Evidence {
        // A removed line has no place in the new file, so point at nothing rather than at the wrong line.
        Evidence::File { path: file.path.clone(), line: line.new, note: snippet(&line.text), code: true }
    }

    fn missing_file(&self, mention: &str) -> Seen {
        let edits = self.edits_of(mention);
        let disk = self.disk.file(mention);
        let mut why = format!("{mention} is not among the {}.", count(self.changes.len(), "changed file"));
        if !edits.is_empty() {
            why.push_str(" An edit call to it finished, so the change may be committed, undone or somewhere else.");
        } else if disk.is_some() {
            why.push_str(" It is on disk without changes.");
        } else if self.disk.git.is_some() {
            why.push_str(" It is not on disk either.");
        }
        let here = disk.filter(|_| edits.is_empty());
        let mut evidence = edits;
        evidence.extend(here.map(|path| Evidence::File {
            path: path.to_owned(),
            line: None,
            note: "On disk, not changed".into(),
            code: false,
        }));
        Seen::No(why, evidence)
    }

    fn see_file(&self, kind: Kind, mention: &str) -> Seen {
        let Some(file) = self.change(mention) else { return self.missing_file(mention) };
        let evidence = vec![Self::whole(file)];
        match (kind, file.status) {
            (Kind::Remove, FileStatus::Deleted) => Seen::Yes(evidence, None),
            (Kind::Remove, FileStatus::Renamed)
                if file.old_path.as_deref().is_some_and(|old| same_file(old, mention)) =>
            {
                Seen::Yes(evidence, Some(format!("It became {}.", file.path)))
            }
            (Kind::Remove, _) => Seen::No(format!("{} changed, but it is still there.", file.path), evidence),
            (_, FileStatus::Deleted) => Seen::No(format!("The diff deletes {}.", file.path), evidence),
            (Kind::Create, FileStatus::Modified) => {
                Seen::Yes(evidence, Some(format!("{} was there before, and the diff changes it.", file.path)))
            }
            _ => Seen::Yes(evidence, None),
        }
    }

    fn see_folder(&self, folder: &str) -> Seen {
        let inside = format!("{}/", folder.trim_start_matches("./"));
        let found: Vec<Evidence> = self
            .changes
            .iter()
            .filter(|file| file.path.starts_with(&inside) || file.path.contains(&format!("/{inside}")))
            .map(Self::whole)
            .collect();
        if found.is_empty() {
            return Seen::No(format!("No changed file is under {folder}."), found);
        }
        Seen::Yes(found, None)
    }

    /// Changed lines that hold a piece of code, in the files `within` allows.
    fn lines(&self, name: &Name, within: &[&FileChange], fits: impl Fn(LineKind) -> bool) -> Vec<Evidence> {
        let squeezed = |text: &str| text.split_whitespace().collect::<String>();
        let wanted = squeezed(&name.text);
        let lower = name.text.to_lowercase();
        let search = |test: &dyn Fn(&str) -> bool| -> Vec<Evidence> {
            within
                .iter()
                .flat_map(|file| file.lines().map(move |line| (file, line)))
                .filter(|(_, line)| fits(line.kind) && test(&line.text))
                .map(|(file, line)| Self::line(file, line))
                .collect()
        };
        if name.kind != NameKind::Symbol {
            return search(&|line| squeezed(line).contains(&wanted));
        }
        let exact = search(&|line| has_word(line, &name.text));
        if !exact.is_empty() {
            return exact;
        }
        search(&|line| has_word(&line.to_lowercase(), &lower))
    }

    fn see_code(&self, kind: Kind, name: &Name, within: &[&FileChange]) -> Seen {
        let added = self.lines(name, within, |kind| kind == LineKind::Added);
        let removed = self.lines(name, within, |kind| kind == LineKind::Removed);
        let shown = &name.text;
        let found = match kind {
            Kind::Create => added.clone(),
            Kind::Remove if removed.len() > added.len() => removed.clone(),
            Kind::Remove => Vec::new(),
            _ => added.iter().chain(&removed).cloned().collect(),
        };
        if !found.is_empty() {
            let left = (kind == Kind::Remove).then(|| self.disk.lines(shown)).flatten().unwrap_or_default();
            let note =
                (!left.is_empty()).then(|| format!("{shown} is still on {} on disk.", count(left.len(), "line")));
            return Seen::Yes(found, note);
        }
        if matches!(kind, Kind::Change | Kind::Fix | Kind::Now) {
            let near = self.lines(name, within, |kind| kind == LineKind::Context);
            if !near.is_empty() {
                return Seen::Yes(near, Some(format!("Lines next to {shown} changed, not the ones that name it.")));
            }
        }
        // Routes and calls are often put together in pieces, so not finding one says little.
        if name.kind != NameKind::Symbol {
            return Seen::Open(format!("No changed line has {shown} written like this."));
        }
        let mut why = match kind {
            Kind::Create => format!("No added line has {shown}."),
            Kind::Remove if !removed.is_empty() => format!("{shown} was removed in one place and added in another."),
            Kind::Remove => format!("No removed line has {shown}."),
            _ => format!("No changed line has {shown}."),
        };
        let disk = self.disk.lines(shown);
        if let Some(first) = disk.as_ref().and_then(|hits| hits.first()) {
            why.push_str(&format!(" It is on disk, first in {}:{}.", first.path, first.line));
        } else if disk.is_some() {
            why.push_str(" It is not on disk either.");
        }
        Seen::No(why, disk.unwrap_or_default().iter().map(on_disk).collect())
    }

    fn see(&self, kind: Kind, name: &Name, within: &[&FileChange]) -> Seen {
        match name.kind {
            NameKind::File => self.see_file(kind, &name.text),
            NameKind::Folder => self.see_folder(&name.text),
            _ => self.see_code(kind, name, within),
        }
    }

    fn changed(&self, claim: &Claim) -> Option<Judged> {
        let all: Vec<&FileChange> = self.changes.iter().collect();
        let mut names = claim.names.clone();
        let mut within = all.clone();
        let mut elsewhere = None;
        if names.is_empty() {
            names = claim.places.clone();
        } else if let Some(place) = claim.places.iter().find(|name| name.kind == NameKind::File) {
            match self.change(&place.text) {
                Some(file) => within = vec![file],
                None => elsewhere = Some(place),
            }
        }
        if let Some(place) = elsewhere {
            let Seen::No(why, evidence) = self.missing_file(&place.text) else { return None };
            return Some(Judged::new(Verdict::Absent, ABSENT, why).with(evidence));
        }
        if names.is_empty()
            && let Some(path) = self.spoken_file(&claim.words)
        {
            // Something was removed from it, or added to it. The file itself only changed.
            let mut judged = self.sum_up(vec![self.see_file(Kind::Change, &path)], Kind::Change);
            if judged.verdict == Verdict::Shown {
                judged.label = "The file changed";
                judged.detail = format!("Taken to mean {path}. Look there to see whether this is in it.");
            }
            return Some(judged);
        }
        if claim.kind == Kind::Now && names.iter().all(|name| matches!(self.see(Kind::Now, name, &all), Seen::No(..))) {
            return None;
        }
        if names.is_empty() {
            return Some(self.beside(claim, &all));
        }
        let place = |name: &Name| claim.names.is_empty() && name.kind == NameKind::File;
        let seen = names
            .iter()
            .map(|name| {
                let kind = if place(name) { Kind::Change } else { claim.kind };
                let first = self.see(kind, name, &within);
                if matches!(first, Seen::No(..)) && within.len() < all.len() && name.kind != NameKind::File {
                    if let Seen::Yes(found, _) = self.see(kind, name, &all) {
                        return Seen::Yes(found, Some(format!("{} changed in another file than said.", name.text)));
                    }
                }
                first
            })
            .collect();
        Some(self.sum_up(seen, claim.kind))
    }

    fn sum_up(&self, seen: Vec<Seen>, kind: Kind) -> Judged {
        let total = seen.len();
        let (mut found, mut lost, mut notes, mut reasons) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut open = Vec::new();
        for seen in seen {
            match seen {
                // One line for each name, so that every name gets its evidence.
                Seen::Yes(evidence, note) => {
                    found.push(evidence);
                    notes.extend(note);
                }
                Seen::No(why, evidence) => {
                    lost.extend(evidence.into_iter().take(2));
                    reasons.push(why);
                }
                Seen::Open(why) => open.push(why),
            }
        }
        if !reasons.is_empty() {
            let mut detail = reasons.join(" ");
            if !found.is_empty() {
                detail = format!("{} of {total} are in the diff. {detail}", found.len());
            }
            return Judged::new(Verdict::Absent, ABSENT, detail).with(lost);
        }
        if found.is_empty() {
            return Judged::new(Verdict::Unknown, UNKNOWN, open.join(" "));
        }
        let each = KEEP.div_ceil(found.len());
        let evidence = found.into_iter().flat_map(|evidence| evidence.into_iter().take(each)).collect();
        notes.extend(open);
        if kind == Kind::Fix {
            let detail = "The code changed there. A diff cannot say whether the problem is gone.".to_owned();
            notes.insert(0, detail);
        }
        let label = if kind == Kind::Fix { "The diff shows a change" } else { SHOWN };
        Judged::new(Verdict::Shown, label, notes.join(" ")).with(evidence)
    }

    /// No file or name was given for the change itself.
    fn beside(&self, claim: &Claim, all: &[&FileChange]) -> Judged {
        for name in &claim.beside {
            if let Seen::Yes(evidence, _) = self.see(Kind::Change, name, all) {
                let detail = format!("It names nothing to look for except {}, and that is in the diff.", name.text);
                return Judged::new(Verdict::Unknown, UNKNOWN, detail).with(evidence);
            }
        }
        let words: Vec<&str> = claim
            .words
            .iter()
            .map(|word| word.trim_end_matches('s'))
            .filter(|word| word.len() > 3 && !GENERAL.contains(word))
            .collect();
        if words.len() > 1
            && let Some((file, line)) = self.with_words(&words)
        {
            let detail = "It names no file or code. These words are together in the added lines of one file.";
            return Judged::new(Verdict::Unknown, UNKNOWN, detail).with(vec![Self::line(file, line)]);
        }
        Judged::new(Verdict::Unknown, UNKNOWN, "It names no file or code to look for.")
    }

    fn with_words(&self, words: &[&str]) -> Option<(&'a FileChange, &'a ChangeLine)> {
        let hits = |line: &ChangeLine| {
            let text = line.text.to_lowercase();
            words.iter().filter(|word| text.contains(**word)).count()
        };
        let added = |file: &'a FileChange| file.lines().filter(|line| line.kind == LineKind::Added);
        let file =
            self.changes.iter().filter(|file| !is_prose(&file.path)).find(|file| {
                words.iter().all(|word| added(file).any(|line| line.text.to_lowercase().contains(*word)))
            })?;
        // The first of the best, so a definition wins over its uses.
        let best = added(file).map(hits).max()?;
        added(file).find(|line| hits(line) == best).map(|line| (file, line))
    }

    fn renamed(&self, claim: &Claim) -> Judged {
        let [old, new] = claim.names.as_slice() else {
            return self.changed(&Claim { kind: Kind::Change, ..claim.clone() }).unwrap_or_else(unknown);
        };
        let files = [old, new].iter().all(|name| name.kind == NameKind::File);
        if files {
            let Some(file) = self.change(&new.text) else {
                return self.sum_up(vec![self.missing_file(&new.text)], Kind::Rename);
            };
            let moved = file.old_path.as_deref().is_some_and(|path| same_file(path, &old.text));
            let gone = self.change(&old.text).filter(|file| file.status == FileStatus::Deleted);
            if moved || (file.status == FileStatus::Added && gone.is_some()) {
                let evidence = [Some(file), gone].into_iter().flatten().map(Self::whole).collect();
                return Judged::new(Verdict::Shown, SHOWN, "").with(evidence);
            }
            let detail = format!("{} changed, but the diff does not show it coming from {}.", file.path, old.text);
            return Judged::new(Verdict::Absent, ABSENT, detail).with(vec![Self::whole(file)]);
        }
        let all: Vec<&FileChange> = self.changes.iter().collect();
        self.sum_up(vec![self.see(Kind::Remove, old, &all), self.see(Kind::Create, new, &all)], Kind::Rename)
    }

    fn new_tests(&self) -> Vec<(&'a FileChange, &'a ChangeLine)> {
        let title = |line: &ChangeLine| line.text.trim().replace(".skip", "");
        let mut out = Vec::new();
        for file in self.changes {
            let old: Vec<String> = file.lines().filter(|line| line.kind == LineKind::Removed).map(title).collect();
            out.extend(
                file.lines()
                    .filter(|line| {
                        line.kind == LineKind::Added && starts_test(&line.text) && !old.contains(&title(line))
                    })
                    .map(|line| (file, line)),
            );
        }
        out
    }

    fn added_test(&self, claim: &Claim) -> Judged {
        let tests = self.new_tests();
        let changed: Vec<Evidence> = self.changes.iter().filter(|file| is_test(&file.path)).map(Self::whole).collect();
        if tests.is_empty() {
            let detail = if changed.is_empty() {
                "No test file changed, and no added line starts a test."
            } else {
                "Test files changed, but no added line starts a new test."
            };
            return Judged::new(Verdict::Absent, ABSENT, detail).with(changed);
        }
        let shown =
            |tests: &[(&FileChange, &ChangeLine)]| tests.iter().map(|(file, line)| Self::line(file, line)).collect();
        let subjects: Vec<&Name> = claim.names.iter().chain(&claim.places).chain(&claim.beside).collect();
        let lost = subjects.iter().find(|name| {
            !tests.iter().any(|(file, _)| match name.kind {
                NameKind::File => {
                    let stem = name.text.rsplit('/').next().and_then(|name| name.split('.').next()).unwrap_or_default();
                    same_file(&file.path, &name.text)
                        || file.path.contains(stem)
                        || file.lines().any(|line| line.text.contains(stem))
                }
                _ => file.lines().any(|line| line.kind == LineKind::Added && line.text.contains(&name.text)),
            })
        });
        if let Some(name) = lost {
            let detail = format!("The diff has new tests, but {} is not in the files they are in.", name.text);
            return Judged::new(Verdict::Unknown, UNKNOWN, detail).with(shown(&tests));
        }
        let detail = format!("The diff has {}.", count(tests.len(), "new test"));
        Judged::new(Verdict::Shown, SHOWN, detail).with(shown(&tests))
    }

    fn edited_tests(&self) -> Judged {
        let changed: Vec<Evidence> = self.changes.iter().filter(|file| is_test(&file.path)).map(Self::whole).collect();
        if changed.is_empty() {
            return Judged::new(Verdict::Absent, ABSENT, "No test file changed.");
        }
        Judged::new(Verdict::Shown, SHOWN, format!("{} changed.", count(changed.len(), "test file"))).with(changed)
    }

    fn untouched(&self, claim: &Claim) -> Option<Judged> {
        let mut names = claim.names.clone();
        if names.is_empty()
            && let Some(path) = self.spoken_file(&claim.words)
        {
            names.push(Name { kind: NameKind::File, text: path });
        }
        if names.is_empty() {
            return Some(Judged::new(Verdict::Unknown, UNKNOWN, "It names no file or code to look for."));
        }
        let all: Vec<&FileChange> = self.changes.iter().collect();
        let mut found = Vec::new();
        for name in &names {
            let seen = match name.kind {
                NameKind::File => self.change(&name.text).map(|file| vec![Self::whole(file)]),
                NameKind::Folder => match self.see_folder(&name.text) {
                    Seen::Yes(evidence, _) => Some(evidence),
                    _ => None,
                },
                _ => Some(self.lines(name, &all, |kind| kind != LineKind::Context)).filter(|found| !found.is_empty()),
            };
            found.extend(seen.into_iter().flatten());
        }
        if found.is_empty() {
            return Some(Judged::new(Verdict::Shown, "The diff agrees", "Nothing in the diff touches it."));
        }
        let detail = format!("The diff has {} that touches it.", count(found.len(), "place"));
        let detail = if found.len() == 1 { detail } else { detail.replace("touches", "touch") };
        Some(Judged::new(Verdict::Present, "It is in the diff", detail).with(found))
    }

    fn others(&self, claim: &Claim) -> Judged {
        let Some(name) = claim.names.first() else {
            return Judged::new(Verdict::Unknown, UNKNOWN, "It names no code to search for.");
        };
        let file = name.kind == NameKind::File;
        let stem = name.text.rsplit('/').next().and_then(|name| name.split('.').next()).unwrap_or_default();
        let text = if file { stem } else { name.text.trim_end_matches("()") };
        let hits = self.disk.lines(text).filter(|_| text.len() > 2);
        let Some(mut hits) = hits else {
            return Judged::new(Verdict::Unknown, UNKNOWN, "The files on disk could not be searched.");
        };
        if file {
            hits.retain(|hit| !same_file(&hit.path, &name.text));
        }
        if claim.kind == Kind::NoOther {
            hits.retain(|hit| !self.changes.iter().any(|file| file.path == hit.path));
            if hits.is_empty() {
                let detail = format!("On disk, only files in this diff have {text}.");
                return Judged::new(Verdict::Shown, "A search agrees", detail);
            }
            let detail = format!("{text} is on {} in files outside this diff.", count(hits.len(), "line"));
            return Judged::new(Verdict::Present, "Found on disk", detail).with(hits.iter().map(on_disk).collect());
        }
        if hits.is_empty() {
            return Judged::new(Verdict::Shown, "A search agrees", format!("No file on disk has {text}."));
        }
        let detail =
            format!("{text} is on {} on disk. Some may be the definition or a comment.", count(hits.len(), "line"));
        Judged::new(Verdict::Present, "Found on disk", detail).with(hits.iter().map(on_disk).collect())
    }

    fn ran(&self, claim: &Claim, check: Option<Check>, at: Millis) -> Judged {
        let squeezed = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let command = claim.names.first().map(|name| squeezed(&name.text));
        let fits = |run: &&Run| match &command {
            Some(command) => squeezed(&run.command).contains(command),
            None => check.is_some_and(|check| run.checks.contains(&check)),
        };
        let what = command.clone().unwrap_or_else(|| check.map_or("command", Check::noun).to_owned());
        let Some(run) = self.log.runs.iter().rev().filter(|run| run.ended <= at).find(fits) else {
            return self.no_run(&what, self.log.runs.iter().find(|run| fits(run)));
        };
        let evidence = vec![shown_run(run)];
        match run.outcome {
            Outcome::Failed => Judged::new(Verdict::Failed, "The run failed", format!("{}.", run.note)).with(evidence),
            Outcome::Passed => Judged::new(Verdict::Shown, "The run is there", "It passed.").with(evidence),
            Outcome::Unclear => {
                Judged::new(Verdict::Shown, "The run is there", "How it ended was not recorded.").with(evidence)
            }
        }
    }

    fn no_run(&self, what: &str, later: Option<&Run>) -> Judged {
        let mut detail = format!("No {what} was found among the commands and checks before this was said.");
        if later.is_some() {
            detail.push_str(" One came later.");
        } else if self.log.partial {
            detail.push_str(" Older messages are not loaded, so it may be in those.");
        }
        Judged::new(Verdict::NoRun, "Said, but no run was found", detail)
            .with(later.map(shown_run).into_iter().collect())
    }

    fn passes(&self, claim: &Claim, check: Check, by: usize, at: Millis) -> Judged {
        let command = claim.names.first().map(|name| name.text.as_str());
        let fits =
            |run: &&Run| run.checks.contains(&check) && command.is_none_or(|command| run.command.contains(command));
        let mut before: Vec<&Run> = self.log.runs.iter().filter(|run| run.ended <= at).filter(fits).collect();
        let later: Vec<&Run> = self.log.runs.iter().filter(|run| run.ended > at).filter(fits).collect();
        let Some(&newest) = before.last() else { return self.no_run(check.noun(), later.first().copied()) };
        // Who speaks may mean the run that has the number they give, or their own.
        let same = |run: &&&Run| claim.count.is_some() && run.passed == claim.count;
        let run = before.iter().rev().find(same).copied().filter(|run| run.outcome == Outcome::Passed);
        let run = run.or_else(|| before.iter().rev().find(|run| run.by == by && run.ended >= newest.ended).copied());
        let run = run.unwrap_or(newest);
        let evidence = vec![shown_run(run)];
        if run.outcome == Outcome::Failed {
            let mut detail = format!("{}, and nothing passed between that and this message.", run.note);
            if later.iter().any(|run| run.outcome == Outcome::Passed) {
                detail.push_str(" A later run passed.");
            }
            return Judged::new(Verdict::Failed, "The run failed", detail).with(evidence);
        }
        let changed = self.changed_after(run);
        if !changed.is_empty() {
            let newer = later.iter().rev().find(|run| run.outcome == Outcome::Passed);
            if let Some(newer) = newer.filter(|run| self.changed_after(run).is_empty()) {
                let detail = "Files changed after the run it refers to, and a later run passed.";
                return Judged::new(Verdict::Shown, "A run shows it", detail).with(vec![shown_run(newer)]);
            }
            let total = changed.len();
            let mut evidence = evidence;
            evidence.extend(changed);
            let detail = format!("{} edited after this run began.", was(total, "file"));
            return Judged::new(Verdict::Stale, "Ran before the last change", detail).with(evidence);
        }
        if run.outcome == Outcome::Unclear {
            let detail = "The run is there, but how it ended was not recorded.";
            return Judged::new(Verdict::Unknown, UNKNOWN, detail).with(evidence);
        }
        before.retain(|run| run.outcome == Outcome::Passed);
        let sum: u32 = before.iter().filter_map(|run| run.passed).sum();
        if let (Check::Tests, Some(said), Some(counted)) = (check, claim.count, run.passed)
            && said != counted
            && said != sum
        {
            let detail = format!("The message says {said}, and the run counted {counted}.");
            return Judged::new(Verdict::Differs, "The number differs", detail).with(evidence);
        }
        let limits = limited_to(&run.command);
        let detail = match (check, limits.is_empty()) {
            (Check::Tests, false) => format!("It ran only {}, not every test.", limits.join(" and ")),
            _ => "Nothing was edited after it.".to_owned(),
        };
        Judged::new(Verdict::Shown, "A run shows it", detail).with(evidence)
    }

    /// The last edit of each file after a run began.
    fn changed_after(&self, run: &Run) -> Vec<Evidence> {
        let mut out: Vec<Evidence> = Vec::new();
        for edit in self.log.edits.iter().rev().take_while(|edit| edit.at > run.started) {
            let known = out.iter().any(|known| matches!(known, Evidence::Edit { path, .. } if *path == edit.path));
            if !known && !is_prose(&edit.path) {
                out.push(Evidence::Edit { by: edit.by, at: edit.at, path: edit.path.clone() });
            }
        }
        out
    }
}

/// Words too common to say which code is meant.
const GENERAL: &[&str] = &[
    "test", "file", "code", "check", "support", "change", "update", "message", "error", "function", "option", "value",
    "helper", "with", "from", "type", "line", "note", "case",
];

fn unknown() -> Judged {
    Judged::new(Verdict::Unknown, UNKNOWN, "It names no file or code to look for.")
}

fn on_disk(hit: &Hit) -> Evidence {
    Evidence::File { path: hit.path.clone(), line: Some(hit.line), note: hit.text.clone(), code: true }
}

fn shown_run(run: &Run) -> Evidence {
    let command = run.command.lines().next().unwrap_or_default().to_owned();
    Evidence::Run { by: run.by, at: run.ended, command, note: run.note.clone(), passed: run.outcome == Outcome::Passed }
}

/// "1 changed file", "3 changed files".
pub fn count(number: usize, one: &str) -> String {
    if number == 1 { format!("1 {one}") } else { format!("{number} {one}s") }
}

fn was(number: usize, one: &str) -> String {
    format!("{} {}", count(number, one), if number == 1 { "was" } else { "were" })
}
