//! Which files, symbols, agents and sessions fit what was typed, best first. No UI, no clock and no I/O.
//!
//! Matches fall into tiers far enough apart that a recent file wins a near tie but never a clearly
//! better match: the exact name, its start, the start of a later word, chunks of several words or
//! initials, the middle of a word, the folders, and scattered letters last.

use std::sync::atomic::{AtomicBool, Ordering};

use banyan_client::Millis;
use nucleo_matcher::{Config, Matcher, Utf32Str};
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    File,
    Symbol,
    Agent,
    Session,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::File, Self::Symbol, Self::Agent, Self::Session];

    /// Typed first, it leaves only this kind.
    pub fn prefix(self) -> char {
        match self {
            Self::File => '/',
            Self::Symbol => '#',
            Self::Agent => '@',
            Self::Session => '>',
        }
    }

    pub fn plural(self) -> &'static str {
        match self {
            Self::File => "Files",
            Self::Symbol => "Symbols",
            Self::Agent => "Agents",
            Self::Session => "Sessions",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub kind: Option<Kind>,
    pub text: String,
    /// From `berth.ts:42`.
    pub line: Option<u32>,
}

impl Query {
    pub fn parse(typed: &str) -> Self {
        let typed = typed.trim();
        let kind = Kind::ALL.into_iter().find(|kind| typed.starts_with(kind.prefix()));
        let mut text = if kind.is_some() { typed[1..].trim() } else { typed };
        let mut line = None;
        // `berth.ts:42:7` carries a column too, so the leftmost number is the line.
        while let Some((before, number)) = text.rsplit_once(':') {
            if !number.chars().all(|c| c.is_ascii_digit()) || before.is_empty() {
                break;
            }
            line = number.parse().ok().filter(|line| *line > 0).or(line);
            text = before;
        }
        Self { kind, text: text.trim().replace('\\', "/"), line }
    }

    /// The same search with another kind picked out.
    pub fn with_kind(typed: &str, kind: Option<Kind>) -> String {
        let typed = typed.trim();
        let rest = typed.strip_prefix(Kind::ALL.map(Kind::prefix)).unwrap_or(typed).trim_start();
        kind.map_or_else(|| rest.to_owned(), |kind| format!("{}{rest}", kind.prefix()))
    }
}

/// Something to go to, with only what ranking needs.
#[derive(Clone, Debug)]
pub struct Item {
    pub kind: Kind,
    /// Matched first: the file name, the symbol or the title.
    pub name: String,
    /// Matched second: the folder, the symbol's file or the kind of agent.
    pub place: String,
    /// Orders equals before anything is typed. Higher comes first.
    pub weight: i32,
    /// Symbols of the same file share a group, so one file cannot fill the list.
    pub group: u32,
    /// Which letters appear, so most items are turned down without a look at their text.
    letters: u64,
    name_letters: u64,
}

impl Item {
    pub fn new(kind: Kind, name: impl Into<String>, place: impl Into<String>) -> Self {
        let (name, place) = (name.into(), place.into());
        let name_letters = letters_of(name.chars());
        let letters = name_letters | letters_of(place.chars());
        Self { kind, name, place, weight: 0, group: 0, letters, name_letters }
    }

    pub fn file(path: &str) -> Self {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        Self::new(Kind::File, name, folder)
    }
}

fn letters_of(text: impl Iterator<Item = char>) -> u64 {
    text.fold(0, |set, letter| {
        let bit = match lower(letter) {
            letter @ 'a'..='z' => letter as u32 - 'a' as u32,
            digit @ '0'..='9' => 26 + digit as u32 - '0' as u32,
            other if other.is_alphanumeric() => 36 + other as u32 % 24,
            // Separators may be left out or typed differently, so they never rule anything out.
            _ => return set,
        };
        set | 1 << bit
    })
}

fn lower(letter: char) -> char {
    if letter.is_ascii() { letter.to_ascii_lowercase() } else { letter.to_lowercase().next().unwrap_or(letter) }
}

/// How much an agent's work on a file lifts it. Halves every two hours.
pub fn touched(edited: bool, age: Millis) -> i32 {
    const HALF: Millis = 2.0 * 3_600_000.0;
    let full = if edited { 90.0 } else { 50.0 };
    (full * 0.5_f64.powf(age.max(0.0) / HALF)) as i32
}

/// How much having been opened here lifts something: often counts, lately counts more.
pub fn opened(times: &[Millis], now: Millis) -> i32 {
    const HALF: Millis = 3.0 * 86_400_000.0;
    let visits: f64 = times.iter().map(|at| 0.5_f64.powf((now - at).max(0.0) / HALF)).sum();
    (100.0 * (1.0 - 0.6_f64.powf(visits))) as i32
}

