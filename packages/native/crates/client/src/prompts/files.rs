//! Which files of a project a draft is about. Words are compared with paths and symbol names, and the
//! code graph adds what those files use and what uses them. No model is asked.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use crate::model::{GraphEdge, GraphFile, GraphNode, Message, MessageBody, Part, ToolKind, ToolPart};

/// Files offered for one draft.
const LIMIT: usize = 14;
/// Different words of a draft that count. A pasted log must not outvote the request above it.
const WORDS: usize = 160;
/// Matches whose neighbours are looked at.
const SEEDS: usize = 12;
/// A file must reach this part of the best file's score.
const CUT: f32 = 0.12;
/// A name shared by more files than this does not point at one of them.
const SAME_NAME: usize = 5;
/// Longest path looked for behind an `@`, in characters.
const LONGEST: usize = 260;

/// Says nothing about which file is meant.
const COMMON: &str = "a about above across actually add added adding after again all allow already also always am an \
    and any are around as ask at away back be because been before being below best better between both bring broken \
    but by call can cannot change changed changing check clean code come correctly could create created current \
    currently delete do does doing done down each edit either else end enough ensure etc even every example existing \
    explain few file find first fix fixed folder follow for from full get give go good got had handle happen has have \
    he help her here his how i if implement improve in instead into is issue it its just keep know last let like \
    line little look make many may maybe me mean might more most move much must my need never new next no not nothing \
    now of off ok old on once one only or other our out over own part place please possible problem project properly \
    put rather really refactor remove rename replace right run same see seem set she should show simple small so some \
    something start still stop such support sure take task tell than that the their them then there these they thing \
    think this those through to together too try turn two under until up update us use used using very want \
    was way we well were what when where which while who why will with within without work working would write \
    wrong yes yet you your";

static COMMON_STEMS: LazyLock<FxHashSet<String>> = LazyLock::new(|| COMMON.split_whitespace().map(stem).collect());

/// Names that say nothing by themselves: the folder names such a file.
const HOLLOW: [&str; 6] = ["index", "mod", "main", "lib", "__init__", "init"];

struct Entry {
    path: String,
    size: Option<u64>,
    /// How many words the file's own name has.
    name_words: usize,
    uses: Vec<u32>,
    used_by: Vec<u32>,
    /// The file name without its extension and test marks, when this is a test.
    subject: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Spot {
    Name(u32),
    Folder(u32),
    Symbol(u32),
}

struct Symbol {
    name: String,
    file: u32,
    words: usize,
}

/// A project, ready to be asked. Building it takes a moment, asking it does not.
#[derive(Default)]
pub struct Index {
    files: Vec<Entry>,
    symbols: Vec<Symbol>,
    /// Where each word stands, by its stem.
    words: BTreeMap<String, Vec<Spot>>,
    /// Symbols by their whole name in lower case.
    exact: FxHashMap<String, Vec<u32>>,
    paths: FxHashMap<String, u32>,
    /// Files by the last part of their path, with and without the extension, in lower case.
    by_name: FxHashMap<String, Vec<u32>>,
}

/// What is known about files besides their names. Paths are as the project's files are listed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hints {
    /// Changed in the working tree now.
    pub changed: BTreeSet<String>,
    /// Read by an agent in this session.
    pub read: BTreeSet<String>,
    /// Edited by an agent in this session.
    pub edited: BTreeSet<String>,
    /// Picked by the user, so they stay listed.
    pub ticked: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub path: String,
    /// Plain words on why it is listed.
    pub reason: String,
    pub size: Option<u64>,
    /// The draft already names it with an `@`.
    pub mentioned: bool,
}

#[derive(Default, Clone, Copy)]
struct Link {
    /// Matching files that use this one.
    used_by: u32,
    /// Matching files this one uses.
    uses: u32,
}

#[derive(Default)]
struct Hit {
    named: bool,
    exact: Option<u32>,
    /// The draft's words found in the file's name.
    name: Vec<usize>,
    name_score: f32,
    folder: Vec<usize>,
    folder_score: f32,
    symbol: Option<(u32, f32)>,
    symbols: u32,
}

