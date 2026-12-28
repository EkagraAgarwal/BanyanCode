//! A light scan of source text: where strings and comments are, and which brackets belong together.
//! It is not a parser, so broken or half-written code still gets a useful answer.

/// Languages that are alike enough to read the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Script,
    Rust,
    Go,
    /// Java, C, C++, C#, Kotlin, Swift, PHP and others with braces.
    Braces,
    Python,
    Ruby,
    Shell,
    Css,
    Json,
    Markdown,
    /// TOML and INI: `[name]` starts a section.
    Sections,
    /// Only indentation is known to mean something.
    Plain,
}

impl Family {
    pub fn of(path: &str) -> Self {
        let name = path.rsplit('/').next().unwrap_or(path);
        let Some((_, ending)) = name.rsplit_once('.') else { return Self::Plain };
        match ending.to_ascii_lowercase().as_str() {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Self::Script,
            "rs" => Self::Rust,
            "go" => Self::Go,
            "java" | "c" | "h" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "cs" | "kt" | "kts" | "swift" | "scala"
            | "dart" | "php" | "zig" | "proto" => Self::Braces,
            "py" | "pyi" => Self::Python,
            "rb" | "rake" => Self::Ruby,
            "sh" | "bash" | "zsh" => Self::Shell,
            "css" | "scss" | "less" => Self::Css,
            "json" | "jsonc" | "json5" => Self::Json,
            "md" | "mdx" | "markdown" => Self::Markdown,
            "toml" | "ini" | "cfg" => Self::Sections,
            _ => Self::Plain,
        }
    }

    /// Whether blocks follow indentation in this language.
    pub(super) fn indents(self) -> bool {
        matches!(self, Self::Python | Self::Ruby | Self::Plain)
    }
}

pub(super) struct Scan {
    /// The text with comments turned into spaces and the inside of strings into quotes, byte for
    /// byte, so that a position means the same in both.
    pub code: Vec<u8>,
    /// Brackets that belong together, by where they open.
    pub pairs: Vec<(usize, usize)>,
    /// Comments that span lines.
    pub comments: Vec<(usize, usize)>,
    pub starts: Vec<usize>,
    /// Lines that start inside a string, a comment or a bracket.
    pub inner: Vec<bool>,
}

