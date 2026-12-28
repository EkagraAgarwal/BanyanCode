//! The project's own words and what they mean, kept in one Markdown file, so an agent need not guess.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::model::{GraphFile, GraphNode};

/// The file in the project's prompt folder.
pub const FILE: &str = "words.md";
/// Stands above the explanations in a prompt.
const TITLE: &str = "Words:";
/// Guesses offered at once.
const GUESSES: usize = 8;
/// A name in more files than this is about how the code is built, not what it is for.
const EVERYWHERE: f32 = 0.35;

/// Shown in the demo, whose project has no files of its own.
pub const SAMPLE: &str = "\
# Words of this project

- **berth** (also: slip, mooring): a spot where one boat can stay, model Berth in src/db/schema.prisma
- **berth owner** (also: owner): a person who rents a berth for a season and may let it while away
- **hold**: a booking that is kept for ten minutes until it is paid, see src/bookings/hold-expiry.ts
- **pontoon** (also: jetty): the floating walkway berths are numbered along, such as B12
- **season**: from 1 April to 31 October, when the higher mooring rates apply
- **sweeper**: the job that frees expired holds every minute, src/jobs/expiry-sweeper.ts
";

/// Words every developer knows, and plain English that is also common in names.
const GENERAL: &str = "a about above account accounts across action active actually add address admin after again agent \
    alert all allow already also always am an and any api app application archive are argument array as ask assert \
    asset async at auth back background backfill badge bar base batch be because been before being below best better \
    between big block board body bold both box branch break bring browser buffer bug build bundle but button by cache \
    calendar call callback can cancel cannot card case change check checkout child choose class clean clear click client \
    clock close code collection color column command comment commit common compare component config confirm confirmation \
    connection contact container content context control convert cookie copy core cors correct could count create \
    current customer cut dark dashboard data database date day days db deal debug default delay delete deploy description \
    design detail details device dialog diff digest directory disable display do docs document does done down download \
    draft drop each easy edit either element else email empty enable end endpoint enough ensure enter entry env error \
    errors even event every example existing expire expired expiry explain export extension extra fail fallback false \
    fast feature feed fetch few field file filter find first fix flag flow folder follow font for form format found \
    frame from full function get give go good graph group guard had handle handler happen has have header health help \
    helper here hide high history home hook hour how however html http icon id if image implement import in index info \
    init input insert inside install instead interface into invoice is issue it item its job jobs join json just keep \
    key kind know label language large last later layer layout lead left less let level lib library light like limit \
    line link list little load local lock log logger logic login logout long look low machine mail main make manage \
    manager management many map mark match may maybe me mean menu merge message metadata method middleware might migrate \
    migration minute minutes mobile mode model module money month more most move much must name need nested network \
    never new next nice nightly no node none normal not note nothing notification now null number object of off often \
    old on once one only open option options or order other our out output over own owner package page parse part pass \
    password path pay payment people per permission person phone photo picture place plan play please point policy pool \
    possible post preference preferences prefix press preview price print private problem process product profile project \
    prompt proper provider public pull push put query queue quick quite random range rate rather raw read ready real \
    really reason receipt record recovery red redirect reduce refactor reference refresh refund register regression \
    release remove rename render replace report repository request required reset resource response rest result results \
    retry return review right role root route router row rule run safe same save schedule schema scope screen script \
    scroll search second secret section see seed select send sent server service session set setting settings setup \
    share she short should show side sign signin signup simple since single site size slow small so some something \
    sort source spec stale standard start state status step still stop storage store stream string style sub submit \
    such suggest suggestion suite summary support sure sweep switch sync system tab table tag take target task team \
    tell template temporary test text than that the their them theme then there these they thing think this those \
    through throw time timeout title to today together toggle token too tool top total touch track transaction true \
    try turn two type under undo unique unit unsubscribe until up update upgrade upload url us use user users util \
    utils validate validation value variable version very via video view visible wait want was watch way we web webhook \
    week well were what when where which while white who whole why wide widget width will window with within without \
    word words work working would wrap write wrong year yes yet you your zero";