impl Index {
    pub fn new(files: &[GraphFile], nodes: &[GraphNode], edges: &[GraphEdge]) -> Self {
        let mut index = Self::default();
        let mut by_id: FxHashMap<&str, u32> = FxHashMap::default();
        for file in files {
            let size = file.size.filter(|size| size.is_finite() && *size >= 0.0).map(|size| size as u64);
            if let Some(ix) = index.put(&file.path, size) {
                by_id.insert(&file.id, ix);
            }
        }
        let mut file_of: FxHashMap<&str, u32> = FxHashMap::default();
        for node in nodes {
            let Some(&file) = by_id.get(node.file.as_str()) else { continue };
            file_of.insert(&node.id, file);
            index.put_symbol(&node.name, file);
        }
        let mut joined = FxHashSet::default();
        for edge in edges {
            let (Some(&from), Some(&to)) = (file_of.get(edge.from.as_str()), file_of.get(edge.to.as_str())) else {
                continue;
            };
            if from != to && joined.insert((from, to)) {
                index.files[from as usize].uses.push(to);
                index.files[to as usize].used_by.push(from);
            }
        }
        index
    }

    /// Only file names, for a project whose code graph is not built.
    pub fn names<'a>(paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut index = Self::default();
        for path in paths {
            index.put(path, None);
        }
        index
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    fn put(&mut self, path: &str, size: Option<u64>) -> Option<u32> {
        let path = path.replace('\\', "/");
        if path.is_empty() || self.paths.contains_key(&path) {
            return None;
        }
        let ix = self.files.len() as u32;
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
        let bare = bare(name);
        let subject = subject(name);
        let shown = subject.as_deref().unwrap_or(bare);
        let (folder, own) = match folder.rsplit_once('/').unwrap_or(("", folder)) {
            (above, last) if HOLLOW.contains(&shown) && !last.is_empty() => (above, last),
            _ => (folder, shown),
        };
        let own: BTreeSet<String> = pieces(own).map(|piece| stem(&piece)).collect();
        for word in &own {
            self.words.entry(word.clone()).or_default().push(Spot::Name(ix));
        }
        for word in pieces(folder).map(|piece| stem(&piece)).collect::<BTreeSet<_>>().difference(&own) {
            self.words.entry(word.clone()).or_default().push(Spot::Folder(ix));
        }
        let (whole, short) = (name.to_lowercase(), bare.to_lowercase());
        if short != whole {
            self.by_name.entry(short).or_default().push(ix);
        }
        self.by_name.entry(whole).or_default().push(ix);
        let name_words = own.len().max(1);
        self.paths.insert(path.clone(), ix);
        self.files.push(Entry { path, size, name_words, uses: vec![], used_by: vec![], subject });
        Some(ix)
    }

    fn put_symbol(&mut self, name: &str, file: u32) {
        let words: BTreeSet<String> = pieces(name).map(|piece| stem(&piece)).collect();
        if words.is_empty() {
            return;
        }
        let ix = self.symbols.len() as u32;
        self.exact.entry(name.to_lowercase()).or_default().push(ix);
        self.symbols.push(Symbol { name: name.to_owned(), file, words: words.len() });
        for word in words {
            self.words.entry(word).or_default().push(Spot::Symbol(ix));
        }
    }

    /// The draft without its `@path` mentions, and the files they name.
    fn split_mentions(&self, draft: &str) -> (String, BTreeSet<u32>) {
        let (mut text, mut found, mut rest) = (String::with_capacity(draft.len()), BTreeSet::new(), draft);
        while let Some(at) = rest.find('@') {
            text.push_str(&rest[..at]);
            let after = &rest[at + 1..];
            let named = if text.chars().next_back().is_none_or(|c| !c.is_alphanumeric()) {
                self.path_at_start(after)
            } else {
                None
            };
            rest = match named {
                Some((file, length)) => {
                    found.insert(file);
                    text.push(' ');
                    &after[length..]
                }
                None => {
                    text.push('@');
                    after
                }
            };
        }
        text.push_str(rest);
        (text, found)
    }

