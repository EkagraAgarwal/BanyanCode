//! A light scanner: words, strings and punctuation of TS/JS, Rust and Python, without comments.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Script,
    Rust,
    Python,
}

impl Lang {
    pub fn of(path: &str) -> Option<Lang> {
        Some(match path.rsplit('/').next()?.rsplit_once('.')?.1 {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Lang::Script,
            "rs" => Lang::Rust,
            "py" => Lang::Python,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Names, keywords and numbers.
    Word,
    /// The inside of a string, or one piece of a template string.
    Str,
    Punct,
}

#[derive(Clone, Copy, Debug)]
pub struct Tok {
    pub kind: Kind,
    pub at: u32,
    pub end: u32,
}

pub struct Code<'a> {
    pub text: &'a str,
    pub toks: Vec<Tok>,
}

pub fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 0x80
}

/// The words of any text, with where they start.
pub fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let bytes = text.as_bytes();
    let mut at = 0;
    std::iter::from_fn(move || {
        while at < bytes.len() && !is_word(bytes[at]) {
            at += 1;
        }
        let start = at;
        while at < bytes.len() && is_word(bytes[at]) {
            at += 1;
        }
        (start < at).then(|| (start, text.get(start..at).unwrap_or_default()))
    })
}

impl<'a> Code<'a> {
    pub fn new(text: &'a str, lang: Lang) -> Self {
        let mut lexer = Lexer { text: text.as_bytes(), at: 0, toks: Vec::new(), templates: Vec::new(), lang };
        lexer.run();
        Self { text, toks: lexer.toks }
    }

    fn slice(&self, ix: usize) -> &'a str {
        self.toks.get(ix).and_then(|tok| self.text.get(tok.at as usize..tok.end as usize)).unwrap_or_default()
    }

    pub fn word(&self, ix: usize) -> Option<&'a str> {
        (self.toks.get(ix)?.kind == Kind::Word).then(|| self.slice(ix))
    }

    pub fn string(&self, ix: usize) -> Option<&'a str> {
        (self.toks.get(ix)?.kind == Kind::Str).then(|| self.slice(ix))
    }

    pub fn punct(&self, ix: usize) -> Option<u8> {
        let tok = self.toks.get(ix)?;
        if tok.kind != Kind::Punct {
            return None;
        }
        self.text.as_bytes().get(tok.at as usize).copied()
    }

    pub fn is(&self, ix: usize, what: &str) -> bool {
        self.toks.get(ix).is_some_and(|tok| tok.kind != Kind::Str) && self.slice(ix) == what
    }

    pub fn before(&self, ix: usize, what: &str) -> bool {
        ix > 0 && self.is(ix - 1, what)
    }

    pub fn at(&self, ix: usize) -> usize {
        self.toks.get(ix).map_or(self.text.len(), |tok| tok.at as usize)
    }

    /// Whether a line break stands between this piece and the one before it.
    pub fn starts_line(&self, ix: usize) -> bool {
        let Some(before) = ix.checked_sub(1).and_then(|ix| self.toks.get(ix)) else { return true };
        self.text.as_bytes().get(before.end as usize..self.at(ix)).is_some_and(|gap| gap.contains(&b'\n'))
    }

    /// Whether the piece stands at the very start of its line.
    pub fn flush(&self, ix: usize) -> bool {
        let at = self.at(ix);
        at == 0 || self.text.as_bytes().get(at - 1) == Some(&b'\n')
    }

    /// The bracket that closes the one at `ix`, or the end.
    pub fn close(&self, ix: usize) -> usize {
        let mut depth = 0usize;
        for at in ix..self.toks.len() {
            match self.punct(at) {
                Some(b'(' | b'[' | b'{') => depth += 1,
                Some(b')' | b']' | b'}') => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return at;
                    }
                }
                _ => {}
            }
        }
        self.toks.len()
    }

    /// Splits what is between two brackets at its own commas. Type arguments count as brackets.
    pub fn split(&self, inside: Range<usize>, types: bool) -> Vec<Range<usize>> {
        let (mut parts, mut start, mut ix, mut angle) = (Vec::new(), inside.start, inside.start, 0usize);
        while ix < inside.end {
            match self.punct(ix) {
                Some(b'(' | b'[' | b'{') => ix = self.close(ix),
                Some(b'<') if types => angle += 1,
                Some(b'>') if types && !self.before(ix, "=") => angle = angle.saturating_sub(1),
                Some(b',') if angle == 0 => {
                    parts.push(start..ix);
                    start = ix + 1;
                }
                _ => {}
            }
            ix += 1;
        }
        parts.push(start..inside.end);
        parts.retain(|part| part.start < part.end);
        parts
    }

    /// Whether a name stands in the code between two places. Text inside strings does not count.
    pub fn has(&self, range: Range<usize>, name: &str) -> bool {
        range.into_iter().any(|ix| self.word(ix) == Some(name))
    }
}

