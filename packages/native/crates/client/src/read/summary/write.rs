//! Turns facts into the three texts. Every line keeps the places that it came from.

use super::code::What;
use super::facts::{Fact, FileFacts, Place, Sort};
use super::runs::{Run, Tested};
use super::title::{self, WIDTH};
use crate::change::FileStatus;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Form {
    #[default]
    Commit,
    PullRequest,
    /// For a person who will not read code.
    Plain,
}

impl Form {
    pub const ALL: [(Self, &'static str); 3] =
        [(Self::Commit, "Commit message"), (Self::PullRequest, "Pull request"), (Self::Plain, "Plain words")];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhyKind {
    /// The first message of the session, as the person wrote it.
    Request,
    /// The session's title, which a model may have written.
    Title,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Why {
    pub kind: WhyKind,
    pub text: String,
}

const QUOTE: usize = 280;

impl Why {
    /// The first paragraph on one line, cut between words when it is long.
    pub fn new(kind: WhyKind, text: &str) -> Option<Self> {
        let first = text.trim().split("\n\n").next()?.split_whitespace().collect::<Vec<_>>().join(" ");
        if first.is_empty() {
            return None;
        }
        if first.chars().count() <= QUOTE {
            return Some(Self { kind, text: first });
        }
        let cut: String = first.chars().take(QUOTE).collect();
        let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(start, _)| start);
        Some(Self { kind, text: format!("{cut} ...") })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// As it stands in the text. May hold line breaks where a commit message wraps.
    pub text: String,
    /// The same on one line, without list marks. Empty for headings and gaps.
    pub label: String,
    /// What the line was made from, when the places alone do not say it.
    pub why: String,
    pub places: Vec<Place>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub lines: Vec<Line>,
}

impl Draft {
    pub fn text(&self) -> String {
        self.lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n")
    }

    fn plain(&mut self, text: impl Into<String>) {
        self.lines.push(Line { text: text.into(), ..Default::default() });
    }

    fn fact(&mut self, mark: &str, label: String, why: impl Into<String>, places: Vec<Place>) {
        self.lines.push(Line { text: format!("{mark}{label}"), label, why: why.into(), places });
    }
}

/// "a, b and c", or "a, b and 4 more".
pub(super) fn list(items: &[String], most: usize) -> String {
    if items.len() > most + 1 {
        return format!("{} and {} more", items[..most].join(", "), items.len() - most);
    }
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn count(number: usize, one: &str) -> String {
    if number == 1 { format!("1 {one}") } else { format!("{number} {one}s") }
}

fn wrap(text: &str, first: &str, rest: &str) -> String {
    let mut lines = vec![first.to_owned()];
    let mut empty = true;
    let mut words = text.split(' ').peekable();
    while let Some(word) = words.next() {
        // A route reads as one name.
        let path = words
            .next_if(|next| next.starts_with('/') && word.len() > 2 && word.chars().all(|c| c.is_ascii_uppercase()));
        let word = path.map_or(word.to_owned(), |path| format!("{word} {path}"));
        let line = lines.last().map_or(0, |line| line.chars().count());
        if !empty && line + 1 + word.chars().count() > WIDTH {
            lines.push(rest.to_owned());
            empty = true;
        }
        if let Some(line) = lines.last_mut() {
            if !empty {
                line.push(' ');
            }
            line.push_str(&word);
            empty = false;
        }
    }
    lines.join("\n")
}

/// Marks code in Markdown and leaves it as it is elsewhere.
#[derive(Clone, Copy)]
struct Style {
    markdown: bool,
}

impl Style {
    fn code(self, text: &str) -> String {
        if !self.markdown {
            return text.to_owned();
        }
        // A backtick inside needs a longer fence.
        if text.contains('`') { format!("`` {text} ``") } else { format!("`{text}`") }
    }

    fn list(self, items: &[&str], most: usize) -> String {
        list(&items.iter().map(|item| self.code(item)).collect::<Vec<_>>(), most)
    }
}

fn quoted(names: &[&str], most: usize) -> String {
    list(&names.iter().map(|name| format!("\"{name}\"")).collect::<Vec<_>>(), most)
}

struct Bullet {
    text: String,
    places: Vec<Place>,
    /// The verb, when the line only names the file, so that many of them can share a line.
    bare: Option<&'static str>,
}

/// One area of the change with its files, biggest first.
fn areas(files: &[FileFacts]) -> Vec<(&str, Vec<&FileFacts>)> {
    let mut areas: Vec<(&str, Vec<&FileFacts>)> = Vec::new();
    for file in files {
        match areas.iter_mut().find(|(area, _)| *area == file.area) {
            Some((_, files)) => files.push(file),
            None => areas.push((&file.area, vec![file])),
        }
    }
    let lines = |file: &FileFacts| file.added + file.removed;
    for (_, files) in &mut areas {
        files.sort_by_key(|file| std::cmp::Reverse(lines(file)));
    }
    areas.sort_by_key(|(_, files)| {
        let late = files.iter().map(|file| file.sort).max().filter(|sort| *sort >= Sort::Packages);
        (late, std::cmp::Reverse(files.iter().map(|file| lines(file)).sum::<usize>()))
    });
    areas
}

fn bullets(file: &FileFacts, style: Style) -> Vec<Bullet> {
    let path = style.code(&file.path);
    let mut out: Vec<Bullet> = Vec::new();
    let mut say = |text: String, places: Vec<Place>| out.push(Bullet { text, places, bare: None });
    let pick = |wanted: &dyn Fn(&Fact) -> Option<&str>| -> (Vec<&str>, Vec<Place>) {
        file.seen.iter().filter_map(|seen| Some((wanted(&seen.fact)?, seen.place.clone()))).unzip()
    };
    let new_routes = pick(&|fact| if let Fact::RouteNew(route) = fact { Some(route) } else { None });
    let gone_routes = pick(&|fact| if let Fact::RouteGone(route) = fact { Some(route) } else { None });
    let new = pick(&|fact| if let Fact::New { name, .. } = fact { Some(name) } else { None });
    let gone = pick(&|fact| if let Fact::Gone { name, .. } = fact { Some(name) } else { None });
    let new_tests = pick(&|fact| if let Fact::TestNew { name } = fact { Some(name) } else { None });
    let gone_tests = pick(&|fact| if let Fact::TestGone { name } = fact { Some(name) } else { None });

    let whole = |found: &[&(Vec<&str>, Vec<Place>)]| -> (Vec<String>, Vec<Place>) {
        let names = found.iter().filter(|part| !part.0.is_empty()).map(|part| style.list(&part.0, 4)).collect();
        let places: Vec<Place> = found.iter().flat_map(|part| part.1.clone()).collect();
        (names, if places.is_empty() { vec![file.first.clone()] } else { places })
    };
    let tests = |names: &[&str]| (!names.is_empty()).then(|| count(names.len(), "test"));
    match file.status {
        FileStatus::Added if !title::only_moved(file) => {
            let (mut names, mut places) = whole(&[&new_routes, &new]);
            if let Some(tests) = tests(&new_tests.0) {
                names.push(tests);
                places = new_tests.1.clone();
            }
            if names.is_empty() {
                return vec![Bullet { text: format!("Add {path}."), places, bare: Some("Add") }];
            }
            let functions = file.seen.iter().any(|seen| !matches!(seen.fact, Fact::New { what: What::Value, .. }));
            let with = if functions { " with" } else { ", which exports" };
            say(format!("Add {path}{with} {}.", list(&names, 9)), places);
        }
        FileStatus::Deleted => {
            let (mut names, mut places) = whole(&[&gone_routes, &gone]);
            if let Some(tests) = tests(&gone_tests.0) {
                names.push(tests);
                places = gone_tests.1.clone();
            }
            if names.is_empty() {
                return vec![Bullet { text: format!("Remove {path}."), places, bare: Some("Remove") }];
            }
            say(format!("Remove {path} with {}.", list(&names, 9)), places);
            return out;
        }
        FileStatus::Renamed => {
            let old = style.code(file.old_path.as_deref().unwrap_or("another name"));
            say(format!("Rename {old} to {path}."), vec![file.first.clone()]);
        }
        _ => {}
    }
    if !matches!(file.status, FileStatus::Added) {
        for (verb, at, found) in [
            ("Add", "in", &new_routes),
            ("Remove", "from", &gone_routes),
            ("Add", "in", &new),
            ("Remove", "from", &gone),
        ] {
            if !found.0.is_empty() {
                say(format!("{verb} {} {at} {path}.", style.list(&found.0, 4)), found.1.clone());
            }
        }
        for (verb, at, found) in [("Add", "in", &new_tests), ("Remove", "from", &gone_tests)] {
            if !found.0.is_empty() {
                let what = if found.0.len() == 1 { "the test".to_owned() } else { count(found.0.len(), "test") };
                let names = quoted(&found.0, 2);
                let text = match found.0.len() {
                    1 => format!("{verb} {what} {names} {at} {path}."),
                    _ => format!("{verb} {what} {at} {path}: {names}."),
                };
                say(text, found.1.clone());
            }
        }
    }
    let bodies = pick(&|fact| if let Fact::Body { name } = fact { Some(name) } else { None });
    for seen in &file.seen {
        let code = |text: &str| style.code(text);
        let text = match &seen.fact {
            Fact::Signature { name, what: What::Function, takes, .. } if !takes.is_empty() => {
                let takes: Vec<&str> = takes.iter().map(String::as_str).collect();
                format!("Let {} take {} in {path}.", code(name), style.list(&takes, 3))
            }
            Fact::Signature { name, what: What::Type, .. } => format!("Change the type {} in {path}.", code(name)),
            Fact::Signature { name, .. } => format!("Change the signature of {} in {path}.", code(name)),
            Fact::Moved { name, from } => format!("Move {} from {} to {path}.", code(name), code(from)),
            Fact::Constant { name, values: Some((old, new)) } => {
                format!("Change {} from {} to {} in {path}.", code(name), code(old), code(new))
            }
            Fact::Constant { name, values: None } => format!("Change the value of {} in {path}.", code(name)),
            Fact::Environment { name } => format!("Read {} from the environment in {path}.", code(name)),
            Fact::Mounted { router, path: under } => format!("Serve {} under {} in {path}.", code(router), code(under)),
            Fact::TestSkipped { name } => format!("Skip the test \"{name}\" in {path}."),
            Fact::TestRuns { name } => format!("Run the test \"{name}\" again in {path}."),
            Fact::TestAlone { name } => format!("Run only the test \"{name}\" in {path}."),
            Fact::PackageChanged { name, old, new } if !old.is_empty() && !new.is_empty() => {
                format!("Update {} from {old} to {new} in {path}.", code(name))
            }
            Fact::PackageChanged { name, .. } => format!("Update {} in {path}.", code(name)),
            _ => continue,
        };
        say(text, vec![seen.place.clone()]);
    }
    if !bodies.0.is_empty() {
        say(format!("Update {} in {path}.", style.list(&bodies.0, 4)), bodies.1);
    }
    let packages: Vec<(String, Place)> = file
        .seen
        .iter()
        .filter_map(|seen| match &seen.fact {
            Fact::PackageNew { name, version } => {
                let version = match version.as_str() {
                    "" => String::new(),
                    "*" | "latest" => " (any version)".into(),
                    version => format!(" {version}"),
                };
                Some((format!("{}{version}", style.code(name)), seen.place.clone()))
            }
            _ => None,
        })
        .collect();
    if !packages.is_empty() {
        let (names, places): (Vec<String>, Vec<Place>) = packages.into_iter().unzip();
        let word = if names.len() == 1 { "package" } else { "packages" };
        say(format!("Add the {word} {} to {path}.", list(&names, 5)), places);
    }
    let dropped = pick(&|fact| if let Fact::PackageGone { name } = fact { Some(name) } else { None });
    if !dropped.0.is_empty() {
        let word = if dropped.0.len() == 1 { "package" } else { "packages" };
        say(format!("Remove the {word} {} from {path}.", style.list(&dropped.0, 5)), dropped.1);
    }
    if !out.is_empty() || (file.gave && file.status == FileStatus::Modified) {
        return out;
    }
    let first = vec![file.first.clone()];
    if file.spacing {
        return vec![Bullet { text: format!("Change only spacing in {path}."), places: first, bare: None }];
    }
    let text = if file.binary { format!("Update {path}, a binary file.") } else { format!("Update {path}.") };
    vec![Bullet { text, places: first, bare: Some("Update") }]
}

/// The lines of one area. More than three files with nothing to say but their name share a line.
fn area_bullets(area: &str, files: &[&FileFacts], style: Style) -> Vec<Bullet> {
    let mut all: Vec<Bullet> = Vec::new();
    let mut bare: Vec<(&'static str, &str, Bullet)> = Vec::new();
    for file in files {
        for bullet in bullets(file, style) {
            match bullet.bare {
                Some(verb) => bare.push((verb, &file.path, bullet)),
                None => all.push(bullet),
            }
        }
    }
    for verb in ["Add", "Update", "Remove"] {
        let (these, rest): (Vec<_>, Vec<_>) = bare.into_iter().partition(|(other, _, _)| *other == verb);
        bare = rest;
        if these.len() <= 3 {
            all.extend(these.into_iter().map(|(_, _, bullet)| bullet));
            continue;
        }
        let names: Vec<&str> = these.iter().map(|(_, path, _)| path.rsplit('/').next().unwrap_or(path)).collect();
        let text = format!("{verb} {} in {}: {}.", count(names.len(), "file"), area, style.list(&names, 4));
        all.push(Bullet {
            text,
            places: these.into_iter().flat_map(|(_, _, bullet)| bullet.places).collect(),
            bare: None,
        });
    }
    all
}

/// `request` is what the person asked for. It only tells a fix from other changes, and it is in
/// the text only as `why`.
pub fn write(form: Form, files: &[FileFacts], request: Option<&str>, why: Option<&Why>, tested: &Tested) -> Draft {
    if files.is_empty() {
        return Draft::default();
    }
    match form {
        Form::Commit => commit(files, request, why),
        Form::PullRequest => pull_request(files, request, why, tested),
        Form::Plain => plain(files, why, tested),
    }
}

/// A commit message longer than this is not read.
const MOST: usize = 24;

fn commit(files: &[FileFacts], request: Option<&str>, why: Option<&Why>) -> Draft {
    let mut draft = Draft::default();
    let title = title::title(files, request);
    draft.fact("", title.text, title.why, title.places);
    draft.plain("");
    if let Some(why) = why {
        let label = match why.kind {
            WhyKind::Request => format!("Asked for, in the person's own words: \"{}\"", why.text),
            WhyKind::Title => format!("From the session \"{}\".", why.text),
        };
        let text = wrap(&label, "", "");
        draft.lines.push(Line { text, label, why: from(why).into(), places: Vec::new() });
        draft.plain("");
    }
    let style = Style { markdown: false };
    let mut all: Vec<Bullet> =
        areas(files).into_iter().flat_map(|(area, files)| area_bullets(area, &files, style)).collect();
    let rest = if all.len() > MOST { all.split_off(MOST - 1) } else { Vec::new() };
    for bullet in all {
        draft.lines.push(Line {
            text: wrap(&bullet.text, "- ", "  "),
            label: bullet.text,
            why: String::new(),
            places: bullet.places,
        });
    }
    if !rest.is_empty() {
        let label = format!("{} more changes.", rest.len());
        draft.fact("- ", label, "", rest.into_iter().flat_map(|bullet| bullet.places).collect());
    }
    draft
}

fn from(why: &Why) -> &'static str {
    match why.kind {
        WhyKind::Request => "The first message of the open session.",
        WhyKind::Title => "The title of the open session. A model may have written it.",
    }
}

fn pull_request(files: &[FileFacts], request: Option<&str>, why: Option<&Why>, tested: &Tested) -> Draft {
    let style = Style { markdown: true };
    let mut draft = Draft::default();
    let title = title::title(files, request);
    draft.fact("", title.text, title.why, title.places);
    let heading = |draft: &mut Draft, text: &str| {
        draft.plain("");
        draft.plain(text);
        draft.plain("");
    };
    if let Some(why) = why {
        heading(&mut draft, "## Why");
        let (intro, mark) = match why.kind {
            WhyKind::Request => ("What was asked for, in the person's own words:", "> "),
            WhyKind::Title => ("The title of the session:", "> "),
        };
        draft.plain(intro);
        draft.plain("");
        draft.fact(mark, why.text.clone(), from(why), Vec::new());
    }

    let pairs = pairs(files, style);
    if !pairs.is_empty() {
        for (text, side) in [("## Before", 0), ("## After", 1)] {
            heading(&mut draft, text);
            for (sides, place) in &pairs {
                draft.fact("- ", sides[side].clone(), "", vec![place.clone()]);
            }
        }
    }

    heading(&mut draft, "## What changed");
    for (ix, (area, files)) in areas(files).into_iter().enumerate() {
        if ix > 0 {
            draft.plain("");
        }
        draft.plain(format!("### {area}"));
        draft.plain("");
        for bullet in area_bullets(area, &files, style) {
            draft.fact("- ", bullet.text, "", bullet.places);
        }
    }

    let checks = checks(files, style);
    if !checks.is_empty() {
        heading(&mut draft, "## Worth checking");
        for (text, places) in checks {
            draft.fact("- ", text, "", places);
        }
    }

    heading(&mut draft, "## How it was tested");
    match tested {
        Tested::Runs(runs) => {
            for run in runs.iter().rev().take(4) {
                draft.fact("- ", told(run, style), "A tool call in the open session.", Vec::new());
            }
        }
        none => draft.fact("", "No test run was found.".into(), nothing_found(none), Vec::new()),
    }
    draft.plain("");
    let (label, places) = size(files);
    draft.fact("", label, "Counted from the diff.", places);
    draft
}

fn nothing_found(tested: &Tested) -> &'static str {
    match tested {
        Tested::None { whole: true } => "No tool call in the open session runs a test command.",
        Tested::None { whole: false } => {
            "Only the loaded part of the open session was read. Scroll up in the chat to load more."
        }
        _ => "No session is open, so there were no tool calls to look at.",
    }
}

fn told(run: &Run, style: Style) -> String {
    let mut text = style.code(&run.command);
    text.push_str(match run.passed {
        Some(true) => " passed",
        Some(false) => " failed",
        None => " ran, and its output does not say if it passed",
    });
    if let Some((passed, failed)) = run.counts {
        text.push_str(&format!(": {passed} passed, {failed} failed"));
    }
    text.push('.');
    if run.stale {
        text.push_str(" Files were edited after this run.");
    }
    text
}

fn size(files: &[FileFacts]) -> (String, Vec<Place>) {
    let added: usize = files.iter().map(|file| file.added).sum();
    let removed: usize = files.iter().map(|file| file.removed).sum();
    let text = format!("{}, {} added and {removed} removed.", count(files.len(), "file"), count(added, "line"));
    (text, files.iter().map(|file| file.first.clone()).collect())
}

/// Things that were one way and are another way now.
fn pairs(files: &[FileFacts], style: Style) -> Vec<([String; 2], Place)> {
    let code = |text: &str| style.code(text);
    let short = |text: &str| match text.chars().count() {
        0..=200 => code(text),
        _ => code(&format!("{} ...", text.chars().take(196).collect::<String>())),
    };
    let mut out = Vec::new();
    for (_, files) in areas(files) {
        for file in files {
            for seen in &file.seen {
                let sides = match &seen.fact {
                    Fact::Signature { old, new, .. } => [short(old), short(new)],
                    Fact::Constant { name, values: Some((old, new)) } => {
                        [old, new].map(|value| format!("{} is {}", code(name), code(value)))
                    }
                    Fact::Moved { name, from } => {
                        [from, &file.path].map(|path| format!("{} is in {}", code(name), code(path)))
                    }
                    Fact::PackageChanged { name, old, new } if !old.is_empty() && !new.is_empty() => {
                        [old, new].map(|version| format!("{} is at {version}", code(name)))
                    }
                    _ => continue,
                };
                out.push((sides, seen.place.clone()));
            }
        }
    }
    out.truncate(12);
    out
}

fn checks(files: &[FileFacts], style: Style) -> Vec<(String, Vec<Place>)> {
    type Found<'a> = (Vec<&'a str>, Vec<Place>);
    fn pick<'a>(files: &'a [FileFacts], wanted: impl Fn(&'a Fact) -> Option<&'a str>) -> Found<'a> {
        files
            .iter()
            .flat_map(|file| &file.seen)
            .filter_map(|seen| Some((wanted(&seen.fact)?, seen.place.clone())))
            .unzip()
    }
    let mut out: Vec<(String, Vec<Place>)> = Vec::new();
    let skipped = pick(files, |fact| if let Fact::TestSkipped { name } = fact { Some(name) } else { None });
    if !skipped.0.is_empty() {
        let is = if skipped.0.len() == 1 { "is" } else { "are" };
        let text = format!("{} {is} skipped now: {}.", count(skipped.0.len(), "test"), quoted(&skipped.0, 3));
        out.push((text, skipped.1));
    }
    let gone = pick(files, |fact| if let Fact::TestGone { name } = fact { Some(name) } else { None });
    if !gone.0.is_empty() {
        let is = if gone.0.len() == 1 { "is" } else { "are" };
        out.push((format!("{} {is} gone: {}.", count(gone.0.len(), "test"), quoted(&gone.0, 3)), gone.1));
    }
    let alone = pick(files, |fact| if let Fact::TestAlone { name } = fact { Some(name) } else { None });
    if !alone.0.is_empty() {
        out.push((format!("{} is marked to run alone, so others may not run.", quoted(&alone.0, 3)), alone.1));
    }
    const OUTSIDE: &str = "Code outside this change was not searched for uses.";
    let signature = pick(files, |fact| match fact {
        Fact::Signature { name, what: What::Function, .. } => Some(name),
        _ => None,
    });
    if !signature.0.is_empty() {
        let text = format!("{} can be called differently now. {OUTSIDE}", style.list(&signature.0, 4));
        out.push((text, signature.1));
    }
    let lost = pick(files, |fact| match fact {
        Fact::Gone { name, .. } | Fact::RouteGone(name) => Some(name),
        _ => None,
    });
    if !lost.0.is_empty() {
        let is = if lost.0.len() == 1 { "is" } else { "are" };
        out.push((format!("{} {is} gone. {OUTSIDE}", style.list(&lost.0, 4)), lost.1));
    }
    let loose = pick(files, |fact| match fact {
        Fact::PackageNew { name, version } | Fact::PackageChanged { name, new: version, .. }
            if matches!(version.as_str(), "*" | "latest") =>
        {
            Some(name)
        }
        _ => None,
    });
    if !loose.0.is_empty() {
        out.push((format!("Any version of {} is accepted.", style.list(&loose.0, 4)), loose.1));
    }
    let manifests: Vec<&FileFacts> =
        files.iter().filter(|file| file.sort == Sort::Packages && !file.seen.is_empty()).collect();
    if !manifests.is_empty() && !files.iter().any(|file| file.sort == Sort::Lock) {
        let names: Vec<&str> = manifests.iter().map(|file| file.path.as_str()).collect();
        let text = format!("The packages in {} changed, and no lock file changed with them.", style.list(&names, 3));
        out.push((text, manifests.iter().map(|file| file.first.clone()).collect()));
    }
    for file in files.iter().filter(|file| file.sort == Sort::Migration) {
        out.push((format!("{} changes the database.", style.code(&file.path)), vec![file.first.clone()]));
    }
    let routes = pick(files, |fact| if let Fact::RouteNew(route) = fact { Some(route) } else { None });
    let functions = pick(files, |fact| match fact {
        Fact::New { name, what: What::Function } => Some(name),
        _ => None,
    });
    let tests = files.iter().flat_map(|file| &file.seen).any(|seen| matches!(seen.fact, Fact::TestNew { .. }));
    if !tests && !(routes.0.is_empty() && functions.0.is_empty()) {
        let mut what = Vec::new();
        if !routes.0.is_empty() {
            what.push(count(routes.0.len(), "new route"));
        }
        if !functions.0.is_empty() {
            what.push(count(functions.0.len(), "new exported function"));
        }
        let places = routes.1.into_iter().chain(functions.1).collect();
        out.push((format!("No test was added for {}.", list(&what, 2)), places));
    }
    out
}

fn plain(files: &[FileFacts], why: Option<&Why>, tested: &Tested) -> Draft {
    let mut draft = Draft::default();
    let all: Vec<&FileFacts> = files.iter().collect();
    let places = |files: &[&FileFacts]| files.iter().map(|file| file.first.clone()).collect::<Vec<_>>();
    if let Some((scope, share)) = title::scope(&all) {
        let why = format!("{share}% of the changed lines of code are there.");
        let there: Vec<_> = all.iter().filter(|file| file.area.to_lowercase().ends_with(&scope)).copied().collect();
        draft.fact("", format!("This change is mostly about {scope}."), why, places(&there));
    } else {
        let text = format!("This change touches {}.", count(files.len(), "file"));
        draft.fact("", text, "Counted from the diff.", places(&all));
    }
    if let Some(why) = why {
        let label = match why.kind {
            WhyKind::Request => format!("What was asked for, in the person's own words: \"{}\"", why.text),
            WhyKind::Title => format!("The work was called \"{}\".", why.text),
        };
        draft.fact("", label, from(why), Vec::new());
    }

    draft.plain("");
    let parts = |wanted: &dyn Fn(&FileFacts) -> bool| -> Vec<&FileFacts> {
        let code = |file: &&&FileFacts| matches!(file.sort, Sort::Code | Sort::Settings | Sort::Migration | Sort::Docs);
        let mut found: Vec<_> = all.iter().filter(code).filter(|file| wanted(file)).copied().collect();
        found.sort_by_key(|file| std::cmp::Reverse(file.added + file.removed));
        found
    };
    let new = parts(&|file| file.status == FileStatus::Added && !title::only_moved(file));
    let gone = parts(&|file| file.status == FileStatus::Deleted && !(file.gave && file.seen.is_empty()));
    let other = parts(&|file| matches!(file.status, FileStatus::Modified | FileStatus::Renamed) && !file.spacing);
    let listed = draft.lines.len();
    for (head, found) in [("New", new), ("Gone", gone), ("Changed", other)] {
        if found.is_empty() {
            continue;
        }
        let mut names: Vec<String> = Vec::new();
        for file in &found {
            let name = title::plain(&file.path);
            let name = if file.sort == Sort::Docs { format!("a page about {name}") } else { name };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        draft.fact("- ", format!("{head}: {}.", list(&names, 5)), "Named after the files.", places(&found));
    }
    if draft.lines.len() == listed {
        draft.fact(
            "- ",
            "No part of the app itself changed.".into(),
            "Only tests, packages or spacing changed.",
            places(&all),
        );
    }

    let mut notes: Vec<(String, &str, Vec<Place>)> = Vec::new();
    let pick = |wanted: &dyn Fn(&Fact) -> Option<String>| -> (Vec<String>, Vec<Place>) {
        files
            .iter()
            .flat_map(|file| &file.seen)
            .filter_map(|seen| Some((wanted(&seen.fact)?, seen.place.clone())))
            .unzip()
    };
    let packages = pick(&|fact| if let Fact::PackageNew { name, .. } = fact { Some(name.clone()) } else { None });
    if !packages.0.is_empty() {
        let text = format!(
            "It now uses {} made by others: {}.",
            count(packages.0.len(), "more package"),
            list(&packages.0, 4)
        );
        notes.push((text, "", packages.1));
    }
    let skipped = pick(&|fact| if let Fact::TestSkipped { name } = fact { Some(name.clone()) } else { None });
    let gone = pick(&|fact| if let Fact::TestGone { name } = fact { Some(name.clone()) } else { None });
    let mut lost = Vec::new();
    for (number, what) in [(skipped.0.len(), "switched off"), (gone.0.len(), "removed")] {
        if number > 0 {
            lost.push(format!("{number} {} {what}", if number == 1 { "was" } else { "were" }));
        }
    }
    if !lost.is_empty() {
        let text = format!("Of the automatic tests, {}.", list(&lost, 2));
        notes.push((text, "", skipped.1.into_iter().chain(gone.1).collect()));
    }
    let added = pick(&|fact| if let Fact::TestNew { name } = fact { Some(name.clone()) } else { None });
    if !added.0.is_empty() {
        notes.push((
            format!(
                "{} added.",
                match added.0.len() {
                    1 => "1 automatic test was".to_owned(),
                    n => format!("{n} automatic tests were"),
                }
            ),
            "",
            added.1,
        ));
    }
    match tested {
        Tested::Runs(runs) => {
            if let Some(run) = runs.last() {
                let mut text = String::from(match run.passed {
                    Some(true) => "The last test run passed",
                    Some(false) => "The last test run failed",
                    None => "Tests were run, but the result is not clear",
                });
                if let Some((passed, failed)) = run.counts {
                    text.push_str(&format!(": {passed} passed and {failed} failed"));
                }
                text.push('.');
                if run.stale {
                    text.push_str(" More changes were made after it.");
                }
                notes.push((text, "A tool call in the open session.", Vec::new()));
            }
        }
        none => notes.push(("No test run was found.".into(), nothing_found(none), Vec::new())),
    }
    draft.plain("");
    draft.plain("Good to know:");
    for (text, why, places) in notes {
        draft.fact("- ", text, why, places);
    }
    draft.plain("");
    let (label, places) = size(files);
    draft.fact("Size: ", label, "Counted from the diff.", places);
    draft
}