    /// The longest known path a text starts with, and its length there.
    fn path_at_start(&self, text: &str) -> Option<(u32, usize)> {
        let line = text.lines().next().filter(|line| line.starts_with(in_path))?;
        let ends = line.char_indices().map(|(at, c)| (at, Some(c))).chain([(line.len(), None)]).take(LONGEST);
        let ends: Vec<usize> =
            ends.filter(|(at, c)| *at > 0 && c.is_none_or(|c| !in_path(c) || c == '.')).map(|(at, _)| at).collect();
        ends.into_iter().rev().find_map(|end| {
            let path = line[..end].replace('\\', "/");
            Some((*self.paths.get(path.strip_prefix("./").unwrap_or(&path))?, end))
        })
    }

    /// Files the text names by path or by a name that points at few files.
    fn named(&self, text: &str) -> BTreeSet<u32> {
        let mut found = BTreeSet::new();
        for token in text.split(|c: char| !in_path(c)).take(4000) {
            let token = token.replace('\\', "/").to_lowercase();
            let token = token.trim_matches(['.', '/', '-']);
            let last = token.rsplit('/').next().unwrap_or_default();
            if !token.contains(['.', '/', '-', '_']) {
                continue;
            }
            let Some(files) = self.by_name.get(last) else { continue };
            let fits = files.iter().copied().filter(|&ix| {
                let path = self.files[ix as usize].path.to_lowercase();
                let path = if last.contains('.') { &path } else { without_extension(&path) };
                path.strip_suffix(token).is_some_and(|before| before.is_empty() || before.ends_with('/'))
                    || !token.contains('/')
            });
            let fits: Vec<u32> = fits.collect();
            if fits.len() <= SAME_NAME {
                found.extend(fits);
            }
        }
        found
    }

    /// The places a draft word stands, and whether it is only the start of the word there.
    fn places(&self, stem: &str) -> Vec<(Spot, bool)> {
        let mut places: Vec<(Spot, bool)> =
            self.words.get(stem).into_iter().flatten().map(|spot| (*spot, false)).collect();
        if stem.chars().count() < 4 {
            return places;
        }
        let longer = self.words.range(stem.to_owned()..).skip_while(|(word, _)| *word == stem);
        for (_, spots) in longer.take_while(|(word, _)| word.starts_with(stem)) {
            places.extend(spots.iter().map(|spot| (*spot, true)));
        }
        for (at, _) in stem.char_indices().skip(4) {
            places.extend(self.words.get(&stem[..at]).into_iter().flatten().map(|spot| (*spot, true)));
        }
        places
    }

    fn file_of(&self, spot: Spot) -> u32 {
        match spot {
            Spot::Name(file) | Spot::Folder(file) => file,
            Spot::Symbol(symbol) => self.symbols[symbol as usize].file,
        }
    }

    fn matches(&self, text: &str, words: &[Word]) -> BTreeMap<u32, Hit> {
        let mut hits: BTreeMap<u32, Hit> = BTreeMap::new();
        let mut symbols: BTreeMap<u32, f32> = BTreeMap::new();
        let all = (1.0 + self.files.len() as f32).ln().max(f32::EPSILON);
        for (word_ix, word) in words.iter().enumerate() {
            let places = self.places(&word.stem);
            let common = places.iter().map(|(spot, _)| self.file_of(*spot)).collect::<FxHashSet<_>>().len();
            if common == 0 {
                continue;
            }
            // A word that few files have says more about which one is meant.
            let rare = (1.0 + self.files.len() as f32 / common as f32).ln() / all;
            let mut seen = FxHashSet::default();
            for (spot, partly) in places {
                let worth = if partly { rare * 0.5 } else { rare };
                let hit = hits.entry(self.file_of(spot)).or_default();
                match spot {
                    Spot::Name(file) if seen.insert((0, file)) => {
                        hit.name.push(word_ix);
                        hit.name_score += worth;
                    }
                    Spot::Folder(file) if seen.insert((1, file)) => {
                        hit.folder.push(word_ix);
                        hit.folder_score += worth;
                    }
                    Spot::Symbol(symbol) if seen.insert((2, symbol)) => *symbols.entry(symbol).or_default() += worth,
                    _ => {}
                }
            }
        }
        for (&ix, &sum) in &symbols {
            let symbol = &self.symbols[ix as usize];
            let hit = hits.entry(symbol.file).or_default();
            let score = sum * (0.6 + 0.4 / symbol.words as f32);
            hit.symbols += 1;
            if hit.symbol.is_none_or(|(_, best)| score > best) {
                hit.symbol = Some((ix, score));
            }
        }
        for name in names(text) {
            let Some(found) = self.exact.get(&name) else { continue };
            let files: BTreeSet<u32> = found.iter().map(|&symbol| self.symbols[symbol as usize].file).collect();
            if files.len() <= SAME_NAME {
                for &symbol in found {
                    hits.entry(self.symbols[symbol as usize].file).or_default().exact.get_or_insert(symbol);
                }
            }
        }
        for file in self.named(text) {
            hits.entry(file).or_default().named = true;
        }
        hits
    }

