//! Functions, classes, types and headings of a file, read line by line.

use std::collections::HashSet;

use super::fold::{blocks, sections};
use super::scan::{Family, Scan, is_word};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Function,
    Class,
    Type,
    Module,
    Test,
    Heading,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Class => "class",
            Self::Type => "type",
            Self::Module => "module",
            Self::Test => "test",
            Self::Heading => "heading",
        }
    }
}

/// Lines are counted from zero, and `end` belongs to the symbol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: Kind,
    pub line: u32,
    pub end: u32,
    pub depth: u16,
}

/// Longer names, such as the title of a test, are cut.
const NAME: usize = 120;

pub fn outline(text: &str, family: Family) -> Vec<Symbol> {
    find(&Scan::new(text, family), text, family)
}

/// The symbols around a line, from the outside in.
pub fn enclosing(symbols: &[Symbol], line: u32) -> Vec<usize> {
    symbols
        .iter()
        .enumerate()
        .take_while(|(_, symbol)| symbol.line <= line)
        .filter(|(_, symbol)| line <= symbol.end)
        .map(|(ix, _)| ix)
        .collect()
}

pub(super) fn find(scan: &Scan, text: &str, family: Family) -> Vec<Symbol> {
    let mut found = match family {
        Family::Markdown => headings(text),
        Family::Sections => tables(scan, text),
        Family::Css | Family::Json | Family::Plain => return Vec::new(),
        Family::Python | Family::Ruby => indented(scan, text, family),
        _ => Reader { scan, text, bodies: HashSet::new() }.read(family),
    };
    let mut around: Vec<u32> = Vec::new();
    for symbol in &mut found {
        while around.pop_if(|end| *end < symbol.line).is_some() {}
        symbol.depth = around.len().min(u16::MAX as usize) as u16;
        around.push(symbol.end);
    }
    found
}

fn symbol(name: &str, kind: Kind, line: usize, end: usize) -> Symbol {
    let mut name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.chars().count() > NAME {
        name = name.chars().take(NAME).chain(['…']).collect();
    }
    Symbol { name, kind, line: line as u32, end: end.max(line) as u32, depth: 0 }
}

fn headings(text: &str) -> Vec<Symbol> {
    let (headings, _) = sections(text);
    headings
        .iter()
        .map(|heading| {
            let name = if heading.name.is_empty() { "(empty heading)" } else { heading.name };
            symbol(name, Kind::Heading, heading.line, heading.end)
        })
        .collect()
}

/// `[name]` and `[[name]]` in TOML and INI.
fn tables(scan: &Scan, text: &str) -> Vec<Symbol> {
    let mut found: Vec<Symbol> = Vec::new();
    let mut last = 0;
    for line in 0..scan.starts.len() {
        let code = scan.code[scan.starts[line]..scan.line_end(line)].trim_ascii();
        let name = text.get(scan.starts[line]..scan.line_end(line)).unwrap_or_default().trim();
        if !scan.inner[line] && code.starts_with(b"[") && code.ends_with(b"]") {
            if let Some(previous) = found.last_mut() {
                previous.end = last.max(previous.line);
            }
            let name = name.split(" #").next().unwrap_or(name).trim().trim_matches(['[', ']']);
            found.push(symbol(name, Kind::Heading, line, line));
        }
        if !code.is_empty() {
            last = line as u32;
        }
    }
    if let Some(symbol) = found.last_mut() {
        symbol.end = last.max(symbol.line);
    }
    found
}

fn indented(scan: &Scan, text: &str, family: Family) -> Vec<Symbol> {
    let indents = scan.indents();
    let blocks = blocks(&indents);
    let mut found = Vec::new();
    for line in (0..indents.len()).filter(|&line| indents[line].is_some()) {
        let mut words = Words::new(scan, scan.starts[line], scan.line_end(line));
        let mut word = words.word();
        if word == Some(b"async") {
            word = words.word();
        }
        let kind = match word {
            Some(b"def") => Kind::Function,
            Some(b"class") => Kind::Class,
            Some(b"module") if family == Family::Ruby => Kind::Module,
            _ => continue,
        };
        words.skip();
        let from = words.at;
        if words.word().is_none() {
            continue;
        }
        while family == Family::Ruby && matches!(words.peek(), Some(b'.' | b':' | b'?' | b'!')) {
            words.at += 1;
            words.word();
        }
        let mut end = blocks.binary_search_by_key(&line, |block| block.0).map_or(line, |ix| blocks[ix].1);
        if family == Family::Ruby {
            let next = (end + 1..indents.len()).find(|&next| indents[next].is_some());
            end = next
                .filter(|&next| scan.code[scan.starts[next]..].trim_ascii_start().starts_with(b"end"))
                .unwrap_or(end);
        }
        found.push(symbol(text.get(from..words.at).unwrap_or_default(), kind, line, end));
    }
    found
}

