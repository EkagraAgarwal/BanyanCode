//! Tells code, strings and comments apart, line by line, well enough that a check does not take a
//! sentence in a comment for code. It is not a parser: it only knows how each language quotes.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// JavaScript and TypeScript.
    Script,
    Rust,
    Python,
    Go,
    /// Java, Kotlin, C, C++, C#, Swift, PHP and others that quote and comment the same way.
    Braces,
    /// Shell, YAML, TOML, Ruby and others with `#` comments.
    Hash,
    Json,
    Css,
    /// Prose, or a language these checks do not know.
    Plain,
}

impl Kind {
    pub fn of(path: &str) -> Self {
        let name = path.rsplit('/').next().unwrap_or(path);
        if name == "Dockerfile" || name == "Makefile" || name == "Gemfile" || name.starts_with(".env") {
            return Self::Hash;
        }
        match name.rsplit_once('.').map_or("", |(_, end)| end) {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Self::Script,
            "rs" => Self::Rust,
            "py" | "pyi" => Self::Python,
            "go" => Self::Go,
            "java" | "kt" | "kts" | "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "swift" | "php" | "scala" | "dart" => {
                Self::Braces
            }
            "sh" | "bash" | "zsh" | "yml" | "yaml" | "toml" | "rb" | "ps1" | "cfg" | "conf" | "ini" | "tf" => {
                Self::Hash
            }
            "json" | "jsonc" | "json5" => Self::Json,
            "css" | "scss" | "less" => Self::Css,
            _ => Self::Plain,
        }
    }

    /// Whether files of this kind hold a program.
    pub fn is_code(self) -> bool {
        matches!(self, Self::Script | Self::Rust | Self::Python | Self::Go | Self::Braces)
    }

    fn line_comment(self) -> Option<&'static str> {
        match self {
            Self::Script | Self::Rust | Self::Go | Self::Braces | Self::Json | Self::Css => Some("//"),
            Self::Python | Self::Hash => Some("#"),
            Self::Plain => None,
        }
    }

    fn block_comment(self) -> bool {
        matches!(self, Self::Script | Self::Rust | Self::Go | Self::Braces | Self::Json | Self::Css)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Code,
    Text,
    Comment,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub number: u32,
    pub text: String,
    /// The line with strings and comments blanked. Bytes keep their places.
    pub code: String,
    classes: Vec<Class>,
}

impl Line {
    fn keep(&self, wanted: impl Fn(Class) -> bool) -> String {
        let mut out = String::with_capacity(self.text.len());
        for (at, letter) in self.text.char_indices() {
            if self.classes.get(at).copied().is_some_and(&wanted) {
                out.push(letter);
                continue;
            }
            out.extend(std::iter::repeat_n(' ', letter.len_utf8()));
        }
        out
    }

    /// Code and strings, without comments.
    pub fn live(&self) -> String {
        self.keep(|class| class != Class::Comment)
    }

    pub fn comment(&self) -> String {
        self.keep(|class| class == Class::Comment)
    }

    pub fn in_string(&self, at: usize) -> bool {
        self.classes.get(at) == Some(&Class::Text)
    }
}

enum State {
    /// Code inside `${}` of a template, with the braces open in it.
    Inside(u32),
    Text {
        close: String,
        escapes: bool,
        /// Ends with the line when nothing closes it.
        short: bool,
        template: bool,
    },
    Comment(u32),
}

/// Reads one side of a file. Numbers that skip start over, as each hunk stands alone then.
pub fn read<'a>(kind: Kind, lines: impl Iterator<Item = (u32, &'a str)>) -> Vec<Line> {
    let lines: Vec<(u32, &str)> = lines.collect();
    let mut out: Vec<Line> = Vec::with_capacity(lines.len());
    let mut stack: Vec<State> = Vec::new();
    for (ix, &(number, text)) in lines.iter().enumerate() {
        if ix == 0 || lines[ix - 1].0 + 1 != number {
            stack.clear();
            if kind.block_comment() && number > 1 && starts_in_comment(&lines[ix..]) {
                stack.push(State::Comment(1));
            }
        }
        let classes = classify(kind, text, &mut stack);
        let mut line = Line { number, text: text.to_owned(), code: String::new(), classes };
        line.code = line.keep(|class| class == Class::Code);
        out.push(line);
    }
    out
}

/// A piece of a file that closes a comment before it opens one began inside it.
fn starts_in_comment(lines: &[(u32, &str)]) -> bool {
    for (ix, (number, text)) in lines.iter().enumerate() {
        if ix > 0 && lines[ix - 1].0 + 1 != *number {
            return false;
        }
        match (text.find("*/"), text.find("/*")) {
            (Some(close), Some(open)) => return close < open,
            (Some(_), None) => return true,
            (None, Some(_)) => return false,
            (None, None) => {}
        }
    }
    false
}