    fn worth(&self, file: u32, hit: &Hit) -> f32 {
        let covered = hit.name.len() as f32 / self.files[file as usize].name_words as f32;
        let symbol = hit.symbol.map_or(0.0, |(_, score)| score);
        (if hit.named { 24.0 } else { 0.0 })
            + (if hit.exact.is_some() { 10.0 } else { 0.0 })
            + 4.0 * hit.name_score * (0.5 + 0.5 * covered.min(1.0))
            + 2.5 * symbol * (1.0 + 0.05 * hit.symbols.saturating_sub(1).min(6) as f32)
            + hit.folder_score
    }

    /// The file a test is about: same name, in the folder most like its own.
    fn tested(&self, test: u32) -> Option<u32> {
        let entry = &self.files[test as usize];
        let subject = entry.subject.as_ref()?.to_lowercase();
        let near = |path: &str| {
            let folders = |path: &str| path.rsplit('/').skip(1).map(str::to_owned).collect::<Vec<_>>();
            folders(path).iter().zip(&folders(&entry.path)).take_while(|(a, b)| a == b).count()
        };
        let same = self.by_name.get(&subject)?.iter().copied();
        same.filter(|&ix| self.files[ix as usize].subject.is_none())
            .max_by_key(|&ix| (near(&self.files[ix as usize].path), std::cmp::Reverse(ix)))
    }

    /// The files that fit a draft, best first. The same input always gives the same list.
    pub fn rank(&self, draft: &str, hints: &Hints) -> Vec<Row> {
        let (text, mentioned) = self.split_mentions(draft);
        let words = words(&text);
        let hits = self.matches(&text, &words);
        let mut scores: BTreeMap<u32, f32> = hits.iter().map(|(&file, hit)| (file, self.worth(file, hit))).collect();
        let asks_for_tests = text.split(|c: char| !c.is_alphanumeric()).any(|word| stem(word) == "test");
        for (&file, score) in &mut scores {
            if self.files[file as usize].subject.is_some() && !asks_for_tests && !hits[&file].named {
                *score *= 0.5;
            }
        }

        let best = scores.values().copied().fold(0.0, f32::max);
        let mut seeds: Vec<(f32, u32)> =
            scores.iter().filter(|(_, score)| **score >= best * 0.4).map(|(&file, &score)| (score, file)).collect();
        seeds.sort_by(|a, b| b.0.total_cmp(&a.0).then(self.path(a.1).cmp(self.path(b.1))));
        seeds.truncate(SEEDS);
        let seeds: BTreeSet<u32> = seeds.into_iter().map(|(_, file)| file).chain(mentioned.iter().copied()).collect();

        let mut links: BTreeMap<u32, Link> = BTreeMap::new();
        for &seed in &seeds {
            for &file in &self.files[seed as usize].uses {
                links.entry(file).or_default().used_by += 1;
            }
            for &file in &self.files[seed as usize].used_by {
                links.entry(file).or_default().uses += 1;
            }
        }
        for (&file, link) in &links {
            // One link to a file that shares no word with the draft is chance.
            if !scores.contains_key(&file) && link.used_by + link.uses < 2 {
                continue;
            }
            let entry = &self.files[file as usize];
            let share = |count: u32, of: usize| count as f32 / (1.0 + of as f32).sqrt();
            *scores.entry(file).or_default() +=
                (share(link.used_by, entry.used_by.len()) * 1.2 + share(link.uses, entry.uses.len()) * 0.8).min(2.0);
        }
        let tests: Vec<(u32, u32)> = (0..self.files.len() as u32)
            .filter(|&file| self.files[file as usize].subject.is_some())
            .filter_map(|file| Some((file, self.tested(file).filter(|subject| seeds.contains(subject))?)))
            .collect();
        for &(test, subject) in &tests {
            let worth = scores.get(&subject).copied().unwrap_or(best) * 0.45;
            let score = scores.entry(test).or_default();
            *score = score.max(worth);
        }
        for (paths, times, plus) in [(&hints.changed, 1.2, 0.5), (&hints.edited, 1.15, 0.4), (&hints.read, 1.08, 0.3)] {
            for file in paths.iter().filter_map(|path| self.paths.get(path)) {
                let score = scores.entry(*file).or_default();
                *score = *score * times + plus;
            }
        }

        let best = scores.values().copied().fold(0.0, f32::max);
        let mut order: Vec<(f32, u32)> = scores.iter().map(|(&file, &score)| (score, file)).collect();
        order.retain(|(score, _)| *score > 0.0 && *score >= best * CUT);
        order.sort_by(|a, b| b.0.total_cmp(&a.0).then(self.path(a.1).cmp(self.path(b.1))));
        order.truncate(LIMIT);
        let mut listed: Vec<u32> = order.into_iter().map(|(_, file)| file).collect();
        let kept = hints.ticked.iter().filter_map(|path| self.paths.get(path)).chain(&mentioned);
        for &file in kept {
            if !listed.contains(&file) {
                listed.push(file);
            }
        }
        listed
            .into_iter()
            .map(|file| {
                let tests = tests.iter().find(|(test, _)| *test == file).map(|(_, subject)| *subject);
                let link = links.get(&file).copied().unwrap_or_default();
                self.row(file, self.reason(file, hits.get(&file), link, tests, seeds.len(), &words, hints), &mentioned)
            })
            .collect()
    }