/// Short forms that need no explaining.
const KNOWN: &str = "AI API APIS ARIA AWS CD CI CLI CPU CRUD CSRF CSS CSV DB DNS DOM EOF FAQ FTP GB GET GIT GPU GUI HTML \
    HTTP HTTPS ID IDE IDS IO IP JS JSON JSX JWT KB LLM MB MD NPM OK ORM OS PATCH PDF PNG POST PR PRS PUT QA RAM README \
    REST SDK SEO SMS SQL SSH SSL SSR SVG TCP TLS TODO TS TSX TTL UI URI URL URLS USA USB UTC UTF UUID UX VM XML XSS YAML ZIP";

/// Names of products and days: capitals that are not the project's.
const PROPER: &str = "android april august bun chrome claude december docker english february firefox friday github gitlab \
    google graphql january javascript july june linux mac macos march may monday mongodb mysql node november october \
    postgres postgresql prisma python react redis rust safari saturday september slack sqlite stripe sunday svelte \
    tailwind thursday tuesday typescript vite vue wednesday windows";

static GENERAL_WORDS: LazyLock<FxHashSet<String>> =
    LazyLock::new(|| GENERAL.split_whitespace().chain(PROPER.split_whitespace()).map(singular).collect());
static KNOWN_SHORT: LazyLock<FxHashSet<&str>> = LazyLock::new(|| KNOWN.split_whitespace().collect());

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Term {
    pub word: String,
    /// Other names for the same thing.
    pub also: Vec<String>,
    pub meaning: String,
}

impl Term {
    /// Takes what was typed. Anything that would break the line in the file is smoothed out.
    pub fn new(word: &str, also: &str, meaning: &str) -> Self {
        let word = plain(word).trim_end_matches(':').trim().to_owned();
        let mut names: Vec<String> = Vec::new();
        for name in also.split([',', ';', '\n']).map(|name| plain(&name.replace(['(', ')'], " "))) {
            let same = |other: &String| other.to_lowercase() == name.to_lowercase();
            if !name.is_empty() && !same(&word) && !names.iter().any(same) {
                names.push(name);
            }
        }
        Self { word, also: names, meaning: one_line(meaning) }
    }

    fn line(&self) -> String {
        let also = if self.also.is_empty() { String::new() } else { format!(" (also: {})", self.also.join(", ")) };
        format!("- **{}**{also}: {}", self.word, self.meaning)
    }

    /// The line that explains the word in a prompt.
    pub fn explanation(&self) -> String {
        let also = if self.also.is_empty() { String::new() } else { format!(" (also {})", self.also.join(", ")) };
        format!("- {}{also}: {}", self.word, self.meaning)
    }

    fn is(&self, word: &str) -> bool {
        self.word.to_lowercase() == word.trim().to_lowercase()
    }

    fn goes_by(&self, word: &str) -> bool {
        let word = singular(word.trim());
        std::iter::once(&self.word).chain(&self.also).any(|name| singular(name) == word)
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn plain(text: &str) -> String {
    one_line(&text.replace('*', " "))
}

/// The word list as its file holds it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct List {
    /// Lines that are no word, such as a heading. They are kept as they are, above the words.
    pub notes: String,
    /// By word, in alphabetical order.
    pub terms: Vec<Term>,
}

/// One change to the list. It is made to the file as it is then, so an edit from elsewhere is not lost.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Adds a word, or puts it in the place of `old`.
    Put {
        old: Option<String>,
        term: Term,
    },
    Remove(String),
    /// Adds the words that are not there yet.
    Merge(Vec<Term>),
}