impl Scan {
    pub fn new(text: &str, family: Family) -> Self {
        let bytes = text.as_bytes();
        let mut starts = vec![0];
        starts.extend(bytes.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(ix, _)| ix + 1));
        if starts.len() > 1 && starts.last() == Some(&bytes.len()) {
            starts.pop();
        }
        let mut scan = Self {
            code: bytes.to_vec(),
            pairs: Vec::new(),
            comments: Vec::new(),
            inner: vec![false; starts.len()],
            starts,
        };
        if !matches!(family, Family::Markdown | Family::Plain) {
            scan.walk(bytes, family);
        }
        scan
    }

    pub fn line(&self, at: usize) -> usize {
        self.starts.partition_point(|&start| start <= at).saturating_sub(1)
    }

    /// The end of a line, without its line ending.
    pub fn line_end(&self, line: usize) -> usize {
        let next = self.starts.get(line + 1).copied().unwrap_or(self.code.len() + 1);
        let mut end = next.saturating_sub(1).min(self.code.len());
        let start = self.starts.get(line).copied().unwrap_or(end);
        while end > start && matches!(self.code[end - 1], b'\n' | b'\r') {
            end -= 1;
        }
        end
    }

    /// Where the bracket at this position closes.
    pub fn close(&self, open: usize) -> Option<usize> {
        self.pairs.binary_search_by_key(&open, |pair| pair.0).ok().map(|ix| self.pairs[ix].1)
    }

    /// How far each line is indented. Blank lines, comments and lines inside a string or a bracket
    /// have no say in where a block ends.
    pub fn indents(&self) -> Vec<Option<usize>> {
        (0..self.starts.len())
            .map(|line| {
                if self.inner[line] {
                    return None;
                }
                let mut width = 0;
                for byte in &self.code[self.starts[line]..self.line_end(line)] {
                    match byte {
                        b' ' => width += 1,
                        b'\t' => width += 4 - width % 4,
                        _ => return Some(width),
                    }
                }
                None
            })
            .collect()
    }

    fn walk(&mut self, b: &[u8], family: Family) {
        let mut open: Vec<usize> = Vec::new();
        let mut spans: Vec<(usize, usize)> = Vec::new();
        let slashes = matches!(family, Family::Script | Family::Rust | Family::Go | Family::Braces | Family::Json);
        let hashes = matches!(family, Family::Python | Family::Ruby | Family::Shell | Family::Sections);
        let mut at = 0;
        while at < b.len() {
            let rest = &b[at..];
            let before = at.checked_sub(1).map(|ix| b[ix]);
            let hash =
                hashes && b[at] == b'#' && before.is_none_or(|c| family == Family::Python || c.is_ascii_whitespace());
            if hash || (slashes && rest.starts_with(b"//")) {
                let end = line_break(b, at);
                self.code[at..end].fill(b' ');
                at = end;
                continue;
            }
            if (slashes || family == Family::Css) && rest.starts_with(b"/*") {
                let end = block_comment(b, at, family == Family::Rust);
                blank(&mut self.code[at..end], b' ');
                if b[at..end].contains(&b'\n') {
                    self.comments.push((at, end));
                    spans.push((at, end));
                }
                at = end;
                continue;
            }
            if let Some(end) = string_end(b, at, family) {
                // The quotes stay, so a string never looks like a gap in the code.
                blank(&mut self.code[at..end], b'"');
                spans.push((at, end));
                at = end;
                continue;
            }
            match b[at] {
                b'(' | b'[' | b'{' => open.push(at),
                closing @ (b')' | b']' | b'}') => {
                    let wanted = match closing {
                        b')' => b'(',
                        b']' => b'[',
                        _ => b'{',
                    };
                    // A stray bracket must not close the ones around it.
                    if let Some(ix) = open.iter().rposition(|&ix| b[ix] == wanted) {
                        self.pairs.push((open[ix], at));
                        open.truncate(ix);
                    }
                }
                _ => {}
            }
            at += 1;
        }
        self.pairs.sort_unstable();
        spans.extend(self.pairs.iter().copied());
        // Counting where spans begin and end keeps deep nesting cheap.
        let mut steps = vec![0i64; self.starts.len() + 1];
        for (from, to) in spans {
            let (first, last) = (self.line(from), self.line(to.min(b.len().saturating_sub(1))));
            if last > first {
                steps[first + 1] += 1;
                steps[last + 1] -= 1;
            }
        }
        let mut depth = 0;
        for (inner, step) in self.inner.iter_mut().zip(steps) {
            depth += step;
            *inner = depth > 0;
        }
    }
}

fn blank(bytes: &mut [u8], with: u8) {
    for byte in bytes {
        if !matches!(byte, b'\n' | b'\r') {
            *byte = with;
        }
    }
}

fn line_break(b: &[u8], from: usize) -> usize {
    b[from..].iter().position(|c| *c == b'\n').map_or(b.len(), |ix| from + ix)
}

fn find(b: &[u8], from: usize, needle: &[u8]) -> usize {
    b.get(from..)
        .and_then(|rest| rest.windows(needle.len()).position(|window| window == needle))
        .map_or(b.len(), |ix| from + ix + needle.len())
}

