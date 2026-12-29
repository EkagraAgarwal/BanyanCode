//! Splits what people and agents write into sentences and words that can be compared.

use rustc_hash::FxHashSet;

/// Stands for a character inside a quotation: someone else's words.
const QUOTED: char = '\u{1}';

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    /// Lower case, without the punctuation around it.
    pub text: String,
    /// As written, without the punctuation around it.
    pub raw: String,
    /// Inside backticks.
    pub code: bool,
    /// Followed by a comma, colon, bracket or dash.
    pub pause: bool,
    /// Followed by a semicolon or dash, which starts a new thought.
    pub stop: bool,
    /// Where it starts and ends in the sentence, in characters.
    pub from: usize,
    pub to: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sentence {
    pub text: String,
    pub words: Vec<Word>,
    pub question: bool,
}

impl Sentence {
    pub fn slice(&self, from: usize, to: usize) -> String {
        let text: String = self.text.chars().skip(from).take(to.saturating_sub(from)).collect();
        text.trim_matches(|c: char| c.is_whitespace() || c == ',' || c == ';').to_owned()
    }
}

/// Sections of an answer that talk about work still to come.
const AHEAD: &[&str] = &["plan", "next", "todo", "remaining", "suggest", "follow-up", "proposal", "option", "later"];

/// The sentences of a Markdown text. Code blocks, tables, headings and quoted lines are left out,
/// and so are sections about future work. `open` text is still being written, so its unfinished
/// last sentence is left out too.
pub fn sentences(text: &str, open: bool) -> Vec<Sentence> {
    let mut found = Vec::new();
    let mut paragraph = String::new();
    let (mut fenced, mut ahead) = (false, false);
    let mut flush = |paragraph: &mut String, unfinished: bool| {
        split(&std::mem::take(paragraph), unfinished, &mut found);
    };
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            flush(&mut paragraph, false);
            continue;
        }
        if fenced {
            continue;
        }
        if line.starts_with('#') {
            flush(&mut paragraph, false);
            let heading = line.to_lowercase();
            ahead = AHEAD.iter().any(|word| heading.contains(word));
            continue;
        }
        if line.is_empty() || line.starts_with('>') || line.starts_with('|') {
            flush(&mut paragraph, false);
            continue;
        }
        if ahead {
            continue;
        }
        let item = bullet(line);
        if item.is_some() {
            flush(&mut paragraph, false);
        }
        let line = item.unwrap_or(line);
        if line.starts_with("[ ]") {
            continue;
        }
        if !paragraph.is_empty() {
            paragraph.push(' ');
        }
        paragraph.push_str(&line.trim_start_matches("[x]").trim_start().replace("**", "").replace("__", ""));
    }
    flush(&mut paragraph, open);
    found
}

fn bullet(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).or_else(|| line.strip_prefix("• "));
    rest.or_else(|| {
        let digits = line.trim_start_matches(|c: char| c.is_ascii_digit());
        (digits.len() < line.len()).then(|| digits.strip_prefix(". ").or_else(|| digits.strip_prefix(") "))).flatten()
    })
    .map(str::trim_start)
}

fn split(paragraph: &str, unfinished: bool, found: &mut Vec<Sentence>) {
    let chars: Vec<char> = paragraph.replace(['\u{2019}', '\u{2018}'], "'").chars().collect();
    let masked = mask(&chars);
    let mut from = 0;
    for ix in 0..chars.len() {
        let ends = matches!(masked[ix], '.' | '!' | '?')
            && chars.get(ix + 1).is_none_or(|next| next.is_whitespace())
            && !(masked[ix] == '.' && short_form(&chars[from..ix]));
        if ends {
            push(&chars[from..=ix], &masked[from..=ix], found);
            from = ix + 1;
        }
    }
    if !unfinished {
        push(&chars[from..], &masked[from..], found);
    }
}

