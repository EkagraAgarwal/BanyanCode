//! Finds where a name is used, by reading words outside strings and comments. It does not know
//! types, so it only counts a place when the file can see the declaration.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use super::lex::{Language, Tokens};
use super::parse::{Arity, Kind, Symbol, arguments, parse};
use crate::git::Git;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UseKind {
    Call,
    Import,
    /// Named without a call: passed along, extended, or used as a type.
    Mention,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Use {
    pub path: String,
    pub line: u32,
    pub kind: UseKind,
    /// The function it is in.
    pub within: Option<String>,
    /// The change also touched this place.
    pub changed: bool,
    /// It surely passes a number of arguments that the function does not take.
    pub misfit: bool,
    /// It uses the name from before a rename.
    pub old_name: bool,
    /// The line itself and a few around it, starting at `first`.
    pub first: u32,
    pub around: Vec<String>,
}

impl Use {
    pub fn code(&self) -> &str {
        self.around.get((self.line - self.first) as usize).map_or("", |line| line.trim())
    }
}

/// A name to look for.
pub struct Wanted {
    pub name: String,
    pub path: String,
    pub language: Language,
    pub kind: Kind,
    pub owner: String,
    pub exported: bool,
    /// Only set when the declaration is the one a plain call reaches.
    pub arity: Option<Arity>,
    /// Bytes of the declaration in its file, where uses do not count.
    pub own: Option<Range<usize>>,
    pub old_name: bool,
}

/// How many places are kept for one name. The count goes on.
const KEPT: usize = 200;
const AROUND: usize = 2;
const LARGEST: u64 = 1_000_000;
const MOST_FILES: usize = 20_000;

#[derive(Default)]
pub struct Found {
    /// For each wanted name its places, and how many there were.
    pub places: Vec<(Vec<Use>, usize)>,
    pub files: usize,
    /// Files that were too many or too large to read.
    pub left_out: usize,
}

pub fn find(git: &Git, wanted: &[Wanted], touched: &HashMap<String, HashSet<u32>>) -> Result<Found, String> {
    let mut found = Found { places: vec![(Vec::new(), 0); wanted.len()], ..Default::default() };
    if wanted.is_empty() {
        return Ok(found);
    }
    let languages: HashSet<Language> = wanted.iter().map(|want| want.language).collect();
    let mut files = git.files()?;
    files.retain(|path| Language::of(path).is_some_and(|language| languages.contains(&language)));
    found.left_out = files.len().saturating_sub(MOST_FILES);
    files.truncate(MOST_FILES);
    let mut names: HashMap<&str, Vec<usize>> = HashMap::new();
    for (ix, want) in wanted.iter().enumerate() {
        names.entry(&want.name).or_default().push(ix);
    }
    let threads = std::thread::available_parallelism().map_or(2, |count| count.get().min(6));
    let part = files.len().div_ceil(threads).max(1);
    let names = &names;
    let answers: Vec<(Vec<(usize, Use)>, usize)> = std::thread::scope(|scope| {
        let jobs: Vec<_> = files
            .chunks(part)
            .map(|paths| {
                scope.spawn(move || {
                    let (mut uses, mut skipped) = (Vec::new(), 0);
                    for path in paths {
                        let small = std::fs::metadata(git.root.join(path)).is_ok_and(|data| data.len() <= LARGEST);
                        let Some(text) = small.then(|| git.file(None, path).ok()).flatten() else {
                            skipped += 1;
                            continue;
                        };
                        in_file(path, &text, wanted, names, touched.get(path), &mut uses);
                    }
                    (uses, skipped)
                })
            })
            .collect();
        jobs.into_iter().filter_map(|job| job.join().ok()).collect()
    });
    found.files = files.len();
    for (uses, skipped) in answers {
        found.left_out += skipped;
        for (ix, place) in uses {
            let (list, count) = &mut found.places[ix];
            *count += 1;
            // Places the change forgot matter most, so they are never the ones cut.
            if list.len() < KEPT || !place.changed {
                list.push(place);
            }
        }
    }
    found.files -= found.left_out.min(found.files);
    Ok(found)
}

struct Import<'a> {
    tokens: Range<usize>,
    words: Vec<&'a str>,
    /// The module in quotes, for scripts.
    from: &'a str,
}