fn classify(kind: Kind, text: &str, stack: &mut Vec<State>) -> Vec<Class> {
    let bytes = text.as_bytes();
    let mut classes = vec![Class::Code; bytes.len()];
    if kind == Kind::Plain {
        return classes;
    }
    let mut at = 0;
    while at < bytes.len() {
        let rest = &text.as_bytes()[at..];
        match stack.last_mut() {
            Some(State::Comment(depth)) => {
                classes[at] = Class::Comment;
                if rest.starts_with(b"*/") {
                    classes[at + 1] = Class::Comment;
                    at += 2;
                    *depth -= 1;
                    if *depth == 0 {
                        stack.pop();
                    }
                    continue;
                }
                if kind == Kind::Rust && rest.starts_with(b"/*") {
                    *depth += 1;
                    classes[at + 1] = Class::Comment;
                    at += 2;
                    continue;
                }
                at += 1;
            }
            Some(State::Text { close, escapes, template, .. }) => {
                classes[at] = Class::Text;
                if *escapes && rest[0] == b'\\' {
                    if let Some(next) = classes.get_mut(at + 1) {
                        *next = Class::Text;
                    }
                    at += 2;
                    continue;
                }
                if *template && rest.starts_with(b"${") {
                    at += 2;
                    stack.push(State::Inside(0));
                    continue;
                }
                if rest.starts_with(close.as_bytes()) {
                    let end = at + close.len();
                    // The quotes stay, so a check can still see where a string stood.
                    classes[at..end].fill(Class::Code);
                    at = end;
                    stack.pop();
                    continue;
                }
                at += 1;
            }
            _ => at = code(kind, text, at, stack, &mut classes),
        }
    }
    let ends_open = text.ends_with('\\');
    if let Some(State::Text { short: true, .. }) = stack.last()
        && !ends_open
    {
        stack.pop();
    }
    classes
}

/// Takes one step through code and returns where the next begins.
fn code(kind: Kind, text: &str, at: usize, stack: &mut Vec<State>, classes: &mut [Class]) -> usize {
    let bytes = text.as_bytes();
    let rest = &bytes[at..];
    let before = at.checked_sub(1).map(|at| bytes[at]);
    if let Some(open) = kind.line_comment()
        && rest.starts_with(open.as_bytes())
        // In CSS and in shell words these marks are part of a value.
        && !(kind == Kind::Css && before == Some(b':'))
        && !(kind == Kind::Hash && before.is_some_and(|byte| !byte.is_ascii_whitespace()))
    {
        classes[at..].fill(Class::Comment);
        return bytes.len();
    }
    if kind.block_comment() && rest.starts_with(b"/*") {
        classes[at..at + 2].fill(Class::Comment);
        stack.push(State::Comment(1));
        return at + 2;
    }
    if let Some(State::Inside(depth)) = stack.last_mut() {
        match rest[0] {
            b'{' => *depth += 1,
            b'}' if *depth == 0 => {
                stack.pop();
                return at + 1;
            }
            b'}' => *depth -= 1,
            _ => {}
        }
    }
    let mut open = |close: &str, length: usize, escapes: bool, short: bool, template: bool| {
        stack.push(State::Text { close: close.to_owned(), escapes, short, template });
        at + length
    };
    match (kind, rest[0]) {
        (Kind::Rust, b'r') if !before.is_some_and(is_word) || before == Some(b'b') => {
            let hashes = rest[1..].iter().take_while(|&&byte| byte == b'#').count();
            if rest.get(1 + hashes) == Some(&b'"') {
                return open(&format!("\"{}", "#".repeat(hashes)), 2 + hashes, false, false, false);
            }
            at + 1
        }
        (Kind::Rust, b'"') => open("\"", 1, true, false, false),
        (Kind::Rust, b'\'') => {
            let mut letters = text[at + 1..].chars();
            let first = letters.next();
            if first == Some('\\') || letters.next() == Some('\'') {
                return open("'", 1, true, true, false);
            }
            at + 1
        }
        (Kind::Python, b'"') if rest.starts_with(b"\"\"\"") => open("\"\"\"", 3, true, false, false),
        (Kind::Python, b'\'') if rest.starts_with(b"'''") => open("'''", 3, true, false, false),
        (Kind::Script, b'`') => open("`", 1, true, false, true),
        (Kind::Go, b'`') => open("`", 1, false, false, false),
        (Kind::Script, b'/') if regex_may_start(&text[..at]) => {
            let end = regex_end(bytes, at);
            classes[at..end].fill(Class::Text);
            end
        }
        (_, b'"') => open("\"", 1, true, true, false),
        // An apostrophe within a word of YAML or shell text is not a quote.
        (Kind::Hash, b'\'') if before.is_some_and(is_word) => at + 1,
        (Kind::Json, b'\'') => at + 1,
        (_, b'\'') => open("'", 1, true, true, false),
        _ => at + 1,
    }
}

fn regex_may_start(before: &str) -> bool {
    let before = before.trim_end();
    let Some(last) = before.bytes().last() else { return true };
    b"(,=:[!&|?{};+".contains(&last) || before.ends_with("return")
}