/// Below the gap between the tiers that matter: a lift settles near ties.
const MOST_LIFT: i32 = 140;
const EXACT: i32 = 1000;
const PREFIX: i32 = 850;
/// The whole name of a folder, which brings what is in it.
const FOLDER: i32 = 780;
const WORD: i32 = 700;
const MIDDLE: i32 = 400;
/// Only letters scattered over a name or a path score less.
const LOOSE: i32 = 280;
/// What a symbol must reach on a one or two letter search.
const SHORT_SYMBOL: i32 = 600;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub ix: u32,
    pub score: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ranked {
    pub hits: Vec<Hit>,
    /// Matches of each kind, in the order of [`Kind::ALL`], whichever kind is picked out.
    pub counts: [usize; 4],
}

/// Everything there is to go to. The code part is large and shared; the rest changes all the time.
#[derive(Clone, Default)]
pub struct Corpus {
    pub code: std::sync::Arc<Vec<Item>>,
    pub rest: Vec<Item>,
    /// By index, code first. Most things have none.
    pub lifts: FxHashMap<u32, i32>,
}

impl Corpus {
    pub fn len(&self) -> usize {
        self.code.len() + self.rest.len()
    }

    pub fn get(&self, ix: u32) -> Option<&Item> {
        let ix = ix as usize;
        self.code.get(ix).or_else(|| self.rest.get(ix - self.code.len()))
    }

    /// The best `limit` matches. None when `stop` was raised, because the user typed on.
    pub fn rank(&self, query: &Query, limit: usize, stop: &AtomicBool) -> Option<Ranked> {
        let mut scorer = Scorer::new(query);
        // Scattered letters help with a slip of the finger. Next to a real match they are noise.
        let (mut ranked, mut loose) = (Ranked::default(), Ranked::default());
        for (ix, item) in self.code.iter().chain(&self.rest).enumerate() {
            if ix % 2048 == 0 && stop.load(Ordering::Relaxed) {
                return None;
            }
            let Some(mut score) = scorer.score(item) else { continue };
            let list = if scorer.loose { &mut loose } else { &mut ranked };
            list.counts[item.kind as usize] += 1;
            if query.kind.is_some_and(|kind| kind != item.kind) {
                continue;
            }
            score += self.lifts.get(&(ix as u32)).copied().unwrap_or(0).min(MOST_LIFT);
            list.hits.push(Hit { ix: ix as u32, score });
        }
        if ranked.counts == [0; 4] {
            ranked = loose;
        }
        let weight = |hit: &Hit| self.get(hit.ix).map_or(0, |item| item.weight);
        let order = |a: &Hit, b: &Hit| {
            b.score.cmp(&a.score).then_with(|| weight(b).cmp(&weight(a))).then_with(|| a.ix.cmp(&b.ix))
        };
        // Mixed lists drop most symbols of a file below, so more than the limit has to be in order.
        let sorted = if query.kind.is_some() { limit } else { limit * 12 };
        if ranked.hits.len() > sorted {
            ranked.hits.select_nth_unstable_by(sorted, order);
            ranked.hits.truncate(sorted);
        }
        ranked.hits.sort_unstable_by(order);
        if query.kind.is_none() {
            self.thin_symbols(&mut ranked.hits, scorer.short);
        }
        ranked.hits.truncate(limit);
        Some(ranked)
    }

    /// Next to files, agents and sessions, one file shows its three best symbols, and a short search
    /// shows five symbols in all.
    fn thin_symbols(&self, hits: &mut Vec<Hit>, short: bool) {
        let mut shown: FxHashMap<u32, usize> = FxHashMap::default();
        let mut total = 0;
        hits.retain(|hit| {
            let Some(item) = self.get(hit.ix).filter(|item| item.kind == Kind::Symbol) else { return true };
            let of_file = shown.entry(item.group).or_default();
            *of_file += 1;
            total += 1;
            *of_file <= 3 && (!short || total <= 5)
        });
    }
}

struct Word {
    /// Lower case, as typed.
    raw: Vec<char>,
    /// Letters and digits only.
    bare: Vec<char>,
    typed: Vec<char>,
    cased: bool,
    letters: u64,
}

impl Word {
    fn new(text: &str) -> Self {
        let typed: Vec<char> = text.chars().filter(|c| c.is_alphanumeric()).collect();
        Self {
            raw: text.chars().map(lower).collect(),
            bare: typed.iter().copied().map(lower).collect(),
            cased: typed.iter().any(|c| c.is_uppercase()),
            letters: letters_of(typed.iter().copied()),
            typed,
        }
    }
}