impl List {
    pub fn parse(text: &str) -> Self {
        let mut list = Self::default();
        let mut open = false;
        for line in text.lines() {
            if let Some(term) = bullet(line) {
                list.terms.push(term);
                open = true;
            } else if open && line.starts_with([' ', '\t']) && !line.trim().is_empty() {
                // A long meaning may run on, indented, in a file edited by hand.
                if let Some(term) = list.terms.last_mut() {
                    term.meaning = one_line(&format!("{} {line}", term.meaning));
                }
            } else {
                open = false;
                if !line.trim().is_empty() || !(list.notes.is_empty() || list.notes.ends_with("\n\n")) {
                    list.notes.push_str(line.trim_end());
                    list.notes.push('\n');
                }
            }
        }
        list.notes.truncate(list.notes.trim_end().len());
        list.sort();
        list
    }

    pub fn text(&self) -> String {
        let mut text = self.notes.clone();
        if !text.is_empty() && !self.terms.is_empty() {
            text.push_str("\n\n");
        }
        for term in &self.terms {
            text.push_str(&term.line());
            text.push('\n');
        }
        text
    }

    fn sort(&mut self) {
        self.terms.sort_by_cached_key(|term| term.word.to_lowercase());
    }

    pub fn apply(&mut self, edit: Edit) {
        match edit {
            Edit::Put { old, term } => {
                self.terms.retain(|known| !known.is(&term.word) && !old.as_deref().is_some_and(|old| known.is(old)));
                if self.notes.is_empty() && self.terms.is_empty() {
                    self.notes = "# Words of this project".into();
                }
                self.terms.push(term);
            }
            Edit::Remove(word) => self.terms.retain(|known| !known.is(&word)),
            Edit::Merge(terms) => {
                for term in terms {
                    if self.get(&term.word).is_none() {
                        self.terms.push(term);
                    }
                }
            }
        }
        self.sort();
    }

    pub fn get(&self, word: &str) -> Option<&Term> {
        self.terms.iter().find(|term| term.is(word))
    }

    /// Words whose name or meaning has the search text. Matches by name come first.
    pub fn search(&self, query: &str) -> Vec<&Term> {
        let query = query.trim().to_lowercase();
        let named = |term: &&Term| {
            std::iter::once(&term.word).chain(&term.also).any(|name| name.to_lowercase().contains(&query))
        };
        let (mut found, rest): (Vec<&Term>, Vec<&Term>) = self.terms.iter().partition(named);
        found.extend(rest.into_iter().filter(|term| term.meaning.to_lowercase().contains(&query)));
        found
    }

    /// The words the draft uses, in the order it does.
    pub fn used(&self, draft: &str) -> Vec<&Term> {
        let split = Split::of(draft);
        let tokens = tokens(&format!("{}\n{}", split.before, split.after));
        let mut at: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
        for (ix, token) in tokens.iter().enumerate() {
            at.entry(token.key.as_str()).or_default().push(ix);
        }
        let first = |name: &str| -> Option<usize> {
            let wanted = self::tokens(name);
            // "IT" must not light up for "it".
            let exact = name.chars().count() <= 4 && name.chars().any(char::is_alphabetic) && !has_lower(name);
            at.get(wanted.first()?.key.as_str())?.iter().copied().find(|&start| {
                tokens.get(start..start + wanted.len()).is_some_and(|found| {
                    found
                        .iter()
                        .zip(&wanted)
                        .all(|(a, b)| a.key == b.key && (!exact || !has_lower(singular_end(&a.raw))))
                })
            })
        };
        let mut found: Vec<(usize, &Term)> = self
            .terms
            .iter()
            .filter_map(|term| {
                Some((std::iter::once(&term.word).chain(&term.also).filter_map(|n| first(n)).min()?, term))
            })
            .collect();
        found.sort_by_key(|(at, _)| *at);
        found.into_iter().map(|(_, term)| term).collect()
    }
}

fn has_lower(text: &str) -> bool {
    text.chars().any(char::is_lowercase)
}

/// "PRs" is "PR" with an ending, not a word in small letters.
fn singular_end(word: &str) -> &str {
    word.strip_suffix('s').unwrap_or(word)
}