fn imports<'a>(t: &Tokens<'a>) -> Vec<Import<'a>> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < t.len() {
        let start = at;
        at += 1;
        let end = match (t.language, t.word(start)) {
            (Language::Script, Some("import" | "export")) => {
                let list = t.is(at, b'{') || t.is(at, b'*') || t.is_word(at, "type") && t.is(at + 1, b'{');
                if t.is(at, b'(') || t.is(at, b'.') || t.is_word(start, "export") && !list {
                    continue;
                }
                let Some(end) = (at..t.len().min(at + 2_000)).find(|&ix| t.is_text(ix) || t.is(ix, b';')) else {
                    continue;
                };
                // `export { a }` without a module is not an import.
                if t.is_word(start, "export") && !(t.is_text(end) && t.is_word(end - 1, "from")) {
                    continue;
                }
                end + 1
            }
            (Language::Script, Some("require")) if t.is(at, b'(') && t.is_text(at + 1) => {
                let first = (0..=start).rev().find(|&ix| t.fresh(ix)).unwrap_or(start);
                let words = (first..start).filter_map(|ix| t.word(ix)).collect();
                found.push(Import { tokens: first..start, words, from: t.text(at + 1).trim_matches(['"', '\'']) });
                continue;
            }
            (Language::Rust, Some("use")) => (at..t.len()).find(|&ix| t.is(ix, b';')).unwrap_or(t.len()),
            (Language::Python, Some("import" | "from")) if t.fresh(start) => {
                (at..t.len()).find(|&ix| t.fresh(ix)).unwrap_or(t.len())
            }
            _ => continue,
        };
        let from = if t.is_text(end - 1) { t.text(end - 1).trim_matches(['"', '\'']) } else { "" };
        let mut words: Vec<&str> = (at..end).filter_map(|ix| t.word(ix)).collect();
        if (at..end).any(|ix| t.is(ix, b'*')) {
            words.push("*");
        }
        found.push(Import { tokens: start..end, words, from });
        at = end;
    }
    found
}

/// Whether `./session` in one file means the other file.
fn leads_to(from: &str, module: &str, target: &str) -> bool {
    if !module.starts_with('.') {
        return false;
    }
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in module.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            name => parts.push(name),
        }
    }
    let bare = |path: &str| {
        let end = [".d.ts", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"];
        end.iter().find_map(|end| path.strip_suffix(end)).unwrap_or(path).to_owned()
    };
    let (path, target) = (bare(&parts.join("/")), bare(target));
    path == target || format!("{path}/index") == target
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    let name = name.split('.').next().unwrap_or(name);
    // `auth/mod.rs` and `auth/__init__.py` are the module `auth`.
    if matches!(name, "mod" | "__init__") { folder(path).rsplit('/').next().unwrap_or(name) } else { name }
}

struct FileScan<'t, 'a> {
    t: &'t Tokens<'a>,
    path: &'t str,
    imports: Vec<Import<'a>>,
    symbols: &'t [Symbol],
}

fn in_file(
    path: &str,
    text: &str,
    wanted: &[Wanted],
    names: &HashMap<&str, Vec<usize>>,
    touched: Option<&HashSet<u32>>,
    uses: &mut Vec<(usize, Use)>,
) {
    let Some(language) = Language::of(path) else { return };
    // Most files name none of the wanted things, and reading words is much faster than parsing.
    let hit = text
        .split(|letter: char| !(letter.is_alphanumeric() || letter == '_' || letter == '$'))
        .any(|word| names.contains_key(word));
    if !hit {
        return;
    }
    let parsed = parse(text, language);
    let t = &parsed.tokens;
    let scan = FileScan { t, path, imports: imports(t), symbols: &parsed.symbols };
    // `import { a as b }`: calls to `b` are calls to `a`.
    let mut aliases: HashMap<&str, &str> = HashMap::new();
    for import in &scan.imports {
        for ix in import.tokens.clone() {
            if t.is_word(ix + 1, "as")
                && let (Some(name), Some(alias)) = (t.word(ix), t.word(ix + 2))
                && names.contains_key(name)
            {
                aliases.insert(alias, name);
            }
        }
    }
    let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
    let line_of = |byte: usize| starts.partition_point(|&start| start <= byte);
    let lines: Vec<&str> = text.lines().collect();
    for ix in 0..t.len() {
        let Some(word) = t.word(ix) else { continue };
        let name = aliases.get(word).copied().unwrap_or(word);
        let Some(candidates) = names.get(name) else { continue };
        for &want_ix in candidates {
            let want = &wanted[want_ix];
            let Some((kind, open)) = scan.use_of(ix, want) else { continue };
            let line = line_of(t.start(ix));
            let last = open.map_or(line, |open| line_of(t.start(t.pair[open])));
            let first = line.saturating_sub(AROUND).max(1);
            let changed = touched.is_some_and(|touched| (line..=last).any(|line| touched.contains(&(line as u32))));
            let misfit = open.is_some_and(|open| scan.misfit(ix, open, want));
            let within = parsed
                .symbols
                .iter()
                .filter(|symbol| symbol.whole.contains(&t.start(ix)))
                .filter(|symbol| symbol.kind != Kind::Constant || symbol.owner.is_empty())
                .max_by_key(|symbol| symbol.whole.start)
                .map(|symbol| symbol.name.clone());
            let around = lines[first - 1..(line + AROUND).min(lines.len())].iter().map(|&line| line.to_owned());
            uses.push((
                want_ix,
                Use {
                    path: path.to_owned(),
                    line: line as u32,
                    kind,
                    within,
                    changed,
                    misfit,
                    old_name: want.old_name,
                    first: first as u32,
                    around: around.collect(),
                },
            ));
        }
    }
}