#[derive(Clone, Copy)]
struct Letter {
    own: char,
    low: char,
    /// The first letter of a word: after a separator, or a capital inside a name.
    start: bool,
    word: bool,
}

/// Scores items against one query, keeping its buffers between them.
pub struct Scorer {
    words: Vec<Word>,
    /// All words as one, for `berth search` against `berth-search.ts`.
    joined: Option<Word>,
    /// The parts of `auth/pas`, each a search of its own. `auth/` ends in a folder.
    parts: Vec<Word>,
    in_folder: bool,
    needs: u64,
    kind: Option<Kind>,
    /// One word only, so there is no other word to match the name.
    single: bool,
    short: bool,
    pathlike: bool,
    /// Part of the last score came from scattered letters.
    loose: bool,
    text: Letters,
    matcher: Matcher,
    haystack: Vec<char>,
}

#[derive(Default)]
struct Letters {
    all: Vec<Letter>,
    /// Positions the last match used.
    trail: Vec<u32>,
    steps: usize,
}

/// Where a match sits, as character positions, for highlighting.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    pub name: Vec<u32>,
    pub place: Vec<u32>,
}

impl Scorer {
    pub fn new(query: &Query) -> Self {
        let text = query.text.as_str();
        let slashed = text.contains('/');
        let words: Vec<Word> = if slashed { Vec::new() } else { text.split_whitespace().map(Word::new).collect() };
        let parts: Vec<Word> = if slashed {
            text.split('/').map(str::trim).filter(|p| !p.is_empty()).map(Word::new).collect()
        } else {
            vec![]
        };
        let letters = text.chars().filter(|c| c.is_alphanumeric()).count();
        Self {
            joined: (words.len() > 1).then(|| Word::new(&text.split_whitespace().collect::<String>())),
            in_folder: text.ends_with('/'),
            needs: letters_of(text.chars()),
            kind: query.kind,
            single: words.len() == 1,
            short: letters <= 2,
            pathlike: slashed || text.contains('.'),
            loose: false,
            words,
            parts,
            text: Letters::default(),
            matcher: Matcher::new(Config::DEFAULT.match_paths()),
            haystack: Vec::new(),
        }
    }

    pub fn marks(&mut self, item: &Item) -> Marks {
        let mut marks = Marks::default();
        self.fit(item, &mut Some(&mut marks));
        for list in [&mut marks.name, &mut marks.place] {
            list.sort_unstable();
            list.dedup();
        }
        marks
    }

    /// None when it does not match. Everything matches an empty query.
    pub fn score(&mut self, item: &Item) -> Option<i32> {
        if self.needs & !item.letters != 0 {
            return None;
        }
        if self.words.is_empty() && self.parts.is_empty() {
            return Some(0);
        }
        let score = self.fit(item, &mut None)?;
        let mixed = self.kind.is_none();
        let kind = match item.kind {
            Kind::File => 60,
            Kind::Symbol if mixed && self.short => {
                if score < SHORT_SYMBOL {
                    return None;
                }
                -300
            }
            // A path or a file ending asks for a file.
            Kind::Symbol | Kind::Session | Kind::Agent if self.pathlike => -150,
            Kind::Session => 10,
            Kind::Symbol | Kind::Agent => 0,
        };
        Some(score + kind)
    }

    fn fit(&mut self, item: &Item, marks: &mut Option<&mut Marks>) -> Option<i32> {
        self.loose = false;
        if !self.parts.is_empty() {
            return self.fit_path(item, marks);
        }
        let words = std::mem::take(&mut self.words);
        let mut sum = 0;
        let mut named = false;
        let mut fits = true;
        for word in &words {
            // `payments` means the folder src/payments more than the letters of payment-methods.ts.
            let of_folder = item.kind == Kind::File
                && item.place.split('/').any(|part| part.chars().map(lower).eq(word.raw.iter().copied()));
            let in_name = self.in_name(item, word, &mut if of_folder { None } else { marks.as_deref_mut() });
            let in_name = in_name.filter(|score| !of_folder || *score >= FOLDER);
            if of_folder && in_name.is_some() && marks.is_some() {
                self.in_name(item, word, marks);
            }
            let found = in_name.or_else(|| self.in_place(item, word, marks));
            named |= in_name.is_some();
            let Some(found) = found else {
                fits = false;
                break;
            };
            self.loose |= found < LOOSE;
            sum += found;
        }
        let apart = fits.then(|| sum / words.len().max(1) as i32);
        self.words = words;
        let apart = apart.filter(|_| named || item.kind != Kind::Symbol || self.kind.is_some());
        let Some(joined) = self.joined.take() else { return apart };
        // The marks of the separate words already cover the same letters.
        let together = self.in_name(item, &joined, &mut if apart.is_none() { marks.take() } else { None });
        self.joined = Some(joined);
        if together > apart {
            self.loose = together.is_some_and(|score| score < LOOSE);
        }
        apart.max(together)
    }