    fn path(&self, file: u32) -> &str {
        &self.files[file as usize].path
    }

    fn row(&self, file: u32, reason: String, mentioned: &BTreeSet<u32>) -> Row {
        let entry = &self.files[file as usize];
        Row { path: entry.path.clone(), reason, size: entry.size, mentioned: mentioned.contains(&file) }
    }

    #[allow(clippy::too_many_arguments)]
    fn reason(
        &self,
        file: u32,
        hit: Option<&Hit>,
        link: Link,
        tests: Option<u32>,
        matches: usize,
        words: &[Word],
        hints: &Hints,
    ) -> String {
        let said = |found: &[usize]| {
            listing(&found.iter().filter_map(|&ix| Some(words.get(ix)?.raw.as_str())).collect::<Vec<_>>(), 3)
        };
        let mut parts: Vec<String> = Vec::new();
        if let Some(subject) = tests {
            parts.push(format!("Tests {}", file_name(self.path(subject))));
        }
        match hit {
            Some(hit) if hit.named => parts.push("You name this file".into()),
            Some(Hit { exact: Some(symbol), .. }) => {
                parts.push(format!("Has {}, which you name", self.symbols[*symbol as usize].name));
            }
            Some(hit) if tests.is_none() => {
                let symbol = hit.symbol.map(|(ix, score)| (&self.symbols[ix as usize].name, score));
                if !hit.name.is_empty() {
                    parts.push(format!("Named after {}", said(&hit.name)));
                } else if let Some((name, _)) = symbol {
                    parts.push(format!("Has {name}"));
                } else if !hit.folder.is_empty() {
                    parts.push(format!("In the folder for {}", said(&hit.folder)));
                }
            }
            _ => {}
        }
        if tests.is_none() && matches > 1 && parts.len() < 2 {
            if link.used_by > 1 {
                parts.push(format!("Used by {} of these", link.used_by));
            } else if link.uses > 1 {
                parts.push(format!("Uses {} of these", link.uses));
            }
        }
        let path = self.path(file);
        if hints.changed.contains(path) {
            parts.push("Changed now".into());
        }
        if hints.edited.contains(path) {
            parts.push("Edited by an agent here".into());
        } else if hints.read.contains(path) {
            parts.push("Read by an agent here".into());
        }
        if parts.is_empty() {
            parts.push(if hints.ticked.contains(path) { "You ticked it".into() } else { "You mention it".into() });
        }
        parts.join(". ")
    }