fn short_form(before: &[char]) -> bool {
    let last: String = before.iter().rev().take_while(|c| !c.is_whitespace()).collect();
    let last: String = last.chars().rev().collect::<String>().to_lowercase();
    ["e.g", "i.e", "vs", "etc", "approx", "cf", "(e.g", "(i.e"].contains(&last.as_str())
}

/// The same text with everything between double quotes blanked out.
fn mask(chars: &[char]) -> Vec<char> {
    let mut masked = chars.to_vec();
    let mut ix = 0;
    while ix < chars.len() {
        let close = match chars[ix] {
            '"' => '"',
            '\u{201c}' => '\u{201d}',
            _ => {
                ix += 1;
                continue;
            }
        };
        let Some(end) = chars[ix + 1..].iter().position(|c| *c == close).map(|at| ix + 1 + at) else { break };
        masked[ix..=end].fill(QUOTED);
        ix = end + 1;
    }
    masked
}

fn push(chars: &[char], masked: &[char], found: &mut Vec<Sentence>) {
    let lead = chars.iter().take_while(|c| c.is_whitespace()).count();
    let (chars, masked) = (&chars[lead..], &masked[lead..]);
    let text: String = chars.iter().collect::<String>().trim_end().to_owned();
    if text.is_empty() {
        return;
    }
    let words = words(masked);
    if words.is_empty() {
        return;
    }
    found.push(Sentence { question: text.ends_with('?'), text, words });
}

fn words(chars: &[char]) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    let mut code = false;
    let mut ix = 0;
    while ix < chars.len() {
        if chars[ix].is_whitespace() {
            ix += 1;
            continue;
        }
        let end = chars[ix..].iter().position(|c| c.is_whitespace()).map_or(chars.len(), |at| ix + at);
        let token = &chars[ix..end];
        let ticks = token.iter().filter(|c| **c == '`').count();
        let inside = code || ticks > 0;
        if ticks % 2 == 1 {
            code = !code;
        }
        if !token.contains(&QUOTED) {
            let kept = |c: &char| c.is_alphanumeric() || *c == '_';
            let opens = |c: &char| kept(c) || matches!(c, '.' | '/' | '@' | '$');
            if let (Some(first), Some(last)) = (token.iter().position(opens), token.iter().rposition(kept)) {
                let first = first.min(last);
                let raw: String = token[first..=last].iter().collect();
                let after = &token[last + 1..];
                words.push(Word {
                    text: raw.to_lowercase(),
                    raw,
                    code: inside,
                    pause: after.iter().any(|c| matches!(c, ',' | ':' | ';' | ')' | '\u{2014}')),
                    stop: after.iter().any(|c| matches!(c, ';' | '\u{2014}')),
                    from: ix + first,
                    to: ix + last + 1,
                });
            } else if token.iter().all(|c| matches!(c, '-' | '\u{2013}' | '\u{2014}'))
                && let Some(last) = words.last_mut()
            {
                (last.pause, last.stop) = (true, true);
            }
        }
        ix = end;
    }
    words
}

const EXTENSIONS: &[&str] = &[
    "ts", "tsx", "js", "jsx", "mjs", "cjs", "rs", "py", "go", "rb", "java", "kt", "swift", "c", "h", "cc", "cpp",
    "hpp", "cs", "php", "vue", "svelte", "css", "scss", "html", "md", "mdx", "txt", "json", "jsonc", "toml", "yaml",
    "yml", "lock", "sql", "prisma", "graphql", "proto", "sh", "ps1", "env", "xml", "gradle", "snap", "lua", "zig",
];
const LIBRARIES: &[&str] =
    &["node.js", "next.js", "vue.js", "react.js", "express.js", "three.js", "d3.js", "nuxt.js", "deno.js", "p5.js"];