    fn in_name(&mut self, item: &Item, word: &Word, marks: &mut Option<&mut Marks>) -> Option<i32> {
        if word.letters & !item.name_letters != 0 {
            return None;
        }
        self.text.read(&item.name);
        let length = self.text.all.len();
        let stem = if item.kind == Kind::File { stem_end(&item.name) } else { length };
        let scattered = |this: &mut Self| {
            let quality = this.scattered(&item.name, word, 3)?;
            (quality >= 0.6).then_some(80 + (170.0 * quality) as i32)
        };
        let mut score = self.text.fit(word, stem).or_else(|| scattered(self))?;
        score -= (length.saturating_sub(word.raw.len()) as i32).min(60) / 2;
        if word.cased && self.text.same_case(word) {
            score += if item.kind == Kind::Symbol { 65 } else { 25 };
        }
        if let Some(marks) = marks {
            marks.name.extend(&self.text.trail);
        }
        Some(score)
    }

    /// A folder, or letters spread over the folders and the name.
    fn in_place(&mut self, item: &Item, word: &Word, marks: &mut Option<&mut Marks>) -> Option<i32> {
        // In a mixed list the folder brings its files, not every symbol in them.
        let alone = self.kind.is_none() && item.kind == Kind::Symbol && self.single;
        if item.place.is_empty() || alone {
            return None;
        }
        let mut best: Option<i32> = None;
        let mut trail = Vec::new();
        let mut from = 0;
        for part in item.place.split('/') {
            self.text.read(part);
            let length = self.text.all.len();
            let fit = self.text.fit(word, length).filter(|fit| *fit >= MIDDLE - 40);
            let score = fit.map(|fit| if fit >= EXACT - 20 { FOLDER } else { fit / 2 });
            if let Some(score) = score.filter(|score| best.is_none_or(|best| *score >= best)) {
                best = Some(score);
                trail = self.text.trail.iter().map(|at| at + from).collect();
            }
            from += length as u32 + 1;
        }
        if best.is_none() && word.bare.len() >= 3 {
            let whole = format!("{}/{}", item.place, item.name);
            self.text.read(&whole);
            let length = self.text.all.len();
            // Chunks that start words, such as `authses` for src/auth/session.ts.
            // A path has many words, so single letters spread over it would fit almost anything.
            best =
                self.text.chunks(word, length).map(|_| 330).filter(|_| (self.text.breaks() + 1) * 2 < word.bare.len());
            if best.is_none() {
                let quality = self.scattered(&whole, word, 4)?;
                best = (quality >= 0.62).then_some((120.0 * quality) as i32);
            }
            trail = self.text.trail.clone();
        }
        let place = item.place.chars().count() as u32;
        if let (Some(marks), true) = (marks, best.is_some()) {
            marks.place.extend(trail.iter().filter(|at| **at < place));
            marks.name.extend(trail.iter().filter(|at| **at > place).map(|at| at - place - 1));
        }
        best
    }

    /// `auth/pas`: the last part is the name, the others are folders above it, in order.
    fn fit_path(&mut self, item: &Item, marks: &mut Option<&mut Marks>) -> Option<i32> {
        let parts = std::mem::take(&mut self.parts);
        let found = self.fit_parts(item, &parts, marks);
        self.parts = parts;
        found
    }