/// A word from a list line, whether written by this app or by hand.
fn bullet(line: &str) -> Option<Term> {
    let rest = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "))?.trim_start();
    let (word, rest) = match rest.strip_prefix("**") {
        Some(rest) => {
            let (word, rest) = rest.split_once("**")?;
            (word, rest)
        }
        None => {
            let end = rest.find([':', '(']).filter(|end| *end <= 60)?;
            rest.split_at(end)
        }
    };
    let mut rest = rest.trim_start();
    let mut also = "";
    if let Some((names, after)) = rest.strip_prefix('(').and_then(|rest| rest.split_once(')')) {
        also = names.trim().strip_prefix("also").unwrap_or(names).trim_start_matches(':');
        rest = after.trim_start();
    }
    let term = Term::new(word, also, rest.trim_start_matches([':', '-', '\u{2013}', '\u{2014}', '=']));
    (!term.word.is_empty()).then_some(term)
}

/// Reads words from pasted text: list lines, or one "word: meaning" on each line. Also counts the lines it
/// could not read.
pub fn pasted(text: &str) -> (Vec<Term>, usize) {
    let (mut terms, mut unread): (Vec<Term>, usize) = (Vec::new(), 0);
    for line in text.lines().filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#')) {
        let line = line.trim();
        let apart = |mark: &str| line.split_once(mark).filter(|(word, _)| word.chars().count() <= 60);
        let term = bullet(line).or_else(|| {
            let (word, meaning) = [": ", "\t", " = ", " - "].into_iter().find_map(apart)?;
            bullet(&format!("- {}: {meaning}", word.trim().trim_end_matches(':')))
        });
        match term.filter(|term| !term.meaning.is_empty()) {
            Some(term) if terms.iter().any(|known| known.is(&term.word)) => {}
            Some(term) => terms.push(term),
            None => unread += 1,
        }
    }
    (terms, unread)
}

/// A draft around its paragraph of explained words.
struct Split<'a> {
    before: &'a str,
    /// The lines under the title, which may be none.
    words: &'a str,
    after: &'a str,
    found: bool,
}

impl<'a> Split<'a> {
    fn of(draft: &'a str) -> Self {
        let mut at = 0;
        let mut inside = None;
        for line in draft.split_inclusive('\n') {
            let next = at + line.len();
            match inside {
                None if line.trim() == TITLE => inside = Some((at, next)),
                Some((start, first)) if !line.starts_with("- ") => {
                    return Self {
                        before: &draft[..start],
                        words: &draft[first..at],
                        after: &draft[at..],
                        found: true,
                    };
                }
                _ => {}
            }
            at = next;
        }
        match inside {
            Some((start, first)) => Self { before: &draft[..start], words: &draft[first..], after: "", found: true },
            None => Self { before: draft, words: "", after: "", found: false },
        }
    }

    fn explains(&self, term: &Term) -> bool {
        self.words.lines().filter_map(bullet).any(|known| known.is(&term.word))
    }
}

/// Whether the draft's own "Words" paragraph has this one.
pub fn explained(draft: &str, term: &Term) -> bool {
    Split::of(draft).explains(term)
}

/// The draft with these words explained in one small paragraph at its end. Words it explains already stay as they are.
pub fn explain(draft: &str, terms: &[&Term]) -> String {
    let split = Split::of(draft);
    let mut lines: Vec<String> = split.words.lines().map(str::to_owned).collect();
    let fresh: Vec<String> = terms.iter().filter(|term| !split.explains(term)).map(|term| term.explanation()).collect();
    if fresh.is_empty() {
        return draft.to_owned();
    }
    lines.extend(fresh);
    let paragraph = format!("{TITLE}\n{}", lines.join("\n"));
    if !split.found {
        return super::joined(draft, &paragraph);
    }
    let apart = if split.after.is_empty() { "" } else { "\n" };
    format!("{}{paragraph}{apart}{}", split.before, split.after)
}