    /// The files that use these, so a change to them could break. Those that use most of them come first.
    pub fn callers(&self, changing: &[String], draft: &str) -> Vec<Row> {
        let changing: BTreeSet<u32> = changing.iter().filter_map(|path| self.paths.get(path).copied()).collect();
        let mentioned = self.split_mentions(draft).1;
        let mut callers: BTreeMap<u32, Vec<&str>> = BTreeMap::new();
        for &file in &changing {
            for &caller in self.files[file as usize].used_by.iter().filter(|caller| !changing.contains(caller)) {
                callers.entry(caller).or_default().push(file_name(self.path(file)));
            }
        }
        let mut callers: Vec<_> = callers.into_iter().collect();
        callers.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(self.path(a.0).cmp(self.path(b.0))));
        callers
            .into_iter()
            .map(|(file, used)| self.row(file, format!("Uses {}", listing(&used, 2)), &mentioned))
            .collect()
    }
}

struct Word {
    /// As the draft has it, in lower case.
    raw: String,
    stem: String,
}

/// The draft's words that may point at a file, in order, each once.
fn words(text: &str) -> Vec<Word> {
    let mut seen = FxHashSet::default();
    let mut found = Vec::new();
    for raw in pieces(text) {
        let stem = stem(&raw);
        if stem.chars().count() < 2 || COMMON_STEMS.contains(&stem) || stem == "test" || !seen.insert(stem.clone()) {
            continue;
        }
        found.push(Word { raw, stem });
        if found.len() == WORDS {
            break;
        }
    }
    found
}

/// What to look for by name when there is no code graph, a few words at most.
pub fn search_words(draft: &str) -> Vec<String> {
    let mut words: Vec<Word> = words(draft);
    words.retain(|word| word.raw.chars().count() > 2);
    words.truncate(10);
    words
        .into_iter()
        .map(|word| {
            // The start of a word finds "berth" for "berths". The whole stem may be cut too short to find anything.
            let singular = word.raw.strip_suffix('s').filter(|rest| rest.len() > 3 && !rest.ends_with(['s', 'u', 'i']));
            singular.unwrap_or(&word.raw).to_owned()
        })
        .collect()
}

/// Names in a text that are clearly from code, such as `createSession` or `user_id`, in lower case.
fn names(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|name| name.contains('_') || pieces(name).nth(1).is_some())
        .take(4000)
        .map(str::to_lowercase)
        .collect()
}

/// The words of a text or name in lower case: `HTTPServer_v2` gives http, server, v2.
fn pieces(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .flat_map(|run| {
            let mut words = vec![String::new()];
            let mut chars = run.chars().peekable();
            let mut before: Option<char> = None;
            while let Some(c) = chars.next() {
                let starts = c.is_uppercase()
                    && before.is_some_and(|before| {
                        !before.is_uppercase() || chars.peek().is_some_and(|next| next.is_lowercase())
                    });
                if starts {
                    words.push(String::new());
                }
                if let Some(word) = words.last_mut() {
                    word.extend(c.to_lowercase());
                }
                before = Some(c);
            }
            words
        })
        .filter(|word| word.chars().count() > 1 && !word.chars().all(|c| c.is_numeric()))
}

/// Cuts the ending of a word, so "expired", "expiry" and "expires" meet. Not for showing.
fn stem(word: &str) -> String {
    let word = word.to_lowercase();
    if !word.is_ascii() {
        return word;
    }
    let long = |rest: &&str| rest.len() > 2 && rest.contains(['a', 'e', 'i', 'o', 'u', 'y']);
    let mut rest = word.as_str();
    if !rest.ends_with("ss") && !rest.ends_with("us") && !rest.ends_with("is") {
        rest = rest.strip_suffix('s').filter(long).unwrap_or(rest);
        if let Some(short) = rest.strip_suffix("ie").filter(long) {
            return short.to_owned();
        }
    }
    let cut = rest.strip_suffix("ing").or_else(|| rest.strip_suffix("ed").filter(|rest| !rest.ends_with('e')));
    if let Some(short) = cut.filter(long) {
        rest = short;
        let mut end = short.bytes().rev();
        if let (Some(a), Some(b)) = (end.next(), end.next())
            && a == b
            && !matches!(a, b'l' | b's' | b'z' | b'e')
        {
            rest = &short[..short.len() - 1];
        }
    }
    rest = rest.strip_suffix('e').filter(long).unwrap_or(rest);
    rest.strip_suffix('y').filter(|rest| rest.len() > 3).unwrap_or(rest).to_owned()
}

