//! A light scanner: finds functions and test cases by their keywords and brackets, without a parser.

/// Languages the scanner knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Js,
    Rust,
    Python,
    Go,
}

impl Lang {
    pub fn of(path: &str) -> Option<Lang> {
        if path.ends_with(".d.ts") {
            return None;
        }
        Some(match path.rsplit('/').next()?.rsplit_once('.')?.1 {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Lang::Js,
            "rs" => Lang::Rust,
            "py" => Lang::Python,
            "go" => Lang::Go,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Func {
    /// The class, type or trait it belongs to.
    pub owner: Option<String>,
    pub name: String,
    /// One-based, both included.
    pub first: u32,
    pub last: u32,
    /// A helper inside a test module.
    pub helper: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The `describe` blocks or the class around it.
    pub group: String,
    pub title: String,
    pub first: u32,
    pub last: u32,
    pub skipped: bool,
    /// Marked so that only this one runs.
    pub only: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub functions: Vec<Func>,
    pub cases: Vec<Found>,
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// The words of a text, with their byte offsets.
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
        (at > start).then(|| (start, text.get(start..at).unwrap_or_default()))
    })
}

/// Blanks comments, and the inside of strings unless `strings` is set. Offsets and lines stay the same.
pub fn mask(text: &str, lang: Lang, strings: bool) -> String {
    let src = text.as_bytes();
    let mut out = src.to_vec();
    let blank = |out: &mut [u8], from: usize, to: usize| {
        for b in &mut out[from.min(src.len())..to.min(src.len())] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    };
    let find = |from: usize, what: &[u8]| {
        src.get(from..).and_then(|rest| rest.windows(what.len()).position(|w| w == what)).map(|at| from + at)
    };
    // Open braces of each `${` in a template, so its end is told apart from an inner block's.
    let mut holes: Vec<u32> = Vec::new();
    let mut last = b'\n';
    let mut i = 0;
    while i < src.len() {
        let b = src[i];
        let next = src.get(i + 1).copied().unwrap_or(0);
        let line_comment = if lang == Lang::Python { b == b'#' } else { b == b'/' && next == b'/' };
        if line_comment {
            let end = find(i, b"\n").unwrap_or(src.len());
            blank(&mut out, i, end);
            i = end;
            continue;
        }
        if lang != Lang::Python && b == b'/' && next == b'*' {
            let end = block_comment(src, i, lang == Lang::Rust);
            blank(&mut out, i, end);
            i = end;
            continue;
        }
        let mut hide = |from: usize, to: usize| {
            if !strings {
                blank(&mut out, from, to);
            }
        };
        if lang == Lang::Rust && b == b'r' && (i == 0 || !is_word(src[i - 1]) || src[i - 1] == b'b') {
            let hashes = src[i + 1..].iter().take_while(|b| **b == b'#').count();
            if src.get(i + 1 + hashes) == Some(&b'"') {
                let mut close = vec![b'"'];
                close.resize(hashes + 1, b'#');
                let from = i + 2 + hashes;
                let to = find(from, &close).unwrap_or(src.len());
                hide(from, to);
                last = b'"';
                i = to + close.len();
                continue;
            }
        }
        if lang == Lang::Python && (b == b'"' || b == b'\'') && next == b && src.get(i + 2) == Some(&b) {
            let to = find(i + 3, &[b, b, b]).unwrap_or(src.len());
            hide(i + 3, to);
            last = b;
            i = to + 3;
            continue;
        }
        if lang == Lang::Go && b == b'`' {
            let to = find(i + 1, b"`").unwrap_or(src.len());
            hide(i + 1, to);
            i = to + 1;
            continue;
        }
        if lang == Lang::Js && (b == b'`' || (b == b'}' && holes.last() == Some(&0))) {
            if b == b'}' {
                holes.pop();
            }
            let (to, hole) = template(src, i + 1);
            hide(i + 1, to);
            if hole {
                holes.push(0);
                last = b'{';
                i = to + 2;
            } else {
                last = b'`';
                i = to + 1;
            }
            continue;
        }
        let lifetime = lang == Lang::Rust && b == b'\'' && next != b'\\' && {
            let char_end = (i + 2..i + 6).find(|&at| src.get(at) == Some(&b'\''));
            !char_end.is_some_and(|end| std::str::from_utf8(&src[i + 1..end]).is_ok_and(|s| s.chars().count() == 1))
        };
        if (b == b'"' || b == b'\'') && !lifetime {
            let to = quoted(src, i, lang == Lang::Rust);
            hide(i + 1, to);
            last = b;
            i = to + 1;
            continue;
        }
        if lang == Lang::Js && b == b'/' && starts_regex(&src[..i], last) {
            if let Some(to) = regex_end(src, i + 1) {
                hide(i + 1, to);
                last = b'"';
                i = to + 1;
                continue;
            }
        }
        if let Some(open) = holes.last_mut() {
            *open = match b {
                b'{' => *open + 1,
                b'}' => open.saturating_sub(1),
                _ => *open,
            };
        }
        if !b.is_ascii_whitespace() {
            last = b;
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

fn block_comment(src: &[u8], from: usize, nested: bool) -> usize {
    let mut depth = 0;
    let mut i = from;
    while i + 1 < src.len() {
        match (src[i], src[i + 1]) {
            (b'/', b'*') if nested || depth == 0 => {
                depth += 1;
                i += 2;
            }
            (b'*', b'/') => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return i;
                }
            }
            _ => i += 1,
        }
    }
    src.len()
}

/// Where a quoted string ends. An apostrophe in markup would otherwise swallow the rest of the file.
fn quoted(src: &[u8], open: usize, over_lines: bool) -> usize {
    let mut i = open + 1;
    while i < src.len() {
        match src[i] {
            b'\\' => i += 1,
            b'\n' if !over_lines => return i,
            b if b == src[open] => return i,
            _ => {}
        }
        i += 1;
    }
    src.len()
}

/// The end of a piece of template text, and whether a `${` ended it.
fn template(src: &[u8], from: usize) -> (usize, bool) {
    let mut i = from;
    while i < src.len() {
        match src[i] {
            b'\\' => i += 1,
            b'`' => return (i, false),
            b'$' if src.get(i + 1) == Some(&b'{') => return (i, true),
            _ => {}
        }
        i += 1;
    }
    (src.len(), false)
}

fn starts_regex(before: &[u8], last: u8) -> bool {
    if b"(,=:[!&|?{};\n".contains(&last) {
        return true;
    }
    let text = before.trim_ascii_end();
    [&b"return"[..], b"typeof", b"case"]
        .iter()
        .any(|word| text.ends_with(word) && text.len().checked_sub(word.len() + 1).is_none_or(|at| !is_word(text[at])))
}

fn regex_end(src: &[u8], from: usize) -> Option<usize> {
    let mut class = false;
    let mut i = from;
    while i < src.len() {
        match src[i] {
            b'\\' => i += 1,
            b'\n' => return None,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Finds the functions and, when `tests` is set or the language marks them, the test cases.
pub fn scan(text: &str, lang: Lang, tests: bool) -> Scan {
    let code = mask(text, lang, false);
    let starts =
        std::iter::once(0).chain(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1)).collect();
    let mut scanner = Scanner { raw: text, code: code.as_bytes(), starts, out: Scan::default() };
    let all = 0..text.len();
    match lang {
        Lang::Js => {
            scanner.js(all.clone(), None);
            if tests {
                scanner.js_cases();
            }
        }
        Lang::Rust => scanner.rust(all, None, false),
        Lang::Python => scanner.python(),
        Lang::Go => scanner.go(tests),
    }
    scanner.out
}

struct Scanner<'a> {
    raw: &'a str,
    code: &'a [u8],
    starts: Vec<usize>,
    out: Scan,
}

type Span = std::ops::Range<usize>;

const MODIFIERS: [&str; 15] = [
    "export",
    "default",
    "async",
    "declare",
    "abstract",
    "public",
    "private",
    "protected",
    "static",
    "get",
    "set",
    "override",
    "readonly",
    "accessor",
    "unsafe",
];
/// Calls that wrap a function and hand back something called the same way.
const WRAPPERS: [&str; 8] =
    ["Effect.fn", "Effect.fnUntraced", "memo", "React.memo", "forwardRef", "React.forwardRef", "cache", "useCallback"];

impl Scanner<'_> {
    fn at(&self, i: usize) -> u8 {
        self.code.get(i).copied().unwrap_or(0)
    }

    fn line(&self, at: usize) -> u32 {
        self.starts.partition_point(|&start| start <= at) as u32
    }

    fn blank(&self, mut i: usize) -> usize {
        while self.at(i).is_ascii_whitespace() {
            i += 1;
        }
        i
    }

    fn word(&self, from: usize) -> (&str, usize) {
        let mut to = from;
        while is_word(self.at(to)) {
            to += 1;
        }
        (self.raw.get(from..to).unwrap_or_default(), to)
    }

    /// Just past the bracket that closes the one at `open`.
    fn close(&self, open: usize) -> usize {
        let mut depth = 0u32;
        let mut i = open;
        while i < self.code.len() {
            match self.code[i] {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return i + 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        self.code.len()
    }

    /// Moves to one of `stops` on this level, stepping over brackets.
    fn seek(&self, mut i: usize, end: usize, stops: &[u8]) -> usize {
        while i < end {
            let b = self.code[i];
            if stops.contains(&b) {
                return i;
            }
            if matches!(b, b'(' | b'[' | b'{') {
                i = self.close(i);
                continue;
            }
            i += 1;
        }
        end
    }

    /// The `{` that opens a body, told apart from the braces of an object type before it.
    fn body(&self, mut i: usize, end: usize) -> Option<usize> {
        let mut last = b' ';
        let mut before = b' ';
        while i < end {
            let b = self.code[i];
            let typed = b":|&<,(=".contains(&last) || (last == b'>' && before == b'=');
            match b {
                b'{' if !typed => return Some(i),
                b';' | b'}' | b')' => return None,
                b'{' | b'(' | b'[' => {
                    i = self.close(i);
                    (before, last) = (last, b')');
                    continue;
                }
                _ => {}
            }
            if !b.is_ascii_whitespace() {
                (before, last) = (last, b);
            }
            i += 1;
        }
        None
    }

    fn push(&mut self, owner: Option<&str>, name: String, from: usize, to: usize, helper: bool) {
        let (first, last) = (self.line(from), self.line(to.saturating_sub(1).max(from)));
        self.out.functions.push(Func { owner: owner.map(str::to_owned), name, first, last, helper });
    }

    /// Functions at the top of a file or namespace, or the methods of a class when `class` is set.
    fn js(&mut self, span: Span, class: Option<&str>) {
        let end = span.end;
        let mut i = span.start;
        while i < end {
            i = self.blank(i);
            if i >= end {
                return;
            }
            let start = i;
            if self.at(i) == b'@' {
                i = self.seek(i, end, b"( \n");
                continue;
            }
            loop {
                let (word, next) = self.word(i);
                let after = self.at(self.blank(next));
                if !MODIFIERS.contains(&word) || b"(=:;,?<".contains(&after) {
                    break;
                }
                i = self.blank(next);
            }
            while matches!(self.at(i), b'*' | b'#') {
                i = self.blank(i + 1);
            }
            let (word, next) = self.word(i);
            let word = word.to_owned();
            if class.is_some() {
                i = self.js_member(class, start, &word, next, end);
                continue;
            }
            i = match word.as_str() {
                "function" => self.js_function(start, next, end),
                "const" | "let" | "var" => self.js_variable(start, next, end),
                "class" => {
                    let (name, next) = self.word(self.blank(next));
                    let name = name.to_owned();
                    match self.body(next, end) {
                        Some(open) => {
                            let close = self.close(open);
                            self.js(open + 1..close - 1, Some(&name));
                            close
                        }
                        None => self.skip(next, end),
                    }
                }
                "namespace" | "module" => {
                    let open = self.seek(next, end, b"{;\n");
                    let close = if self.at(open) == b'{' { self.close(open) } else { open + 1 };
                    if self.at(open) == b'{' {
                        self.js(open + 1..close - 1, None);
                    }
                    close
                }
                _ => self.skip(next.max(i), end),
            };
        }
    }

    fn skip(&self, from: usize, end: usize) -> usize {
        self.seek(from, end, b";\n") + 1
    }

    fn js_function(&mut self, start: usize, next: usize, end: usize) -> usize {
        let mut at = self.blank(next);
        if self.at(at) == b'*' {
            at = self.blank(at + 1);
        }
        let (name, next) = self.word(at);
        let name = if name.is_empty() { "default".to_owned() } else { name.to_owned() };
        let open = self.seek(next, end, b"(");
        let params = self.close(open.min(end));
        // An overload has no body and is not a function of its own.
        let Some(body) = self.body(params, end).filter(|&body| self.same_statement(params, body)) else {
            return self.skip(params, end);
        };
        let close = self.close(body);
        self.push(None, name, start, close, false);
        close
    }

    /// Without semicolons, a signature that ends its line must not take the next function's body.
    fn same_statement(&self, from: usize, to: usize) -> bool {
        let between = self.raw.get(from..to).unwrap_or_default();
        !words(between).any(|(_, word)| matches!(word, "function" | "export" | "const" | "class"))
    }

    fn js_variable(&mut self, start: usize, next: usize, end: usize) -> usize {
        let (name, next) = self.word(self.blank(next));
        let name = name.to_owned();
        let mut at = next;
        loop {
            at = self.seek(at, end, b"=;");
            if at >= end || self.at(at) == b';' {
                return at + 1;
            }
            if !matches!(self.at(at + 1), b'>' | b'=') {
                break;
            }
            at += 2;
        }
        match self.js_value(at + 1, end) {
            Some(to) if !name.is_empty() => {
                self.push(None, name, start, to, false);
                to
            }
            _ => self.skip(at + 1, end),
        }
    }

    /// The end of a value when it is a function.
    fn js_value(&self, from: usize, end: usize) -> Option<usize> {
        let mut at = self.blank(from);
        let (word, next) = self.word(at);
        if word == "async" {
            at = self.blank(next);
        }
        let (word, next) = self.word(at);
        if word == "function" {
            let params = self.close(self.seek(next, end, b"(").min(end));
            return self.body(params, end).map(|open| self.close(open));
        }
        let rest = self.raw.get(at..end)?;
        if WRAPPERS.iter().any(|name| rest.strip_prefix(name).is_some_and(|rest| rest.starts_with(['(', '<']))) {
            return Some(self.expression(at, end));
        }
        let arrow = if self.at(at) == b'<' || self.at(at) == b'(' {
            let open = self.seek(at, end, b"(");
            let params = self.blank(self.close(open.min(end)));
            match self.at(params) {
                b':' => self.arrow(params, end)?,
                _ => params,
            }
        } else if word.is_empty() {
            return None;
        } else {
            self.blank(next)
        };
        if self.at(arrow) != b'=' || self.at(arrow + 1) != b'>' {
            return None;
        }
        let body = self.blank(arrow + 2);
        if self.at(body) == b'{' {
            return Some(self.close(body));
        }
        Some(self.expression(body, end))
    }

    fn arrow(&self, mut at: usize, end: usize) -> Option<usize> {
        loop {
            at = self.seek(at, end, b"=;");
            if at >= end || self.at(at) == b';' {
                return None;
            }
            if self.at(at + 1) == b'>' {
                return Some(at);
            }
            at += 1;
        }
    }

    fn expression(&self, from: usize, end: usize) -> usize {
        let mut at = from;
        loop {
            at = self.seek(at, end, b";\n");
            if at >= end || self.at(at) == b';' {
                return at.min(end);
            }
            let before = self.code[from..at].trim_ascii_end().last().copied().unwrap_or(b'=');
            let after = self.at(self.blank(at));
            if !b"=>(,+-*/&|?:.<".contains(&before) && !b".?:&|+*/)".contains(&after) {
                return at;
            }
            at += 1;
        }
    }

    fn js_member(&mut self, class: Option<&str>, start: usize, name: &str, next: usize, end: usize) -> usize {
        if name.is_empty() {
            return self.skip(next.max(start), end).max(start + 1);
        }
        let at = self.blank(next);
        if matches!(self.at(at), b'(' | b'<') {
            let open = self.seek(at, end, b"(;");
            let params = self.close(open.min(end));
            let Some(body) = self.body(params, end) else { return self.skip(params, end) };
            let close = self.close(body);
            self.push(class, name.to_owned(), start, close, false);
            return close;
        }
        let stop = self.seek(at, end, b"=;\n");
        if self.at(stop) == b'='
            && let Some(to) = self.js_value(stop + 1, end)
        {
            self.push(class, name.to_owned(), start, to, false);
            return to;
        }
        self.skip(at, end)
    }

    fn js_cases(&mut self) {
        let code = std::str::from_utf8(self.code).unwrap_or_default();
        // Ends of the open `describe` blocks, with their titles.
        let mut groups: Vec<(usize, String, bool)> = Vec::new();
        let mut from = 0;
        let mut cases = Vec::new();
        for (start, word) in words(code) {
            if start < from || (start > 0 && self.at(start - 1) == b'.') {
                continue;
            }
            groups.retain(|group| start < group.0);
            let group = matches!(word, "describe" | "suite" | "context" | "xdescribe" | "fdescribe");
            if !group && !matches!(word, "test" | "it" | "xit" | "xtest" | "fit") {
                continue;
            }
            let mut skipped = word.starts_with('x') || groups.iter().any(|group| group.2);
            let mut only = word.starts_with('f');
            let mut table = false;
            let mut at = start + word.len();
            while self.at(at) == b'.' {
                let (name, next) = self.word(at + 1);
                skipped |= matches!(name, "skip" | "todo");
                only |= name == "only";
                table |= matches!(name, "each" | "for" | "if" | "skipIf" | "runIf" | "todoIf" | "failingIf");
                at = next;
            }
            if self.at(at) == b'<' {
                at = self.seek(at, self.code.len(), b"(\n");
            }
            if table {
                at = match self.at(at) {
                    b'`' => code[at + 1..].find('`').map_or(self.code.len(), |to| at + 2 + to),
                    _ => self.close(at),
                };
                at = self.blank(at);
            }
            if self.at(at) != b'(' {
                continue;
            }
            let end = self.close(at);
            let first = self.blank(at + 1);
            let Some(title) = self.title(first, end) else { continue };
            if group {
                groups.push((end, title, skipped));
                continue;
            }
            cases.push(Found {
                group: groups.iter().map(|group| group.1.as_str()).collect::<Vec<_>>().join(" / "),
                title,
                first: self.line(start),
                last: self.line(end - 1),
                skipped,
                only,
            });
            from = end;
        }
        self.out.cases = cases;
    }

    fn title(&self, at: usize, end: usize) -> Option<String> {
        let quote = self.at(at);
        if matches!(quote, b'"' | b'\'') {
            let to = quoted(self.raw.as_bytes(), at, false);
            return Some(self.raw.get(at + 1..to)?.replace("\\\"", "\"").replace("\\'", "'"));
        }
        let comma = self.seek(at, end.saturating_sub(1), b",");
        if comma >= end.saturating_sub(1) {
            return None;
        }
        let text = self.raw.get(at..comma)?.trim().trim_matches('`');
        Some(text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect())
    }

    fn rust(&mut self, span: Span, owner: Option<&str>, test: bool) {
        let end = span.end;
        let mut i = span.start;
        let mut attributes: Vec<String> = Vec::new();
        let mut from: Option<usize> = None;
        while i < end {
            i = self.blank(i);
            if i >= end {
                return;
            }
            let b = self.at(i);
            if b == b'#' {
                let open = self.seek_plain(i, end, b'[');
                let close = self.close(open);
                attributes.push(self.raw.get(open + 1..close.saturating_sub(1)).unwrap_or_default().to_owned());
                from = from.or(Some(i));
                i = close;
                continue;
            }
            if !is_word(b) {
                if matches!(b, b'{' | b';' | b'}') {
                    (attributes, from) = (Vec::new(), None);
                }
                i = if matches!(b, b'{' | b'(' | b'[') { self.close(i) } else { i + 1 };
                continue;
            }
            let start = from.unwrap_or(i);
            let (word, next) = self.word(i);
            match word {
                "fn" => {
                    let (name, next) = self.word(self.blank(next));
                    let name = name.to_owned();
                    let stop = self.seek_body(next, end);
                    let close = if self.at(stop) == b'{' { self.close(stop) } else { stop + 1 };
                    if self.at(stop) == b'{' {
                        self.rust_item(owner, name, i, start, close, test, &attributes);
                    }
                    i = close;
                }
                "impl" | "trait" | "mod" => {
                    let kind = word.to_owned();
                    let open = self.seek_body(next, end);
                    let header = self.raw.get(next..open).unwrap_or_default();
                    let name = type_name(header);
                    if self.at(open) != b'{' {
                        i = open + 1;
                    } else {
                        let close = self.close(open);
                        let inner = open + 1..close - 1;
                        let test = test || attributes.iter().any(|a| a.starts_with("cfg") && a.contains("test"));
                        match kind.as_str() {
                            "mod" => self.rust(inner, None, test),
                            _ => self.rust(inner, Some(&name), test),
                        }
                        i = close;
                    }
                }
                "pub" | "async" | "const" | "unsafe" | "extern" | "default" => {
                    from = from.or(Some(i));
                    i = next;
                    continue;
                }
                _ => {
                    let stop = self.seek(next, end, b";{\n");
                    i = if self.at(stop) == b'{' { self.close(stop) } else { stop + 1 };
                    if self.at(stop) == b'\n' {
                        continue;
                    }
                }
            }
            (attributes, from) = (Vec::new(), None);
        }
    }

    fn seek_plain(&self, from: usize, end: usize, what: u8) -> usize {
        (from..end).find(|&i| self.code[i] == what).unwrap_or(end)
    }

    fn seek_body(&self, mut i: usize, end: usize) -> usize {
        while i < end {
            match self.code[i] {
                b'{' | b';' => return i,
                b'(' | b'[' => i = self.close(i),
                _ => i += 1,
            }
        }
        end
    }

    #[expect(clippy::too_many_arguments, reason = "one call site, and every value is a different thing")]
    fn rust_item(
        &mut self,
        owner: Option<&str>,
        name: String,
        at: usize,
        start: usize,
        close: usize,
        test: bool,
        attributes: &[String],
    ) {
        let marks_test = |a: &String| {
            let name = a.split(['(', ' ']).next().unwrap_or_default().rsplit("::").next().unwrap_or_default();
            matches!(name, "test" | "rstest" | "test_case" | "wasm_bindgen_test" | "quickcheck")
        };
        if !attributes.iter().any(marks_test) {
            let from = self.starts[self.line(at) as usize - 1];
            return self.push(owner, name, from, close, test);
        }
        self.out.cases.push(Found {
            group: owner.unwrap_or_default().to_owned(),
            title: name,
            first: self.line(start),
            last: self.line(close - 1),
            skipped: attributes.iter().any(|a| a.starts_with("ignore")),
            only: false,
        });
    }

    fn python(&mut self) {
        let code = std::str::from_utf8(self.code).unwrap_or_default();
        let lines: Vec<&str> = code.split('\n').collect();
        let indent = |line: &str| line.len() - line.trim_start().len();
        let mut classes: Vec<(usize, String, bool)> = Vec::new();
        let mut decorated: Option<usize> = None;
        let mut skip = false;
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i];
            let text = line.trim();
            if text.is_empty() {
                i += 1;
                continue;
            }
            let depth = indent(line);
            classes.retain(|class| class.0 < depth);
            if text.starts_with('@') {
                decorated = decorated.or(Some(i));
                let name = text.split('(').next().unwrap_or_default();
                skip |= name.ends_with(".skip") || name == "@skip";
                let close = self.starts[i] + depth;
                let open = self.seek(close, self.starts[i] + line.len(), b"(");
                i = if self.at(open) == b'(' { self.line(self.close(open)) as usize } else { i + 1 };
                // A decorator over several lines ends on its closing bracket.
                continue;
            }
            if let Some(rest) = text.strip_prefix("class ") {
                let name = rest.split(['(', ':', ' ']).next().unwrap_or_default().to_owned();
                classes.push((depth, name, skip));
                (decorated, skip) = (None, false);
                i += 1;
                continue;
            }
            let Some(rest) = text.strip_prefix("async ").unwrap_or(text).strip_prefix("def ") else {
                (decorated, skip) = (None, false);
                i += 1;
                continue;
            };
            let name = rest.split(['(', '[']).next().unwrap_or_default().trim().to_owned();
            let open = self.seek_plain(self.starts[i], self.code.len(), b'(');
            let header = self.line(self.close(open).saturating_sub(1)) as usize;
            let mut last = header;
            for (at, line) in lines.iter().enumerate().skip(header) {
                if line.trim().is_empty() {
                    continue;
                }
                if indent(line) <= depth {
                    break;
                }
                last = at + 1;
            }
            let owner = classes.last();
            let (first, last) = (decorated.unwrap_or(i) as u32 + 1, last as u32);
            if name.starts_with("test") {
                self.out.cases.push(Found {
                    group: owner.map(|class| class.1.clone()).unwrap_or_default(),
                    title: name,
                    first,
                    last,
                    skipped: skip || owner.is_some_and(|class| class.2),
                    only: false,
                });
            } else {
                let owner = owner.map(|class| class.1.clone());
                self.out.functions.push(Func { owner, name, first: i as u32 + 1, last, helper: false });
            }
            (decorated, skip) = (None, false);
            i = last as usize;
        }
    }

    fn go(&mut self, tests: bool) {
        let end = self.code.len();
        let mut i = 0;
        while i < end {
            let (word, next) = self.word(i);
            if word != "func" {
                i = self.seek(i, end, b"\n") + 1;
                continue;
            }
            let mut at = self.blank(next);
            let mut owner = None;
            if self.at(at) == b'(' {
                let close = self.close(at);
                let receiver = self.raw.get(at + 1..close - 1).unwrap_or_default();
                let name = receiver.split('[').next().unwrap_or_default();
                owner = name.rsplit([' ', '*']).next().map(str::to_owned);
                at = self.blank(close);
            }
            let (name, next) = self.word(at);
            let name = name.to_owned();
            let open = self.seek(next, end, b"(");
            let params = self.close(open);
            let taken = self.raw.get(open..params).unwrap_or_default();
            let mut at = params;
            // The results may be in brackets, and may hold `interface{}`.
            let body = loop {
                let stop = self.seek_body(at, end);
                let before = self.raw.get(at..stop).unwrap_or_default().trim_end();
                if self.at(stop) == b'{' && (before.ends_with("interface") || before.ends_with("struct")) {
                    at = self.close(stop);
                    continue;
                }
                break stop;
            };
            if self.at(body) != b'{' {
                i = body + 1;
                continue;
            }
            let close = self.close(body);
            let rest = name.strip_prefix("Test");
            if tests && taken.contains("testing.T") && rest.is_some_and(|rest| !rest.starts_with(char::is_lowercase)) {
                let inside = self.raw.get(body + 1..close - 1).unwrap_or_default().trim_start();
                self.out.cases.push(Found {
                    title: name,
                    first: self.line(i),
                    last: self.line(close - 1),
                    skipped: inside.starts_with("t.Skip"),
                    ..Default::default()
                });
            } else {
                self.push(owner.as_deref(), name, i, close, false);
            }
            i = close;
        }
    }
}

/// The type an `impl` header is for, or the name of a trait or module.
fn type_name(header: &str) -> String {
    let header = header.split(" where ").next().unwrap_or(header);
    let target = header.rsplit_once(" for ").map_or(header, |(_, target)| target).trim();
    let mut depth = 0i32;
    let target: String = target
        .chars()
        .filter(|&c| {
            depth += i32::from(c == '<');
            let keep = depth == 0;
            depth -= i32::from(c == '>');
            keep
        })
        .collect();
    // `trait Name: Bound` names the first part.
    let target = target.trim().split(": ").next().unwrap_or_default();
    let name = target.split([':', ' ']).rfind(|part| !part.is_empty()).unwrap_or_default();
    name.trim_start_matches(['&', '*']).to_owned()
}