impl FileScan<'_, '_> {
    /// What the word at a token is to a declaration, with the bracket of its arguments.
    fn use_of(&self, ix: usize, want: &Wanted) -> Option<(UseKind, Option<usize>)> {
        let t = self.t;
        let at = t.start(ix);
        let here = self.path == want.path;
        if t.language != want.language || self.symbols.iter().any(|symbol| symbol.name_at == at) {
            return None;
        }
        if here && want.own.as_ref().is_some_and(|own| own.contains(&at)) {
            return None;
        }
        let script = want.language == Language::Script;
        // `{ name: value }` names a property.
        let after_opener = ix > 0 && (t.is(ix - 1, b'{') || t.is(ix - 1, b','));
        if script && t.is(ix + 1, b':') && after_opener {
            return None;
        }
        let dotted = ix > 0 && t.is(ix - 1, b'.');
        let coloned = ix > 1 && t.is(ix - 1, b':') && t.is(ix - 2, b':');
        let import = self.imports.iter().find(|import| import.tokens.contains(&ix));
        if want.kind == Kind::Method {
            if !dotted && !coloned || import.is_some() || !want.exported && script && !here {
                return None;
            }
            // `Store::new` is not `Session::new`.
            if let Some(of) = coloned.then(|| t.word(ix.wrapping_sub(3))).flatten()
                && of != "Self"
                && !want.owner.split(|letter: char| !letter.is_alphanumeric() && letter != '_').any(|part| part == of)
            {
                return None;
            }
        } else if !self.sees(want, here, dotted, coloned) {
            return None;
        }
        if import.is_some() {
            return Some((UseKind::Import, None));
        }
        let mut open = t.after_angles(ix + 1);
        if want.language == Language::Rust && t.is(ix + 1, b':') && t.is(ix + 3, b'<') {
            open = t.after_angles(ix + 3);
        } else if want.language == Language::Go && t.is(ix + 1, b'[') && t.is(t.next(ix + 1), b'(') {
            open = t.next(ix + 1);
        } else if t.is(ix + 1, b'!') || t.is(ix + 1, b'?') && t.is(ix + 2, b'.') {
            open = ix + if t.is(ix + 1, b'!') { 2 } else { 3 };
        }
        if t.is(open, b'(') && t.pair[open] < t.len() {
            return Some((UseKind::Call, Some(open)));
        }
        let element = script && ix > 0 && t.is(ix - 1, b'<') && want.kind != Kind::Type && self.path.ends_with('x');
        Some((if element { UseKind::Call } else { UseKind::Mention }, None))
    }

    /// Whether a plain name in this file can mean that declaration.
    fn sees(&self, want: &Wanted, here: bool, dotted: bool, coloned: bool) -> bool {
        let has = |word: &str| self.imports.iter().any(|import| import.words.contains(&word));
        let own = self.symbols.iter().any(|symbol| symbol.parent.is_none() && symbol.name == want.name);
        match want.language {
            Language::Script if dotted => want.exported && !here && has("*"),
            Language::Script => here || want.exported && !own && has(&want.name),
            Language::Rust if dotted => false,
            Language::Rust => here || coloned || !own && (has(&want.name) || has("*")),
            Language::Python if here => !dotted,
            Language::Python if dotted => has(stem(&want.path)),
            Language::Python => !own && has(&want.name),
            Language::Go if folder(self.path) == folder(&want.path) => !dotted,
            Language::Go => dotted && want.exported,
        }
    }

    fn misfit(&self, ix: usize, open: usize, want: &Wanted) -> bool {
        let t = self.t;
        let Some(arity) = want.arity else { return false };
        let plain = ix == 0 || !t.is(ix - 1, b'.') && !t.is(ix - 1, b':');
        let here = self.path == want.path;
        let named = |import: &&Import| import.words.contains(&want.name.as_str());
        let sure = match want.language {
            // JavaScript lets a call pass any number of arguments.
            Language::Script => {
                let typed = |path: &str| [".ts", ".tsx", ".mts", ".cts"].iter().any(|end| path.ends_with(end));
                let leads = |import: &Import| leads_to(self.path, import.from, &want.path);
                typed(self.path) && typed(&want.path) && (here || self.imports.iter().filter(named).any(leads))
            }
            Language::Rust | Language::Python => {
                let module = stem(&want.path);
                here || self.imports.iter().filter(named).any(|import| import.words.contains(&module))
            }
            Language::Go => folder(self.path) == folder(&want.path),
        };
        let Some(count) = (plain && sure).then(|| arguments(t, open)).flatten() else { return false };
        count < arity.least || arity.most.is_some_and(|most| count > most)
    }
}