/// The file a word names, without a line number after it.
pub fn file(word: &Word) -> Option<String> {
    let mut name = word.raw.as_str();
    while let Some((start, line)) = name.rsplit_once(':') {
        if line.is_empty() || !line.chars().all(|c| c.is_ascii_digit() || c == '-') {
            break;
        }
        name = start;
    }
    if name.contains("://") || name.starts_with('@') || LIBRARIES.contains(&word.text.as_str()) {
        return None;
    }
    let last = name.rsplit(['/', '\\']).next()?;
    let (stem, extension) = last.rsplit_once('.')?;
    let known = EXTENSIONS.contains(&extension.to_lowercase().as_str());
    let hidden = stem.is_empty() && name == last;
    (known && !hidden && !name.contains('(')).then(|| name.replace('\\', "/").trim_start_matches("./").to_owned())
}

/// Words that say nothing about the subject.
const COMMON: &[&str] = &[
    "a", "about", "above", "after", "again", "all", "also", "an", "and", "any", "are", "as", "at", "be", "because",
    "been", "before", "below", "between", "both", "but", "by", "can", "could", "did", "do", "does", "down", "during",
    "each", "every", "first", "for", "from", "has", "have", "how", "if", "in", "into", "is", "it", "its", "just",
    "like", "may", "more", "most", "new", "no", "not", "now", "of", "off", "on", "once", "one", "only", "onto", "or",
    "other", "our", "out", "over", "own", "per", "same", "should", "small", "so", "some", "still", "such", "than",
    "that", "the", "their", "them", "then", "there", "these", "they", "thing", "this", "those", "through", "to", "too",
    "two", "under", "until", "up", "use", "used", "uses", "using", "was", "we", "were", "what", "when", "where",
    "which", "while", "who", "why", "will", "with", "without", "would", "yet", "you", "your", "i", "me", "my",
    "please", "place", "way", "work", "works", "working", "make", "need", "needs", "want", "wants", "instead",
    "around", "case", "code", "file", "files", "src", "const", "let", "return", "export", "function", "async", "await",
    "import", "string", "true", "false", "null", "enough", "whole", "full", "well", "good", "last", "next",
];

pub fn common(word: &str) -> bool {
    word.chars().count() < 3 || COMMON.contains(&word)
}

/// The meaningful words of a text, with `camelCase`, `snake_case` and paths taken apart.
pub fn bag(text: &str) -> FxHashSet<String> {
    let mut bag = FxHashSet::default();
    let mut word = String::new();
    let mut lower = false;
    let mut close = |word: &mut String| {
        let word = std::mem::take(word).to_lowercase();
        if !common(&word) && !word.chars().all(|c| c.is_ascii_digit()) {
            bag.insert(word);
        }
    };
    for c in text.chars() {
        if !c.is_alphanumeric() || (c.is_uppercase() && lower) {
            close(&mut word);
        }
        if c.is_alphanumeric() {
            word.push(c);
        }
        lower = c.is_lowercase() || c.is_ascii_digit();
    }
    close(&mut word);
    bag
}

/// Whether two words are forms of one: "sign" and "signed", "registration" and "register".
pub fn alike(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let size = short.chars().count();
    if size >= 4 && long.starts_with(short) {
        return true;
    }
    let shared = short.chars().zip(long.chars()).take_while(|(a, b)| a == b).count();
    shared >= 5 && shared * 10 >= size * 7
}

/// Words of `wanted` that also stand in `bag`, in some form.
pub fn shared<'a>(wanted: &'a FxHashSet<String>, bag: &FxHashSet<String>) -> Vec<&'a str> {
    let mut found: Vec<&str> = wanted
        .iter()
        .filter(|word| bag.contains(*word) || bag.iter().any(|other| alike(word, other)))
        .map(String::as_str)
        .collect();
    found.sort_unstable();
    found
}

/// "7", "seven".
pub fn number(word: &str) -> Option<u32> {
    const NAMES: &[&str] = &[
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
        "twenty",
    ];
    word.replace(',', "")
        .parse()
        .ok()
        .or_else(|| NAMES.iter().position(|name| *name == word).and_then(|ix| u32::try_from(ix).ok()))
}