    fn fit_parts(&mut self, item: &Item, parts: &[Word], marks: &mut Option<&mut Marks>) -> Option<i32> {
        let (last, folders) =
            if self.in_folder { (None, parts) } else { parts.split_last().map(|(l, f)| (Some(l), f))? };
        let mut own = Marks::default();
        let mut score = match last {
            Some(last) => {
                let score = self.in_name(item, last, &mut Some(&mut own))?;
                self.loose = score < LOOSE;
                score
            }
            None => WORD,
        };
        let segments: Vec<&str> = item.place.split('/').collect();
        let mut above = segments.len();
        for folder in folders.iter().rev() {
            let mut found = None;
            for (skipped, ix) in (0..above).rev().enumerate() {
                self.text.read(segments[ix]);
                let length = self.text.all.len();
                let Some(fit) = self.text.fit(folder, length).filter(|fit| *fit >= MIDDLE) else { continue };
                let from: usize = segments[..ix].iter().map(|part| part.chars().count() + 1).sum();
                own.place.extend(self.text.trail.iter().map(|at| at + from as u32));
                found = Some((ix, (EXACT - fit) / 8 + skipped as i32 * 20));
                break;
            }
            let (ix, cost) = found?;
            above = ix;
            score -= cost;
        }
        if let Some(marks) = marks {
            marks.name.append(&mut own.name);
            marks.place.append(&mut own.place);
        }
        Some(score.max(1))
    }

    /// How close scattered letters are to a perfect run, 0 to 1.
    fn scattered(&mut self, text: &str, word: &Word, least: usize) -> Option<f32> {
        if word.bare.len() < least {
            return None;
        }
        let needle: String = word.bare.iter().collect();
        let mut buffer = Vec::new();
        self.text.trail.clear();
        // The matcher ignores the case of the text, never of the needle, which is lower case already.
        let score = self.matcher.fuzzy_indices(
            Utf32Str::new(text, &mut self.haystack),
            Utf32Str::new(&needle, &mut buffer),
            &mut self.text.trail,
        )?;
        let perfect = word.bare.len() * 16 + (word.bare.len() + 1) * 8;
        Some((f32::from(score) / perfect as f32).min(1.0))
    }
}

/// Where the name ends and its endings begin: `session` in `session.spec.ts`.
fn stem_end(name: &str) -> usize {
    let first = usize::from(name.starts_with('.'));
    let dot = name.chars().skip(first).position(|c| c == '.');
    dot.map_or_else(|| name.chars().count(), |at| at + first)
}

impl Letters {
    fn read(&mut self, text: &str) {
        self.all.clear();
        let mut chars = text.chars().peekable();
        let mut before: Option<char> = None;
        while let Some(own) = chars.next() {
            let word = own.is_alphanumeric();
            let start = word
                && before.is_none_or(|before| {
                    let next_low = chars.peek().is_some_and(|next| next.is_lowercase());
                    !before.is_alphanumeric() || own.is_uppercase() && (!before.is_uppercase() || next_low)
                });
            self.all.push(Letter { own, low: lower(own), start, word });
            before = Some(own);
        }
    }

    /// The best tier short of scattered letters.
    fn fit(&mut self, word: &Word, stem: usize) -> Option<i32> {
        self.trail.clear();
        let length = word.raw.len();
        let is = |from: usize, all: &[Letter]| {
            all[from..].len() >= length && word.raw.iter().zip(&all[from..]).all(|(a, b)| *a == b.low)
        };
        if (length == stem || length == self.all.len()) && is(0, &self.all) {
            self.trail.extend(0..length as u32);
            return Some(EXACT);
        }
        if let Some(score) = self.chunks(word, stem) {
            return Some(score);
        }
        if length < 2 {
            return None;
        }
        let at = (0..self.all.len().saturating_sub(length - 1)).find(|&from| is(from, &self.all))?;
        self.trail.clear();
        self.trail.extend((at..at + length).map(|at| at as u32));
        Some(MIDDLE - (at as i32).min(40))
    }

    /// Matches made of pieces that each start a word: `berth`, `bersea`, `bs`.
    fn chunks(&mut self, word: &Word, stem: usize) -> Option<i32> {
        let first = *word.bare.first()?;
        let mut best: Option<i32> = None;
        let mut kept = Vec::new();
        for at in 0..self.all.len() {
            if !self.all[at].start || self.all[at].low != first {
                continue;
            }
            self.trail.clear();
            self.steps = 0;
            if !self.walk(at, &word.bare) {
                continue;
            }
            let mut score = self.judge(stem);
            // `payments` starts PaymentService only by running on into its second word.
            let whole = score >= EXACT - 20 || word.cased || word.raw.len() != word.bare.len();
            if !whole && score >= WORD && self.runs_on() {
                score -= 90;
            }
            if best.is_none_or(|best| score > best) {
                best = Some(score);
                std::mem::swap(&mut kept, &mut self.trail);
            }
            if best.is_some_and(|best| best >= PREFIX) {
                break;
            }
        }
        self.trail = kept;
        best
    }