/// Steps through the words of one line.
struct Words<'a> {
    code: &'a [u8],
    at: usize,
    end: usize,
}

impl<'a> Words<'a> {
    fn new(scan: &'a Scan, at: usize, end: usize) -> Self {
        Self { code: &scan.code, at, end }
    }

    fn skip(&mut self) {
        while self.at < self.end && self.code[self.at].is_ascii_whitespace() {
            self.at += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.code.get(self.at..self.end)?.first().copied()
    }

    fn next_sign(&mut self) -> Option<u8> {
        self.skip();
        self.peek()
    }

    fn word(&mut self) -> Option<&'a [u8]> {
        self.skip();
        let from = self.at;
        while self.at < self.end && is_word(self.code[self.at]) {
            self.at += 1;
        }
        (self.at > from).then(|| &self.code[from..self.at])
    }
}

const SCRIPT_MARKS: &[&[u8]] = &[
    b"export",
    b"default",
    b"declare",
    b"async",
    b"abstract",
    b"public",
    b"private",
    b"protected",
    b"static",
    b"readonly",
    b"override",
    b"get",
    b"set",
    b"accessor",
];
const RUST_MARKS: &[&[u8]] = &[b"pub", b"async", b"unsafe", b"const", b"extern", b"default", b"safe"];
const CONTROL: &[&[u8]] = &[
    b"if",
    b"for",
    b"while",
    b"switch",
    b"catch",
    b"return",
    b"else",
    b"do",
    b"new",
    b"throw",
    b"with",
    b"foreach",
    b"using",
    b"lock",
    b"synchronized",
    b"when",
    b"guard",
    b"match",
    b"try",
    b"function",
    b"await",
    b"typeof",
    b"super",
    b"case",
    b"delete",
    b"in",
    b"sizeof",
    b"defined",
    b"elseif",
    b"repeat",
    b"unless",
    b"until",
];

struct Reader<'a> {
    scan: &'a Scan,
    text: &'a str,
    /// Where the bodies of classes open. Only there does `name(...) {` declare something.
    bodies: HashSet<usize>,
}