struct Lexer<'a> {
    text: &'a [u8],
    at: usize,
    toks: Vec<Tok>,
    /// Open braces inside each `${` that is still open.
    templates: Vec<usize>,
    lang: Lang,
}

impl Lexer<'_> {
    fn push(&mut self, kind: Kind, at: usize, end: usize) {
        self.toks.push(Tok { kind, at: at as u32, end: end as u32 });
    }

    fn peek(&self, ahead: usize) -> u8 {
        self.text.get(self.at + ahead).copied().unwrap_or(0)
    }

    fn skip_line(&mut self) {
        while self.at < self.text.len() && self.text[self.at] != b'\n' {
            self.at += 1;
        }
    }

    fn run(&mut self) {
        if self.text.starts_with(b"#!") && self.peek(2) != b'[' {
            self.skip_line();
        }
        while self.at < self.text.len() {
            let byte = self.text[self.at];
            let next = self.peek(1);
            match (self.lang, byte) {
                (_, b) if b.is_ascii_whitespace() => self.at += 1,
                (Lang::Python, b'#') => self.skip_line(),
                // Text in JSX may hold an address.
                (Lang::Script, b'/') if next == b'/' && self.at > 0 && self.text[self.at - 1] == b':' => self.at += 2,
                (Lang::Script | Lang::Rust, b'/') if next == b'/' => self.skip_line(),
                (Lang::Script | Lang::Rust, b'/') if next == b'*' => self.block_comment(),
                (Lang::Script, b'/') if self.regex() => {}
                (Lang::Script, b'`') => {
                    self.at += 1;
                    self.template();
                }
                (Lang::Script, b'}') if self.templates.last() == Some(&0) => {
                    self.templates.pop();
                    self.one();
                    self.template();
                }
                (Lang::Python, b'"' | b'\'') if next == byte && self.peek(2) == byte => self.triple(byte),
                (Lang::Rust, b'\'') => self.quote(),
                (Lang::Rust, b'r' | b'b' | b'c') if self.raw() => {}
                (_, b'"') | (Lang::Script | Lang::Python, b'\'') => self.quoted(byte),
                (_, b) if is_word(b) => {
                    let start = self.at;
                    while self.at < self.text.len() && is_word(self.text[self.at]) {
                        self.at += 1;
                    }
                    self.push(Kind::Word, start, self.at);
                }
                _ => {
                    if let Some(open) = self.templates.last_mut() {
                        match byte {
                            b'{' => *open += 1,
                            b'}' => *open = open.saturating_sub(1),
                            _ => {}
                        }
                    }
                    self.one();
                }
            }
        }
    }

    fn one(&mut self) {
        self.push(Kind::Punct, self.at, self.at + 1);
        self.at += 1;
    }

    fn block_comment(&mut self) {
        let mut depth = 0usize;
        while self.at < self.text.len() {
            if self.peek(0) == b'*' && self.peek(1) == b'/' {
                self.at += 2;
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return;
                }
            } else if self.peek(0) == b'/' && self.peek(1) == b'*' && (depth == 0 || self.lang == Lang::Rust) {
                self.at += 2;
                depth += 1;
            } else {
                self.at += 1;
            }
        }
    }

    /// A string on one line. A quote that never closes there is an apostrophe in text, not a string.
    fn quoted(&mut self, quote: u8) {
        let start = self.at + 1;
        let mut at = start;
        while let Some(&byte) = self.text.get(at) {
            match byte {
                b'\\' => at += 1,
                b'\n' if self.lang != Lang::Rust => break,
                _ if byte == quote => {
                    self.push(Kind::Str, start, at);
                    self.at = at + 1;
                    return;
                }
                _ => {}
            }
            at += 1;
        }
        self.at += 1;
    }

    fn triple(&mut self, quote: u8) {
        let start = self.at + 3;
        let mut at = start;
        while at < self.text.len() && !self.text[at..].starts_with(&[quote; 3]) {
            at += if self.text[at] == b'\\' { 2 } else { 1 };
        }
        let end = at.min(self.text.len());
        self.push(Kind::Str, start.min(end), end);
        self.at = (at + 3).min(self.text.len());
    }

    fn template(&mut self) {
        let start = self.at;
        while self.at < self.text.len() {
            match self.text[self.at] {
                b'\\' => self.at += 1,
                b'`' => {
                    self.push(Kind::Str, start, self.at);
                    self.at += 1;
                    return;
                }
                b'$' if self.peek(1) == b'{' => {
                    self.push(Kind::Str, start, self.at);
                    self.push(Kind::Punct, self.at + 1, self.at + 2);
                    self.at += 2;
                    self.templates.push(0);
                    return;
                }
                _ => {}
            }
            self.at += 1;
        }
        self.at = self.text.len();
    }

    /// A character, or a lifetime.
    fn quote(&mut self) {
        let rest = &self.text[self.at + 1..];
        let end = match rest.first() {
            Some(b'\\') => rest.iter().skip(2).position(|&byte| byte == b'\'').map(|at| at + 2),
            Some(_) => {
                rest.iter().take(5).position(|&byte| byte == b'\'').filter(|&at| at == 1 || at > 1 && rest[0] >= 0x80)
            }
            None => None,
        };
        self.at += end.map_or(1, |end| end + 2);
    }

    /// `r"…"`, `r#"…"#`, `b"…"` and the like.
    fn raw(&mut self) -> bool {
        let mut at = self.at;
        while at < self.at + 2 && matches!(self.text.get(at), Some(b'r' | b'b' | b'c')) {
            at += 1;
        }
        let raw = self.text[self.at..at].contains(&b'r');
        let hashes = self.text[at..].iter().take_while(|&&byte| byte == b'#').count();
        if self.text.get(at + hashes) != Some(&b'"') || (hashes > 0 && !raw) {
            return false;
        }
        if !raw {
            self.at = at;
            self.quoted(b'"');
            return true;
        }
        let start = at + hashes + 1;
        let mut end = start;
        let closes = |end: usize| {
            self.text[end] == b'"' && self.text[end + 1..].iter().take(hashes).filter(|&&b| b == b'#').count() == hashes
        };
        while end < self.text.len() && !closes(end) {
            end += 1;
        }
        self.push(Kind::Str, start.min(end), end);
        self.at = (end + 1 + hashes).min(self.text.len());
        true
    }

    /// Skips a regular expression, when a slash starts one here.
    fn regex(&mut self) -> bool {
        let text = |tok: &Tok| &self.text[tok.at as usize..tok.end as usize];
        let starts = self.toks.last().is_none_or(|tok| match tok.kind {
            Kind::Word => matches!(text(tok), b"return" | b"typeof" | b"case" | b"in" | b"of" | b"do" | b"else"),
            Kind::Str => false,
            Kind::Punct => !matches!(text(tok), b")" | b"]" | b"}" | b"<" | b"." | b"\"" | b"'"),
        });
        if !starts || self.peek(1) == b'>' {
            return false;
        }
        let (mut at, mut class) = (self.at + 1, false);
        while let Some(&byte) = self.text.get(at) {
            match byte {
                b'\\' => at += 1,
                b'\n' => return false,
                b'[' => class = true,
                b']' => class = false,
                b'/' if !class => {
                    at += 1;
                    while self.text.get(at).is_some_and(u8::is_ascii_alphabetic) {
                        at += 1;
                    }
                    // Kept as an empty string, so that what follows is not taken for another one.
                    self.push(Kind::Str, at, at);
                    self.at = at;
                    return true;
                }
                _ => {}
            }
            at += 1;
        }
        false
    }
}