struct Token {
    raw: String,
    /// In lower case and without a plural ending.
    key: String,
}

/// The words of a text, with names from code taken apart: `berthOwner` gives berth, owner.
fn tokens(text: &str) -> Vec<Token> {
    let mut found = Vec::new();
    for run in text.split(|c: char| !c.is_alphanumeric()).filter(|run| !run.is_empty()) {
        let mut word = String::new();
        let mut chars = run.chars().peekable();
        while let Some(c) = chars.next() {
            word.push(c);
            let Some(next) = chars.peek().copied() else { break };
            let after = chars.clone().nth(1);
            let ends = next.is_uppercase() && (c.is_lowercase() || c.is_numeric())
                || c.is_uppercase() && next.is_uppercase() && after.is_some_and(|c| c.is_lowercase() && c != 's');
            if ends {
                found.push(std::mem::take(&mut word));
            }
        }
        found.push(word);
    }
    found.into_iter().map(|raw| Token { key: singular(&raw), raw }).collect()
}

fn singular(word: &str) -> String {
    let word = word.to_lowercase();
    if word.chars().count() < 4 || word.ends_with("ss") || word.ends_with("us") || word.ends_with("is") {
        return word;
    }
    if let Some(short) = word.strip_suffix("ies").filter(|short| short.chars().count() > 2) {
        return format!("{short}y");
    }
    if let Some(short) = word.strip_suffix("es").filter(|short| {
        short.ends_with(['x', 'z']) || short.ends_with("ch") || short.ends_with("sh") || short.ends_with("ss")
    }) {
        return short.to_owned();
    }
    word.strip_suffix('s').unwrap_or(&word).to_owned()
}

/// Where the project's code uses a word.
#[derive(Clone, Debug, Default)]
struct Place {
    files: usize,
    /// The file whose name fits best: the shortest path wins.
    path: String,
}

/// The words in a project's file and symbol names.
#[derive(Default)]
pub struct Names {
    files: usize,
    words: FxHashMap<String, Place>,
    /// Kind, name and file of a symbol, by its name in lower case and singular.
    symbols: FxHashMap<String, (String, String, String)>,
}

impl Names {
    pub fn new(files: &[GraphFile], nodes: &[GraphNode]) -> Self {
        let mut names = Self { files: files.len(), ..Self::default() };
        let mut words: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
        let mut by_name: BTreeMap<String, &str> = BTreeMap::new();
        let mut paths: FxHashMap<&str, &str> = FxHashMap::default();
        for file in files {
            paths.insert(&file.id, &file.path);
            let name = file.path.rsplit(['/', '\\']).next().unwrap_or_default();
            let name = name.split('.').next().unwrap_or_default();
            for token in tokens(name) {
                let best = by_name.entry(token.key.clone()).or_insert(&file.path);
                if (file.path.len(), &file.path) < (best.len(), &(*best).to_owned()) {
                    *best = &file.path;
                }
                words.entry(token.key).or_default().insert(&file.path);
            }
        }
        for node in nodes {
            let Some(path) = paths.get(node.file.as_str()) else { continue };
            for token in tokens(&node.name) {
                words.entry(token.key).or_default().insert(path);
            }
            let symbol = (node.kind.clone(), node.name.clone(), (*path).to_owned());
            let known = names.symbols.entry(singular(&node.name)).or_insert_with(|| symbol.clone());
            if symbol.2 < known.2 {
                *known = symbol;
            }
        }
        for (word, found) in words {
            let path = by_name.get(&word).copied().or_else(|| found.first().copied()).unwrap_or_default().to_owned();
            names.words.insert(word, Place { files: found.len(), path });
        }
        names
    }

    pub fn is_empty(&self) -> bool {
        self.files == 0
    }