fn block_comment(b: &[u8], from: usize, nested: bool) -> usize {
    if !nested {
        return find(b, from + 2, b"*/");
    }
    let (mut at, mut depth) = (from + 2, 1);
    while at < b.len() {
        if b[at..].starts_with(b"/*") {
            depth += 1;
            at += 2;
        } else if b[at..].starts_with(b"*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    b.len()
}

/// Where the string, character or regular expression that starts here ends, if one does.
fn string_end(b: &[u8], at: usize, family: Family) -> Option<usize> {
    let rest = &b[at..];
    let word_before = at > 0 && is_word(b[at - 1]);
    match b[at] {
        b'r' if family == Family::Rust && (!word_before || b[at - 1] == b'b') => {
            let hashes = rest[1..].iter().take_while(|c| **c == b'#').count();
            if rest.get(1 + hashes) != Some(&b'"') {
                return None;
            }
            let mut closing = vec![b'"'];
            closing.resize(hashes + 1, b'#');
            Some(find(b, at + hashes + 2, &closing))
        }
        b'"' if matches!(family, Family::Python | Family::Braces | Family::Sections) && rest.starts_with(b"\"\"\"") => {
            Some(find(b, at + 3, b"\"\"\""))
        }
        b'\'' if matches!(family, Family::Python | Family::Sections) && rest.starts_with(b"'''") => {
            Some(find(b, at + 3, b"'''"))
        }
        b'"' => Some(quoted(b, at, matches!(family, Family::Rust | Family::Shell | Family::Ruby))),
        b'\'' => match family {
            Family::Script | Family::Python | Family::Css | Family::Sections => Some(quoted(b, at, false)),
            Family::Shell | Family::Ruby => Some(quoted(b, at, true)),
            Family::Rust | Family::Go | Family::Braces => character(b, at),
            _ => None,
        },
        b'`' if family == Family::Script => Some(template(b, at, 0)),
        b'`' if family == Family::Go => Some(find(b, at + 1, b"`")),
        b'/' if family == Family::Script && regex_may_start(b, at) => regex(b, at),
        _ => None,
    }
}

fn quoted(b: &[u8], from: usize, many_lines: bool) -> usize {
    let mut at = from + 1;
    while at < b.len() {
        match b[at] {
            b'\\' => at += 1,
            // An apostrophe in plain text would otherwise swallow the rest of the file.
            b'\n' if !many_lines => return at,
            c if c == b[from] => return at + 1,
            _ => {}
        }
        at += 1;
    }
    b.len()
}

/// `'x'` and `'\n'`, but not the lifetime `'a`.
fn character(b: &[u8], at: usize) -> Option<usize> {
    let end = line_break(b, at).min(at + 14);
    if b.get(at + 1) == Some(&b'\\') {
        return b[at + 3..end.max(at + 3)].iter().position(|c| *c == b'\'').map(|ix| at + ix + 4);
    }
    let length = b[at + 1..end].iter().position(|c| *c == b'\'')?;
    let one = std::str::from_utf8(&b[at + 1..at + 1 + length]).is_ok_and(|text| text.chars().count() == 1);
    one.then_some(at + length + 2)
}

fn template(b: &[u8], from: usize, depth: usize) -> usize {
    if depth > 40 {
        return b.len();
    }
    let mut at = from + 1;
    while at < b.len() {
        match b[at] {
            b'\\' => at += 2,
            b'`' => return at + 1,
            b'$' if b.get(at + 1) == Some(&b'{') => {
                let mut braces = 1;
                at += 2;
                while at < b.len() && braces > 0 {
                    match b[at] {
                        b'{' => braces += 1,
                        b'}' => braces -= 1,
                        b'`' => {
                            at = template(b, at, depth + 1);
                            continue;
                        }
                        b'"' | b'\'' => {
                            at = quoted(b, at, false);
                            continue;
                        }
                        _ => {}
                    }
                    at += 1;
                }
            }
            _ => at += 1,
        }
    }
    b.len()
}

/// After a value a slash divides, anywhere else it starts a regular expression.
fn regex_may_start(b: &[u8], at: usize) -> bool {
    let Some(last) = b[..at].iter().rposition(|c| !matches!(c, b' ' | b'\t')) else { return true };
    if b"(,=:[!&|?{};+-*%~^\n".contains(&b[last]) {
        return true;
    }
    let start = b[..=last].iter().rposition(|c| !is_word(*c)).map_or(0, |ix| ix + 1);
    matches!(&b[start..=last], b"return" | b"typeof" | b"case" | b"in" | b"of" | b"await" | b"yield")
}

fn regex(b: &[u8], from: usize) -> Option<usize> {
    let mut class = false;
    let mut at = from + 1;
    while at < b.len() {
        match b[at] {
            b'\\' => at += 1,
            b'\n' => return None,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return Some(at + 1),
            _ => {}
        }
        at += 1;
    }
    None
}

pub(super) fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 0x80
}
