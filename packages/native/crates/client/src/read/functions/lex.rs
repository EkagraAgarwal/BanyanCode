//! Cuts source text into words, marks, numbers and strings, and pairs its brackets. Comments are
//! left out, so nothing after this step can take a comment or a string for code.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    /// TypeScript and JavaScript.
    Script,
    Rust,
    Python,
    Go,
}

impl Language {
    pub fn of(path: &str) -> Option<Language> {
        let name = path.rsplit('/').next().unwrap_or(path);
        Some(match name.rsplit_once('.')?.1 {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Self::Script,
            "rs" => Self::Rust,
            "py" | "pyi" => Self::Python,
            "go" => Self::Go,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Word,
    Number,
    /// A string, or the part of a template string up to the next piece of code in it.
    Text,
    Mark(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    /// First on its line. In Python only where a statement can start.
    pub fresh: bool,
}

pub struct Tokens<'a> {
    pub source: &'a str,
    pub language: Language,
    pub list: Vec<Token>,
    /// For a bracket, the index of its partner. An open bracket without one points past the end.
    pub pair: Vec<usize>,
    pub comments: Vec<Range<usize>>,
    /// Every bracket has its partner.
    pub balanced: bool,
}

/// Code inside a string: what ends the string, and how deep the braces in the code are.
struct Hole {
    quote: Quote,
    depth: usize,
}

#[derive(Clone, Copy)]
enum Quote {
    Backtick,
    Python { mark: u8, triple: bool },
}

struct Lexer<'a> {
    text: &'a str,
    bytes: &'a [u8],
    language: Language,
    at: usize,
    list: Vec<Token>,
    comments: Vec<Range<usize>>,
    holes: Vec<Hole>,
}

impl<'a> Tokens<'a> {
    pub fn read(source: &'a str, language: Language) -> Tokens<'a> {
        let mut lexer = Lexer {
            text: source,
            bytes: source.as_bytes(),
            language,
            at: 0,
            list: Vec::new(),
            comments: Vec::new(),
            holes: Vec::new(),
        };
        lexer.run();
        let Lexer { mut list, comments, .. } = lexer;
        let (pair, balanced) = pairs(&list);
        if language == Language::Python {
            only_statements(source, &mut list, &pair);
        }
        Tokens { source, language, list, pair, comments, balanced }
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn text(&self, ix: usize) -> &'a str {
        self.list.get(ix).map_or("", |token| &self.source[token.start..token.end])
    }

    pub fn is(&self, ix: usize, mark: u8) -> bool {
        self.list.get(ix).is_some_and(|token| token.kind == Kind::Mark(mark))
    }

    pub fn word(&self, ix: usize) -> Option<&'a str> {
        self.list.get(ix).filter(|token| token.kind == Kind::Word).map(|token| &self.source[token.start..token.end])
    }

    pub fn is_word(&self, ix: usize, word: &str) -> bool {
        self.word(ix) == Some(word)
    }

    pub fn is_text(&self, ix: usize) -> bool {
        self.list.get(ix).is_some_and(|token| token.kind == Kind::Text)
    }

    pub fn fresh(&self, ix: usize) -> bool {
        self.list.get(ix).is_some_and(|token| token.fresh)
    }

    /// `=>` or `->` that begins at `ix`.
    pub fn arrow(&self, ix: usize, first: u8) -> bool {
        self.is(ix, first) && self.is(ix + 1, b'>') && self.list[ix].end == self.list[ix + 1].start
    }

    /// The token after this one, stepping over a whole bracket.
    pub fn next(&self, ix: usize) -> usize {
        match self.list.get(ix).map(|token| token.kind) {
            Some(Kind::Mark(b'(' | b'[' | b'{')) => self.pair[ix].saturating_add(1).min(self.len()),
            _ => ix + 1,
        }
    }

    /// The token after a list of type parameters that opens at `ix`, or `ix` when none does.
    pub fn after_angles(&self, ix: usize) -> usize {
        if !self.is(ix, b'<') {
            return ix;
        }
        let (mut at, mut depth) = (ix, 0usize);
        while at < self.len() {
            if self.is(at, b'<') {
                depth += 1;
            } else if self.is(at, b'>') && !self.arrow(at - 1, b'=') && !self.arrow(at - 1, b'-') {
                depth -= 1;
                if depth == 0 {
                    return at + 1;
                }
            } else if self.is(at, b';') || self.is(at, b')') || self.is(at, b'}') {
                return ix;
            }
            at = self.next(at);
        }
        ix
    }

    pub fn end(&self, ix: usize) -> usize {
        self.list.get(ix).map_or(self.source.len(), |token| token.end)
    }

    pub fn start(&self, ix: usize) -> usize {
        self.list.get(ix).map_or(self.source.len(), |token| token.start)
    }

    /// The first token that starts at or after a byte.
    pub fn index(&self, byte: usize) -> usize {
        self.list.partition_point(|token| token.start < byte)
    }
}

fn pairs(list: &[Token]) -> (Vec<usize>, bool) {
    let mut pair = vec![usize::MAX; list.len()];
    let mut open: Vec<(usize, u8)> = Vec::new();
    let mut balanced = true;
    for (ix, token) in list.iter().enumerate() {
        let Kind::Mark(mark) = token.kind else { continue };
        let closes = match mark {
            b'(' | b'[' | b'{' => {
                open.push((ix, mark));
                continue;
            }
            b')' => b'(',
            b']' => b'[',
            b'}' => b'{',
            _ => continue,
        };
        let Some(found) = open.iter().rposition(|(_, mark)| *mark == closes) else {
            balanced = false;
            continue;
        };
        balanced &= found + 1 == open.len();
        let start = open[found].0;
        open.truncate(found);
        pair[start] = ix;
        pair[ix] = start;
    }
    (pair, balanced && open.is_empty())
}

/// A line of Python inside brackets or after a backslash belongs to the statement before it.
fn only_statements(source: &str, list: &mut [Token], pair: &[usize]) {
    let mut until = 0;
    for ix in 0..list.len() {
        let joined = ix > 0 && source[list[ix - 1].end..list[ix].start].contains("\\\n");
        if ix < until || joined {
            list[ix].fresh = false;
        }
        if matches!(list[ix].kind, Kind::Mark(b'(' | b'[' | b'{')) && ix >= until {
            until = pair[ix].min(list.len());
            // The closing bracket itself may stand first on its line.
            until = (until + 1).min(list.len());
        }
    }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

impl Lexer<'_> {
    fn peek(&self, by: usize) -> u8 {
        self.bytes.get(self.at + by).copied().unwrap_or(0)
    }

    fn push(&mut self, kind: Kind, start: usize) {
        let from = self.list.last().map_or(0, |token| token.end);
        let fresh = self.list.is_empty() || self.bytes[from..start].contains(&b'\n');
        self.list.push(Token { kind, start, end: self.at, fresh });
    }

    fn run(&mut self) {
        while self.at < self.bytes.len() {
            let start = self.at;
            let byte = self.bytes[start];
            if byte.is_ascii_whitespace() {
                self.at += 1;
                continue;
            }
            if self.comment() || self.string() {
                continue;
            }
            let private = self.language == Language::Script && byte == b'#' && is_word(self.peek(1));
            if byte.is_ascii_digit() {
                self.at += 1;
                while is_word(self.peek(0)) || self.peek(0) == b'.' && self.peek(1).is_ascii_digit() {
                    self.at += 1;
                }
                self.push(Kind::Number, start);
                continue;
            }
            if is_word(byte) || byte == b'$' || private {
                self.at += 1;
                while is_word(self.peek(0)) || self.peek(0) == b'$' {
                    self.at += 1;
                }
                self.push(Kind::Word, start);
                continue;
            }
            self.at += 1;
            if let Some(hole) = self.holes.last_mut() {
                if byte == b'{' {
                    hole.depth += 1;
                } else if byte == b'}' && hole.depth > 0 {
                    hole.depth -= 1;
                } else if byte == b'}' {
                    let quote = hole.quote;
                    self.holes.pop();
                    self.rest_of_string(quote);
                    self.push(Kind::Text, start);
                    continue;
                }
            }
            self.push(Kind::Mark(byte), start);
        }
    }

    fn until_line_end(&mut self) {
        while self.at < self.bytes.len() && self.bytes[self.at] != b'\n' {
            self.at += 1;
        }
    }

    fn comment(&mut self) -> bool {
        let start = self.at;
        let python = self.language == Language::Python;
        match (self.peek(0), self.peek(1)) {
            (b'#', _) if python => self.until_line_end(),
            // A script on Unix may name its program in the first line.
            (b'#', b'!') if start == 0 && self.peek(2) != b'[' => self.until_line_end(),
            (b'/', b'/') if !python => self.until_line_end(),
            (b'/', b'*') if !python => {
                let mut depth = 0;
                while self.at < self.bytes.len() {
                    match (self.peek(0), self.peek(1)) {
                        (b'/', b'*') if depth == 0 || self.language == Language::Rust => {
                            depth += 1;
                            self.at += 2;
                        }
                        (b'*', b'/') => {
                            depth -= 1;
                            self.at += 2;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => self.at += 1,
                    }
                }
                self.at = self.at.min(self.bytes.len());
            }
            _ => return false,
        }
        self.comments.push(start..self.at);
        true
    }

    fn string(&mut self) -> bool {
        match self.language {
            Language::Script => self.script_string(),
            Language::Rust => self.rust_string(),
            Language::Python => self.python_string(),
            Language::Go => match self.peek(0) {
                quote @ (b'"' | b'\'') => self.one_line(quote),
                b'`' => {
                    let start = self.at;
                    self.at = self.text[start + 1..].find('`').map_or(self.bytes.len(), |end| start + end + 2);
                    self.push(Kind::Text, start);
                    true
                }
                _ => false,
            },
        }
    }

    /// A string that ends on its own line, unless the line end is escaped.
    fn one_line(&mut self, quote: u8) -> bool {
        let start = self.at;
        self.skip_plain(quote, false);
        self.push(Kind::Text, start);
        true
    }

    fn skip_plain(&mut self, quote: u8, lines: bool) {
        self.at += 1;
        while self.at < self.bytes.len() {
            let byte = self.bytes[self.at];
            if byte == b'\\' {
                self.at = (self.at + 2).min(self.bytes.len());
                continue;
            }
            if byte == b'\n' && !lines {
                return;
            }
            self.at += 1;
            if byte == quote {
                return;
            }
        }
    }

    fn script_string(&mut self) -> bool {
        let start = self.at;
        let before = self.list.last().copied();
        match self.peek(0) {
            // The apostrophe of a word in JSX text, as in `don't`, does not open a string.
            b'\'' if start > 0 && is_word(self.bytes[start - 1]) && !self.after_keyword() => false,
            quote @ (b'"' | b'\'') => self.one_line(quote),
            b'`' => {
                self.at += 1;
                self.rest_of_string(Quote::Backtick);
                self.push(Kind::Text, start);
                true
            }
            b'/' if self.peek(1) != b'>' => {
                let expression = match before.map(|token| token.kind) {
                    None => true,
                    Some(Kind::Mark(mark)) => !matches!(mark, b')' | b']' | b'}' | b'<' | b'.'),
                    Some(Kind::Word) => self.after_keyword(),
                    _ => false,
                };
                expression && self.pattern()
            }
            _ => false,
        }
    }

    fn after_keyword(&self) -> bool {
        const BEFORE_VALUE: [&str; 14] = [
            "return", "typeof", "case", "in", "of", "delete", "void", "throw", "new", "else", "do", "yield", "await",
            "from",
        ];
        self.list.last().is_some_and(|token| BEFORE_VALUE.contains(&&self.text[token.start..token.end]))
    }

    /// A regular expression. One that does not end on its line was a division after all.
    fn pattern(&mut self) -> bool {
        let start = self.at;
        let (mut at, mut class) = (start + 1, false);
        loop {
            match self.bytes.get(at) {
                None | Some(b'\n') => return false,
                Some(b'\\') => at += 1,
                Some(b'[') => class = true,
                Some(b']') => class = false,
                Some(b'/') if !class => break,
                _ => {}
            }
            at += 1;
        }
        self.at = at + 1;
        while self.peek(0).is_ascii_alphabetic() {
            self.at += 1;
        }
        self.push(Kind::Text, start);
        true
    }

    fn rust_string(&mut self) -> bool {
        let start = self.at;
        if start > 0 && is_word(self.bytes[start - 1]) {
            return false;
        }
        let prefix = match (self.peek(0), self.peek(1)) {
            (b'b' | b'c', b'r') => 2,
            (b'b' | b'c' | b'r', _) => 1,
            _ => 0,
        };
        let raw = prefix > 0 && self.bytes[start + prefix - 1] == b'r';
        let hashes = (0..).take_while(|by| raw && self.peek(prefix + by) == b'#').count();
        let quote = self.peek(prefix + hashes);
        if quote == b'"' && raw {
            let close = format!("\"{}", "#".repeat(hashes));
            let from = start + prefix + hashes + 1;
            self.at = self.text[from..].find(&close).map_or(self.bytes.len(), |end| from + end + close.len());
            self.push(Kind::Text, start);
            return true;
        }
        if quote == b'"' {
            self.at += prefix;
            self.skip_plain(b'"', true);
            self.push(Kind::Text, start);
            return true;
        }
        if quote != b'\'' || raw {
            return false;
        }
        let rest = &self.text[start + prefix + 1..];
        let mut letters = rest.chars();
        // `'a'` is a letter, `'a` is a lifetime.
        let letter = letters.next().is_some_and(|first| first == '\\' || letters.next() == Some('\''));
        self.at += prefix;
        if letter {
            self.skip_plain(b'\'', false);
            self.push(Kind::Text, start);
            return true;
        }
        self.at += 1;
        while is_word(self.peek(0)) {
            self.at += 1;
        }
        self.push(Kind::Word, start);
        true
    }

    fn python_string(&mut self) -> bool {
        let start = self.at;
        if start > 0 && is_word(self.bytes[start - 1]) {
            return false;
        }
        let letters = (0..3).take_while(|&by| b"rRbBuUfFtT".contains(&self.peek(by))).count();
        let mark = self.peek(letters);
        if letters > 2 || !matches!(mark, b'"' | b'\'') {
            return false;
        }
        let prefix = &self.bytes[start..start + letters];
        let format = prefix.iter().any(|byte| b"fFtT".contains(byte));
        self.at += letters;
        let triple = self.peek(1) == mark && self.peek(2) == mark;
        self.at += if triple { 3 } else { 1 };
        self.finish_python(mark, triple, format);
        self.push(Kind::Text, start);
        true
    }

    fn finish_python(&mut self, mark: u8, triple: bool, format: bool) {
        while self.at < self.bytes.len() {
            let byte = self.bytes[self.at];
            if byte == b'\\' {
                self.at = (self.at + 2).min(self.bytes.len());
                continue;
            }
            if byte == b'\n' && !triple {
                return;
            }
            if byte == mark && (!triple || self.peek(1) == mark && self.peek(2) == mark) {
                self.at += if triple { 3 } else { 1 };
                return;
            }
            self.at += 1;
            if format && byte == b'{' {
                if self.peek(0) == b'{' {
                    self.at += 1;
                    continue;
                }
                self.holes.push(Hole { quote: Quote::Python { mark, triple }, depth: 0 });
                return;
            }
        }
    }

    /// Goes on with a string from here to its end, or to the next piece of code in it.
    fn rest_of_string(&mut self, quote: Quote) {
        if let Quote::Python { mark, triple } = quote {
            return self.finish_python(mark, triple, true);
        }
        while self.at < self.bytes.len() {
            let byte = self.bytes[self.at];
            if byte == b'\\' {
                self.at = (self.at + 2).min(self.bytes.len());
                continue;
            }
            self.at += 1;
            if byte == b'`' {
                return;
            }
            if byte == b'$' && self.peek(0) == b'{' {
                self.at += 1;
                self.holes.push(Hole { quote, depth: 0 });
                return;
            }
        }
    }
}