fn regex_end(bytes: &[u8], from: usize) -> usize {
    let (mut at, mut set) = (from + 1, false);
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 1,
            b'[' => set = true,
            b']' => set = false,
            b'/' if !set => return at + 1,
            _ => {}
        }
        at += 1;
    }
    // Nothing closed it, so it was a division after all.
    from + 1
}

pub fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 0x80
}

/// Every place a word stands on its own.
pub fn words<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    text.match_indices(word).map(|(at, _)| at).filter(move |&at| {
        let bytes = text.as_bytes();
        let clear = |byte: Option<&u8>| !byte.copied().is_some_and(is_word);
        clear(at.checked_sub(1).and_then(|at| bytes.get(at))) && clear(bytes.get(at + word.len()))
    })
}

pub fn has_word(text: &str, word: &str) -> bool {
    words(text, word).next().is_some()
}

/// Where a word stands with an opening bracket right after it, and no dot before it.
pub fn call(code: &str, name: &str) -> Option<usize> {
    let bytes = code.as_bytes();
    words(code, name).find(|&at| {
        code[at + name.len()..].trim_start().starts_with('(') && at.checked_sub(1).map(|at| bytes[at]) != Some(b'.')
    })
}

/// Every name in a line of code with its place.
pub fn names(code: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    for (at, byte) in code.bytes().chain(std::iter::once(b' ')).enumerate() {
        match (is_word(byte), start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                out.push((from, &code[from..at]));
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// `requireHTTPToken`, `require_http_token` and `REQUIRE_HTTP_TOKEN` in small words.
pub fn segments(name: &str) -> Vec<String> {
    let letters: Vec<char> = name.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut fresh = true;
    for (ix, &letter) in letters.iter().enumerate() {
        if !letter.is_alphanumeric() {
            fresh = true;
            continue;
        }
        let after_small = ix > 0 && letters[ix - 1].is_lowercase();
        let before_small = letters.get(ix + 1).is_some_and(|next| next.is_lowercase());
        let after_big = ix > 0 && letters[ix - 1].is_uppercase();
        let starts = letter.is_uppercase() && (after_small || (after_big && before_small));
        if fresh || starts {
            out.push(String::new());
            fresh = false;
        }
        if let Some(last) = out.last_mut() {
            last.extend(letter.to_lowercase());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(path: &str, text: &str) -> Vec<Line> {
        read(Kind::of(path), text.lines().enumerate().map(|(ix, line)| (ix as u32 + 1, line)))
    }

    #[test]
    fn strings_and_comments_are_blanked() {
        let found = lines("a.ts", "const a = \"console.log()\"; // debugger\n/* any\nany */ b\nc = /\"`/; d");
        assert!(!found[0].code.contains("console"));
        assert!(found[0].live().contains("console.log()"));
        assert!(!found[0].live().contains("debugger"));
        assert!(found[0].comment().contains("debugger"));
        assert_eq!(found[1].code.trim(), "");
        assert_eq!(found[2].code.trim(), "b");
        assert_eq!(found[3].code.trim_end().chars().last(), Some('d'));
        assert!(found.iter().all(|line| line.code.len() == line.text.len()));
    }

    #[test]
    fn templates_hold_code_inside_braces() {
        let found = lines("a.ts", "`one ${call({ a: `x` })} two\nany` + after");
        assert!(found[0].code.contains("call({ a: `"));
        assert!(!found[0].code.contains("one") && !found[0].code.contains("two"));
        assert!(!found[1].code.contains("any") && found[1].code.contains("after"));
    }

    #[test]
    fn rust_lifetimes_and_raw_strings() {
        let found = lines("a.rs", "fn a<'x>(b: &'x str) { r#\"dbg!(\"1\")\"#; dbg!(b) }\nlet é = 'é'; c");
        assert_eq!(found[0].code.matches("dbg!").count(), 1);
        assert!(found[0].code.contains("&'x str"));
        assert!(found[1].code.ends_with("; c"));
    }

    #[test]
    fn a_piece_that_begins_in_a_comment() {
        let piece = [(40, " * any words"), (41, " */"), (42, "const a = 1;")];
        let found = read(Kind::Script, piece.into_iter());
        assert_eq!(found[0].code.trim(), "");
        assert!(found[2].code.contains("const"));
    }

    #[test]
    fn python_docstrings() {
        let found = lines("a.py", "\"\"\"print(\n it's fine\n\"\"\"\nprint(1)  # it's");
        assert_eq!(found[1].code.trim(), "");
        assert!(found[3].code.contains("print("));
    }

    #[test]
    fn names_split_into_words() {
        assert_eq!(segments("requireHTTPToken"), ["require", "http", "token"]);
        assert_eq!(segments("API_KEY"), ["api", "key"]);
        assert_eq!(segments("accessKeyId"), ["access", "key", "id"]);
    }
}