    /// What the code says about a word, as the start of its meaning.
    fn start(&self, word: &str) -> String {
        if let Some((kind, name, path)) = self.symbols.get(&singular(word)) {
            let kind = if kind.trim().is_empty() { "see" } else { kind };
            return format!("{kind} {name} in {}", path.replace('\\', "/"));
        }
        let last = tokens(word).pop().map(|token| token.key).unwrap_or_default();
        self.words
            .get(&singular(word))
            .or_else(|| self.words.get(&last).filter(|_| word.contains(['-', '_'])))
            .map(|place| format!("see {}", place.path.replace('\\', "/")))
            .unwrap_or_default()
    }
}

/// A word an agent may not know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guess {
    /// As the draft has it.
    pub word: String,
    pub why: String,
    /// Where the code has it, to begin the meaning with.
    pub start: String,
}

/// Words in the draft that look like the project's own and are not in the list, in the order they come.
pub fn guesses(draft: &str, list: &List, names: &Names) -> Vec<Guess> {
    let split = Split::of(draft);
    let mut found: Vec<Guess> = Vec::new();
    let mut seen: FxHashSet<String> = FxHashSet::default();
    let mut starts = true;
    for piece in [split.before, split.after].into_iter().flat_map(str::split_whitespace) {
        let first =
            std::mem::replace(&mut starts, piece.ends_with(['.', '?', '!', ':']) || piece.starts_with(['-', '#', '*']));
        // A path or address explains itself.
        if piece.contains(['/', '\\', '@']) {
            continue;
        }
        let word = piece.trim_matches(|c: char| !c.is_alphanumeric());
        let word = word.strip_suffix("'s").or_else(|| word.strip_suffix("\u{2019}s")).unwrap_or(word);
        let odd = |c: char| !c.is_alphanumeric() && c != '_' && c != '-';
        let count = word.chars().count();
        if !(2..=40).contains(&count) || word.contains(odd) || !word.contains(char::is_alphabetic) {
            continue;
        }
        let key = singular(word);
        if seen.contains(&key) || list.terms.iter().any(|term| term.goes_by(word)) {
            continue;
        }
        let Some(why) = why(word, first, names) else { continue };
        seen.insert(key);
        found.push(Guess { word: shown(word), why, start: names.start(word) });
        if found.len() == GUESSES {
            break;
        }
    }
    found
}

/// A plain word is listed as one thing: "berths" as berth.
fn shown(word: &str) -> String {
    let plain = word.chars().all(char::is_lowercase);
    if plain { singular(word) } else { word.to_owned() }
}

fn why(word: &str, first: bool, names: &Names) -> Option<String> {
    let key = singular(word);
    if let Some((_, _, path)) = names.symbols.get(&key).filter(|_| !GENERAL_WORDS.contains(&key)) {
        return Some(format!("A name in {}", path.rsplit(['/', '\\']).next().unwrap_or(path)));
    }
    let short = singular_end(word);
    let letters = short.chars().filter(|c| c.is_alphabetic()).count();
    if letters >= 2 && !has_lower(short) && !word.contains(['_', '-']) && word.chars().count() <= 7 {
        return (!KNOWN_SHORT.contains(short) && !KNOWN_SHORT.contains(word)).then(|| "A short form".into());
    }
    let parts = tokens(word);
    if parts.len() > 1 && !word.contains('-') {
        return Some("Written like a name from the code".into());
    }
    // Every part of "rate-limit" is a common word, and so is the whole.
    if parts.iter().all(|part| GENERAL_WORDS.contains(&part.key)) {
        return None;
    }
    if let Some(place) =
        parts.iter().filter_map(|part| names.words.get(&part.key).filter(|_| !GENERAL_WORDS.contains(&part.key))).next()
        && key.chars().count() > 2
        && place.files as f32 <= (names.files as f32 * EVERYWHERE).max(3.0)
    {
        let files = if place.files == 1 { "1 file".to_owned() } else { format!("{} files", place.files) };
        return Some(format!("In the names of {files}"));
    }
    (!first && word.chars().next().is_some_and(char::is_uppercase) && word.chars().count() > 2)
        .then(|| "Written like a name".into())
}