fn in_path(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '/' | '\\' | '.' | '-' | '_' | '+' | '$' | '[' | ']' | '~')
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A file name up to its first dot.
fn bare(name: &str) -> &str {
    let dot = name.char_indices().skip(1).find(|(_, c)| *c == '.');
    dot.map_or(name, |(at, _)| &name[..at])
}

fn without_extension(path: &str) -> &str {
    let name = path.len() - file_name(path).len();
    &path[..name + bare(&path[name..]).len()]
}

/// What a test file is a test of, from the ways tests are named.
fn subject(name: &str) -> Option<String> {
    let bare = bare(name);
    let rest = &name[bare.len()..];
    let marked = [".test.", ".spec.", ".e2e."].iter().any(|mark| rest.contains(mark)).then_some(bare);
    let found = marked
        .or_else(|| ["_test", "_spec", "-test", "Test", "Tests", "Spec"].iter().find_map(|end| bare.strip_suffix(end)))
        .or_else(|| bare.strip_prefix("test_"))?;
    (!found.is_empty()).then(|| found.to_owned())
}

/// "a, b and 2 more".
fn listing(items: &[&str], most: usize) -> String {
    let (shown, more) = items.split_at(items.len().min(most));
    match (shown, more.len()) {
        ([], _) => String::new(),
        (shown, 0) => match shown.split_last() {
            Some((last, [])) => (*last).to_owned(),
            Some((last, first)) => format!("{} and {last}", first.join(", ")),
            None => String::new(),
        },
        (shown, more) => format!("{} and {more} more", shown.join(", ")),
    }
}

/// Mentions on one line, as the chat writes them.
pub fn mentions<'a>(paths: impl IntoIterator<Item = &'a str>) -> String {
    paths.into_iter().map(|path| format!("@{path}")).collect::<Vec<_>>().join(" ")
}

/// A path as the project lists it: from its folder, with forward slashes.
pub fn relative(path: &str, directory: &str) -> String {
    let (path, directory) = (path.trim().replace('\\', "/"), directory.replace('\\', "/"));
    let directory = directory.trim_end_matches('/');
    let inside = path
        .get(..directory.len())
        .filter(|start| !directory.is_empty() && start.eq_ignore_ascii_case(directory))
        .and_then(|_| path.get(directory.len()..))
        .and_then(|rest| rest.strip_prefix('/'));
    let path = inside.unwrap_or(&path);
    path.strip_prefix("./").unwrap_or(path).to_owned()
}

/// The files agents read and edited, into `read` and `edited`.
pub fn touched<'a>(messages: impl IntoIterator<Item = &'a Message>, directory: &str, hints: &mut Hints) {
    for message in messages {
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        for part in &assistant.content {
            let Part::Tool(tool) = part else { continue };
            let into = match ToolKind::of(&tool.name) {
                ToolKind::Read => &mut hints.read,
                ToolKind::Edit => &mut hints.edited,
                _ => continue,
            };
            into.extend(paths_of(tool).into_iter().map(|path| relative(path, directory)));
        }
    }
}

fn paths_of(tool: &ToolPart) -> Vec<&str> {
    let mut found = Vec::new();
    for source in [tool.state.input(), tool.state.metadata()].into_iter().flatten() {
        for key in ["path", "filePath", "file_path", "file"] {
            found.extend(source.get(key).and_then(Value::as_str));
        }
        let files = source.get("files").and_then(Value::as_array);
        found.extend(files.into_iter().flatten().filter_map(Value::as_str));
    }
    found.retain(|path| !path.trim().is_empty());
    found
}

/// "12 KB". Files are read whole, so the size says what a mention costs.
pub fn size_label(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} bytes"),
        1000..1_000_000 => format!("{} KB", bytes.div_ceil(1000)),
        _ => format!("{:.1} MB", bytes as f64 / 1_000_000.0),
    }
}