    /// Lays the needle down from the word that starts at `at`, taking as much of each word as fits.
    fn walk(&mut self, at: usize, needle: &[char]) -> bool {
        self.steps += 1;
        // Repeated letters could branch for ever on a long title.
        if self.steps > 64 {
            return false;
        }
        let from = self.trail.len();
        let mut ix = at;
        for &letter in needle {
            while self.all.get(ix).is_some_and(|known| !known.word) {
                ix += 1;
            }
            if self.all.get(ix).is_none_or(|known| known.low != letter) {
                break;
            }
            self.trail.push(ix as u32);
            ix += 1;
        }
        let most = self.trail.len() - from;
        if most == needle.len() {
            return true;
        }
        for taken in (1..=most).rev() {
            self.trail.truncate(from + taken);
            let after = self.trail[from + taken - 1] as usize + 1;
            for next in after..self.all.len() {
                if self.all[next].start && self.all[next].low == needle[taken] && self.walk(next, &needle[taken..]) {
                    return true;
                }
            }
        }
        self.trail.truncate(from);
        false
    }

    /// How often the match jumps over letters.
    fn breaks(&self) -> usize {
        let apart = |pair: &&[u32]| self.all[pair[0] as usize + 1..pair[1] as usize].iter().any(|letter| letter.word);
        self.trail.windows(2).filter(apart).count()
    }

    /// Whether an unbroken match goes on into another word.
    fn runs_on(&self) -> bool {
        self.breaks() == 0 && self.trail.iter().skip(1).any(|at| self.all[*at as usize].start)
    }

    fn judge(&self, stem: usize) -> i32 {
        let (Some(&first), Some(&last)) = (self.trail.first(), self.trail.last()) else { return 0 };
        let (first, last) = (first as usize, last as usize);
        let leads = !self.all[..first].iter().any(|letter| letter.word);
        let breaks = self.breaks();
        let after = self.all.get(last + 1);
        let whole = after.is_none_or(|next| next.start || !next.word);
        if breaks == 0 {
            // Nothing but separators was left out.
            if leads && !self.all[(last + 1).min(stem)..stem].iter().any(|letter| letter.word) {
                return EXACT - 20;
            }
            return if leads { PREFIX } else { WORD } + if whole { 30 } else { 0 };
        }
        let words = |from: usize, to: usize| self.all[from..to].iter().filter(|letter| letter.start).count();
        let used = self.trail.iter().filter(|at| self.all[**at as usize].start).count();
        let skipped = words(first, last + 1).saturating_sub(used) as i32;
        let initials = breaks + 1 == self.trail.len();
        if initials && leads && skipped == 0 {
            return if used == words(0, stem.max(last + 1)) { WORD + 40 } else { 640 };
        }
        let base = if leads { 660 } else { 540 };
        (base - 40 * skipped - 40 * i32::from(initials)).max(MIDDLE + 10)
    }