impl Reader<'_> {
    fn read(mut self, family: Family) -> Vec<Symbol> {
        let mut found = Vec::new();
        let parents = self.parents();
        for line in 0..self.scan.starts.len() {
            let (start, end) = (self.scan.starts[line], self.scan.line_end(line));
            let words = Words::new(self.scan, start, end);
            let parent = parents[line];
            let symbol = match family {
                Family::Script => self.script(words, parent),
                Family::Rust => self.rust(words, parent),
                Family::Go => self.go(words, parent),
                Family::Shell => self.shell(words),
                _ => self.braces(words, parent),
            };
            let Some(Found { name, kind, end, body }) = symbol else { continue };
            if let Some(body) = body.filter(|_| matches!(kind, Kind::Class | Kind::Module)) {
                self.bodies.insert(body);
            }
            found.push(super::outline::symbol(&name, kind, line, self.scan.line(end)));
        }
        found
    }

    /// The innermost bracket each line starts in.
    fn parents(&self) -> Vec<Option<usize>> {
        let mut around: Vec<(usize, usize)> = Vec::new();
        let mut pairs = self.scan.pairs.iter().copied().peekable();
        self.scan
            .starts
            .iter()
            .map(|&start| {
                while let Some(pair) = pairs.next_if(|pair| pair.0 < start) {
                    while around.pop_if(|(_, close)| *close < pair.0).is_some() {}
                    around.push(pair);
                }
                while around.pop_if(|(_, close)| *close < start).is_some() {}
                around.last().map(|pair| pair.0)
            })
            .collect()
    }

    fn name(&self, from: usize, to: usize) -> String {
        self.text.get(from..to).unwrap_or_default().to_owned()
    }

    fn after_space(&self, from: usize) -> usize {
        let code = &self.scan.code;
        code[from.min(code.len())..].iter().position(|c| !c.is_ascii_whitespace()).map_or(code.len(), |ix| from + ix)
    }

    fn sign(&self, at: usize) -> u8 {
        self.scan.code.get(at).copied().unwrap_or(0)
    }

    /// Where a declaration ends, and where its body opens if it has one.
    fn body(&self, from: usize, indent: usize) -> (usize, Option<usize>) {
        let code = &self.scan.code;
        let mut at = from;
        while at < code.len() {
            match code[at] {
                b';' => return (at, None),
                b'}' | b')' | b']' => return (at.saturating_sub(1), None),
                b'(' | b'[' => match self.scan.close(at) {
                    Some(close) => at = close,
                    None => return (at, None),
                },
                b'{' => {
                    let Some(close) = self.scan.close(at) else { return (code.len(), Some(at)) };
                    let mut next = close + 1;
                    while matches!(code.get(next), Some(b' ' | b'\t')) {
                        next += 1;
                    }
                    // `f(): { a: number } {` and `<T = {}>` have braces before the body.
                    if !matches!(code.get(next), Some(b'{' | b'>' | b'|' | b'&' | b'[' | b',')) {
                        return (close, Some(at));
                    }
                    at = close;
                }
                b'\n' => {
                    let next = self.after_space(at);
                    let line = self.scan.line(next);
                    let deeper = next - self.scan.starts[line] > indent;
                    let goes_on = b"{)]}|&.?:=+,>".contains(&self.sign(next)) || code[next..].starts_with(b"where");
                    if !deeper && !goes_on {
                        return (at.saturating_sub(1), None);
                    }
                }
                _ => {}
            }
            at += 1;
        }
        (code.len().saturating_sub(1), None)
    }

    fn found(&self, name: String, kind: Kind, words: &Words, start: usize) -> Found {
        let line = self.scan.starts[self.scan.line(start)];
        let (end, body) = self.body(words.at, self.after_space(line) - line);
        Found { name, kind, end, body }
    }

    /// Whether the value that starts here is a function.
    fn is_function(&self, from: usize) -> bool {
        let code = &self.scan.code;
        let mut at = self.after_space(from);
        if code[at.min(code.len())..].starts_with(b"async") && !is_word(self.sign(at + 5)) {
            at = self.after_space(at + 5);
        }
        if self.sign(at) == b'<' {
            let line = self.scan.line_end(self.scan.line(at));
            let Some(open) = code[at..line].iter().position(|c| *c == b'(') else { return false };
            at += open;
        }
        if self.sign(at) == b'(' {
            let Some(close) = self.scan.close(at) else { return false };
            let next = self.after_space(close + 1);
            if self.sign(next) == b':' {
                let line = self.scan.line_end(self.scan.line(next));
                return code[next..line].windows(2).any(|pair| pair == b"=>");
            }
            return code[next..].starts_with(b"=>");
        }
        let from = at;
        while is_word(self.sign(at)) {
            at += 1;
        }
        &code[from..at] == b"function" || (at > from && code[self.after_space(at)..].starts_with(b"=>"))
    }

    fn script(&self, mut words: Words, parent: Option<usize>) -> Option<Found> {
        let start = words.at;
        let in_class = parent.is_some_and(|open| self.bodies.contains(&open));
        let mut exported = false;
        words.skip();
        let mut from = words.at;
        if in_class && words.peek() == Some(b'*') {
            words.at += 1;
        }
        let mut word = match words.word() {
            Some(word) => word,
            None if in_class && words.peek() == Some(b'#') => {
                words.at += 1;
                words.word()?
            }
            None => return None,
        };
        while SCRIPT_MARKS.contains(&word)
            && words.next_sign().is_some_and(|next| is_word(next) || matches!(next, b'*' | b'#' | b'['))
        {
            exported |= word == b"export";
            if words.peek() == Some(b'*') {
                words.at += 1;
                words.skip();
            }
            from = words.at;
            if words.peek() == Some(b'#') {
                words.at += 1;
            }
            word = words.word()?;
        }
        match word {
            b"function" => {
                if words.next_sign() == Some(b'*') {
                    words.at += 1;
                }
                words.skip();
                let name = words.at;
                if words.word().is_none() && !exported {
                    return None;
                }
                let name = if words.at > name { self.name(name, words.at) } else { "default".to_owned() };
                return Some(self.found(name, Kind::Function, &words, start));
            }
            b"class" | b"interface" | b"enum" | b"namespace" | b"module" | b"type" => {
                words.skip();
                let name = words.at;
                if name > from + word.len() && words.word().is_some() {
                    let next = words.next_sign();
                    let fits = match word {
                        b"type" => matches!(next, Some(b'=' | b'<')),
                        b"class" | b"interface" => !matches!(next, Some(b'=' | b':' | b'.' | b'(')),
                        _ => next == Some(b'{'),
                    };
                    let kind = match word {
                        b"class" => Kind::Class,
                        b"namespace" | b"module" => Kind::Module,
                        _ => Kind::Type,
                    };
                    if fits {
                        let named = self.name(name, words.at).trim_end().to_owned();
                        return Some(self.found(named, kind, &words, start));
                    }
                }
                words.at = from + word.len();
            }
            b"const" | b"let" | b"var" => {
                words.skip();
                let name = words.at;
                words.word()?;
                let end = words.at;
                let value = self.value(end, words.end)?;
                if !self.is_function(value) {
                    return None;
                }
                words.at = value;
                return Some(self.found(self.name(name, end), Kind::Function, &words, start));
            }
            b"describe" | b"test" | b"it" if !in_class => return self.test(words),
            _ => {}
        }
        if !in_class || CONTROL.contains(&word) {
            return None;
        }
        let end = words.at;
        let next = words.next_sign()?;
        if matches!(next, b'(' | b'<') {
            let open = if next == b'(' {
                words.at
            } else {
                words.at + self.scan.code[words.at..words.end].iter().position(|c| *c == b'(')?
            };
            words.at = self.scan.close(open)? + 1;
            let found = self.found(self.name(from, end), Kind::Function, &words, start);
            return found.body.is_some().then_some(found);
        }
        let value = self.value(end, words.end)?;
        if !self.is_function(value) {
            return None;
        }
        words.at = value;
        Some(self.found(self.name(from, end), Kind::Function, &words, start))
    }

    /// Where the value of `name: Type = value` starts.
    fn value(&self, from: usize, end: usize) -> Option<usize> {
        let code = &self.scan.code[..end];
        (from..end)
            .find(|&at| {
                code[at] == b'='
                    && !matches!(code.get(at + 1), Some(b'>' | b'='))
                    && !matches!(code[at - 1], b'=' | b'!' | b'<' | b'>')
            })
            .map(|at| at + 1)
    }

    /// `test("title", ...)`, named by its title.
    fn test(&self, mut words: Words) -> Option<Found> {
        while words.peek() == Some(b'.') {
            words.at += 1;
            words.word()?;
        }
        if words.peek() != Some(b'(') {
            return None;
        }
        let end = self.scan.close(words.at)?;
        let quote = self.after_space(words.at + 1);
        if self.sign(quote) != b'"' {
            return None;
        }
        // The masked text shows how far the string goes, the real one what it says.
        let length = self.scan.code[quote..].iter().take_while(|c| **c == b'"').count();
        let title = self.text.get(quote + 1..quote + length.saturating_sub(1).max(1))?;
        Some(Found { name: title.to_owned(), kind: Kind::Test, end, body: None })
    }

    fn rust(&self, mut words: Words, parent: Option<usize>) -> Option<Found> {
        let start = words.at;
        let mut word = words.word()?;
        while RUST_MARKS.contains(&word) {
            match words.next_sign()? {
                b'(' => words.at = self.scan.close(words.at)? + 1,
                b'"' => words.at += self.scan.code[words.at..].iter().take_while(|c| **c == b'"').count(),
                _ => {}
            }
            if words.at >= words.end {
                return None;
            }
            word = words.word()?;
        }
        let kind = match word {
            b"fn" | b"macro_rules" => Kind::Function,
            b"struct" | b"enum" | b"union" | b"trait" => Kind::Type,
            b"type" if parent.is_none() => Kind::Type,
            b"mod" => Kind::Module,
            b"impl" => {
                let (end, body) = self.body(words.at, self.after_space(start) - start);
                let body = body?;
                let mut from = self.after_space(words.at);
                if self.sign(from) == b'<' {
                    from = self.after_space(self.angle(from));
                }
                let name = self.name(from, body);
                let name = name.split("\nwhere").next().and_then(|name| name.split(" where ").next()).unwrap_or(&name);
                return Some(Found { name: format!("impl {}", name.trim()), kind: Kind::Class, end, body: Some(body) });
            }
            _ => return None,
        };
        if word == b"macro_rules" {
            words.at += usize::from(words.peek() == Some(b'!'));
        }
        words.skip();
        let name = words.at;
        words.word()?;
        let end = words.at;
        // `union` and `type` are also ordinary names.
        if word == b"union" && !matches!(words.next_sign(), Some(b'{' | b'<') | None) {
            return None;
        }
        let found = self.found(self.name(name, end), kind, &words, start);
        (kind != Kind::Module || found.body.is_some()).then_some(found)
    }

    /// Where the `<...>` that starts here ends.
    fn angle(&self, from: usize) -> usize {
        let mut depth = 0;
        for at in from..self.scan.code.len() {
            match self.scan.code[at] {
                b'<' => depth += 1,
                b'>' if self.sign(at.saturating_sub(1)) != b'-' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return at + 1;
            }
        }
        from
    }

    fn go(&self, mut words: Words, parent: Option<usize>) -> Option<Found> {
        let start = words.at;
        if parent.is_some() {
            return None;
        }
        match words.word()? {
            b"func" => {
                let mut owner = String::new();
                if words.next_sign() == Some(b'(') {
                    let close = self.scan.close(words.at)?;
                    let group = self.name(words.at + 1, close);
                    let group = group.split('[').next().unwrap_or(&group);
                    owner = group.rsplit([' ', '*']).next().map(|name| format!("{name}.")).unwrap_or_default();
                    words.at = close + 1;
                }
                words.skip();
                let name = words.at;
                words.word()?;
                let name = format!("{owner}{}", self.name(name, words.at));
                Some(self.found(name, Kind::Function, &words, start))
            }
            b"type" => {
                words.skip();
                let name = words.at;
                words.word()?;
                Some(self.found(self.name(name, words.at), Kind::Type, &words, start))
            }
            _ => None,
        }
    }

    fn shell(&self, mut words: Words) -> Option<Found> {
        let start = words.at;
        words.skip();
        let mut from = words.at;
        let keyword = words.word()? == b"function";
        if keyword {
            words.skip();
            from = words.at;
            words.word()?;
        }
        while words.peek() == Some(b'-') {
            words.at += 1;
            words.word();
        }
        let end = words.at;
        if words.next_sign() == Some(b'(') && self.scan.close(words.at) == Some(words.at + 1) {
            words.at += 2;
        } else if !keyword {
            return None;
        }
        let found = self.found(self.name(from, end), Kind::Function, &words, start);
        found.body.is_some().then_some(found)
    }

    /// Languages with braces that have no reading of their own.
    fn braces(&self, mut words: Words, parent: Option<usize>) -> Option<Found> {
        let start = words.at;
        let in_class = parent.is_some_and(|open| self.bodies.contains(&open));
        if parent.is_some() && !in_class {
            return None;
        }
        words.skip();
        if matches!(words.peek(), Some(b'#' | b'@')) {
            return None;
        }
        let mut seen = 0;
        loop {
            let sign = words.next_sign()?;
            if !is_word(sign) {
                // Types such as `List<String>`, `int*` and `Foo::bar` stand before the name.
                if !matches!(sign, b'<' | b'>' | b'*' | b'&' | b':' | b',' | b'?' | b'[' | b']' | b'~' | b'.') {
                    return None;
                }
                words.at += 1;
                continue;
            }
            let from = words.at;
            let word = words.word()?;
            if CONTROL.contains(&word) && word != b"function" {
                return None;
            }
            let kind = match word {
                b"class" | b"interface" | b"object" | b"protocol" | b"extension" | b"trait" | b"record" | b"struct" => {
                    Some(Kind::Class)
                }
                b"enum" => Some(Kind::Type),
                b"namespace" | b"mod" => Some(Kind::Module),
                b"fun" | b"func" | b"fn" | b"function" => Some(Kind::Function),
                _ => None,
            };
            if let Some(kind) = kind.filter(|_| words.next_sign().is_some_and(is_word)) {
                let name = words.at;
                words.word()?;
                if word == b"enum" && self.scan.code[name..words.at].eq(b"class") {
                    continue;
                }
                let found = self.found(self.name(name, words.at), kind, &words, start);
                return found.body.is_some().then_some(found);
            }
            seen += 1;
            let end = words.at;
            if words.next_sign() == Some(b'(') {
                if seen < 2 && !in_class {
                    return None;
                }
                words.at = self.scan.close(words.at)? + 1;
                let found = self.found(self.name(from, end), Kind::Function, &words, start);
                return found.body.is_some().then_some(found);
            }
        }
    }
}

struct Found {
    name: String,
    kind: Kind,
    /// Position of the last byte.
    end: usize,
    /// Where the body opens.
    body: Option<usize>,
}