    fn same_case(&self, word: &Word) -> bool {
        self.trail
            .iter()
            .filter(|at| self.all[**at as usize].word)
            .map(|at| self.all[*at as usize].own)
            .eq(word.typed.iter().copied())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Instant;

    use banyan_client::demo;

    use super::*;

    fn harbor() -> Corpus {
        let seed = demo::seed(1.0e12);
        let mut code: Vec<Item> = seed.files.iter().map(|file| Item::file(&file.path)).collect();
        for node in &seed.nodes {
            let file = seed.files.iter().position(|file| file.id == node.file).unwrap();
            let mut item = Item::new(Kind::Symbol, &node.name, &seed.files[file].path);
            item.group = file as u32;
            code.push(item);
        }
        let rest = seed
            .sessions
            .iter()
            .map(|session| {
                let title = session.title.as_deref().unwrap_or_default();
                match session.parent {
                    Some(_) => Item::new(Kind::Agent, title, session.agent.as_deref().unwrap_or_default()),
                    None => Item::new(Kind::Session, title, "harbor"),
                }
            })
            .collect();
        Corpus { code: Arc::new(code), rest, lifts: FxHashMap::default() }
    }

    fn found(corpus: &Corpus, typed: &str) -> Vec<String> {
        let ranked = corpus.rank(&Query::parse(typed), 60, &AtomicBool::new(false)).unwrap();
        ranked
            .hits
            .iter()
            .map(|hit| {
                let item = corpus.get(hit.ix).unwrap();
                let sign = item.kind.prefix();
                if item.kind == Kind::File {
                    format!("{}/{}", item.place, item.name)
                } else {
                    format!("{sign}{}", item.name)
                }
            })
            .collect()
    }

    #[test]
    fn realistic_searches_put_the_right_thing_first() {
        let corpus = harbor();
        let mut wrong = Vec::new();
        for (typed, first) in [
            ("session", "src/auth/session.ts"),
            ("session.spec", "test/auth/session.spec.ts"),
            ("test/session", "test/auth/session.spec.ts"),
            ("middleware", "src/http/middleware.ts"),
            ("berth.ts", "src/berths/berth-types.ts"),
            ("berthsearch", "src/berths/berth-search.ts"),
            ("berth search", "src/berths/berth-search.ts"),
            ("berth_search", "src/berths/berth-search.ts"),
            ("bs", "src/berths/berth-search.ts"),
            ("bersea", "src/berths/berth-search.ts"),
            ("auth/pas", "src/auth/passkey-routes.ts"),
            ("src/auth/pasrou", "src/auth/passkey-routes.ts"),
            ("berths/avail", "src/berths/availability.ts"),
            ("search", "src/search/search-index.ts"),
            ("payments", "test/http/payments-api.spec.ts"),
            ("coder", "@Server: passkey registration and login routes"),
            ("rout", "src/http/router.ts"),
            ("err", "src/lib/errors.ts"),
            ("stripe", "src/payments/stripe-webhooks.ts"),
            ("webhook", "src/jobs/webhook-retry.ts"),
            ("csv", "src/reports/export-csv.ts"),
            ("bookings/", "src/bookings/booking-service.ts"),
            ("BerthSearch", "#BerthSearch"),
            ("PasskeyRoutesRepository", "#PasskeyRoutesRepository"),
            ("#berthsearch", "#BerthSearch"),
            ("@coder", "@Server: passkey registration and login routes"),
            ("@review", "@Review the passkey change"),
            ("cookie reads", "@Find every place that reads the session cookie"),
            ("fix race", ">Fix berth availability race on weekend pricing"),
            (">csv", ">Add CSV export for marina occupancy reports"),
            ("slow berth", ">Investigate slow berth search queries"),
        ] {
            let found = found(&corpus, typed);
            if found.first().map(String::as_str) != Some(first) {
                wrong.push(format!("{typed}: wanted {first}, got {:?}", &found[..found.len().min(6)]));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert!(found(&corpus, "zzzqx").is_empty());
    }

    #[test]
    fn a_short_search_is_not_all_symbols() {
        let corpus = harbor();
        for typed in ["b", "se", "re", "pa"] {
            let found = found(&corpus, typed);
            assert!(!found[0].starts_with('#'), "{typed}: {found:?}");
            assert!(found.iter().filter(|name| name.starts_with('#')).count() <= 5, "{typed}: {found:?}");
        }
        let files = found(&corpus, "/b");
        assert!(!files.is_empty() && files.iter().all(|name| name.contains('/')));
    }

    #[test]
    fn scattered_letters_only_show_when_nothing_fits_better() {
        let corpus = harbor();
        let services = found(&corpus, "#sessionserv");
        assert!(
            !services.is_empty() && services.iter().all(|name| name.to_lowercase().contains("session")),
            "{services:?}"
        );
        assert_eq!(found(&corpus, "slow berth"), [">Investigate slow berth search queries"]);
        assert_eq!(found(&corpus, "midlware")[0], "src/http/middleware.ts");
        assert_eq!(found(&corpus, "sesion")[0], "src/auth/session.ts");
    }

    #[test]
    fn the_name_of_a_folder_brings_its_files() {
        let found = found(&harbor(), "payments");
        let files = found.iter().take(12).filter(|name| name.starts_with("src/payments/")).count();
        assert_eq!(files, 8, "{found:?}");
    }

    #[test]
    fn one_file_does_not_fill_a_mixed_list_with_its_symbols() {
        let corpus = harbor();
        let symbols = found(&corpus, "berth-search").iter().filter(|name| name.starts_with('#')).count();
        assert!((1..=3).contains(&symbols), "{symbols}");
        assert!(found(&corpus, "#berth-search").len() > 3);
    }

    #[test]
    fn a_lift_settles_near_ties_only() {
        let mut corpus = harbor();
        let at = |corpus: &Corpus, name: &str| corpus.code.iter().position(|item| item.name == name).unwrap() as u32;
        let login = at(&corpus, "password-login.ts");
        corpus.lifts.insert(login, touched(true, 0.0) + opened(&[0.0; 9], 0.0));
        assert_eq!(found(&corpus, "auth/pas")[0], "src/auth/password-login.ts");
        assert_eq!(found(&corpus, "passkey-routes")[0], "src/auth/passkey-routes.ts");
        assert_eq!(found(&corpus, "session")[0], "src/auth/session.ts");
    }

    #[test]
    fn lifts_fade() {
        const HOUR: f64 = 3_600_000.0;
        assert!(touched(true, 0.0) > touched(false, 0.0));
        assert_eq!(touched(true, 2.0 * HOUR), 45);
        assert_eq!(touched(true, 90.0 * HOUR), 0);
        assert!(opened(&[0.0, 0.0], 0.0) > opened(&[0.0], 0.0));
        assert!(opened(&[0.0], 24.0 * HOUR) > opened(&[0.0], 240.0 * HOUR));
        assert_eq!(opened(&[], 0.0), 0);
    }

    #[test]
    fn reads_what_was_typed() {
        let query = |kind, text: &str, line| Query { kind, text: text.into(), line };
        assert_eq!(Query::parse("  berth.ts:42 "), query(None, "berth.ts", Some(42)));
        assert_eq!(Query::parse("berth.ts:42:7"), query(None, "berth.ts", Some(42)));
        assert_eq!(Query::parse("berth.ts:"), query(None, "berth.ts", None));
        assert_eq!(Query::parse(r"/src\auth"), query(Some(Kind::File), "src/auth", None));
        assert_eq!(Query::parse("# create"), query(Some(Kind::Symbol), "create", None));
        assert_eq!(Query::parse("Server: login"), query(None, "Server: login", None));
        assert_eq!(Query::with_kind("#create", Some(Kind::File)), "/create");
        assert_eq!(Query::with_kind("create", Some(Kind::Agent)), "@create");
        assert_eq!(Query::with_kind(">create", None), "create");
    }

    #[test]
    fn marks_the_letters_that_matched() {
        let marks = |typed: &str, item: &Item| Scorer::new(&Query::parse(typed)).marks(item);
        let file = Item::file("src/auth/passkey-routes.ts");
        assert_eq!(marks("auth/pas", &file), Marks { name: vec![0, 1, 2], place: vec![4, 5, 6, 7] });
        assert_eq!(marks("pr", &file), Marks { name: vec![0, 8], place: vec![] });
        assert_eq!(marks("authpas", &file), Marks { name: vec![0, 1, 2], place: vec![4, 5, 6, 7] });
        let symbol = Item::new(Kind::Symbol, "createSession", "src/auth/session.ts");
        assert_eq!(marks("sess", &symbol).name, [6, 7, 8, 9]);
    }

    #[test]
    fn counts_every_kind_whichever_is_shown() {
        let corpus = harbor();
        let never = AtomicBool::new(false);
        let all = corpus.rank(&Query::parse("berth"), 20, &never).unwrap();
        let files = corpus.rank(&Query::parse("/berth"), 20, &never).unwrap();
        assert!(all.counts[0] > 10 && all.counts[3] > 0);
        assert_eq!(all.counts[0], files.counts[0]);
        assert_eq!(corpus.rank(&Query::parse("berth"), 20, &AtomicBool::new(true)), None);
    }

    /// 20,000 files and 100,000 symbols. Ranking runs off the UI thread, so this only guards against
    /// a slip that makes it many times slower. Run with `--nocapture` to read the times.
    #[test]
    fn a_large_project_ranks_quickly() {
        const WORDS: [&str; 16] = [
            "berth", "search", "session", "auth", "passkey", "route", "booking", "price", "mail", "index", "worker",
            "cache", "marina", "photo", "token", "report",
        ];
        let word = |seed: usize| WORDS[(seed * 7919 / 13 + seed / 31) % WORDS.len()];
        let mut code = Vec::new();
        for ix in 0..20_000 {
            code.push(Item::file(&format!(
                "packages/{}/{}/{}-{}-{ix}.ts",
                word(ix),
                word(ix + 7),
                word(ix + 3),
                word(ix + 11)
            )));
        }
        for ix in 0..100_000 {
            let mut item = Item::new(Kind::Symbol, format!("{}{}{}", word(ix), "Handler", ix % 977), "packages/a/b.ts");
            item.group = (ix / 5) as u32;
            code.push(item);
        }
        let corpus = Corpus { code: Arc::new(code), ..Corpus::default() };
        for typed in ["s", "se", "session", "berth search", "auth/pas", "sesshand12", "wkrcch", "#phot"] {
            let start = Instant::now();
            let ranked = corpus.rank(&Query::parse(typed), 100, &AtomicBool::new(false)).unwrap();
            let took = start.elapsed();
            println!("{typed:>14}: {took:?}, {} hits, {:?}", ranked.hits.len(), ranked.counts);
            assert!(took.as_millis() < 1500, "{typed} took {took:?}");
        }
    }
}
