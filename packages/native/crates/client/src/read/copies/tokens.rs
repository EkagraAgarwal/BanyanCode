//! Cuts source text into tokens without knowing the language exactly: names, numbers and strings
//! become classes, so renamed code still looks the same.

use std::hash::{Hash, Hasher};

use rustc_hash::FxHasher;

pub const NAME: u32 = 1;
pub const NUMBER: u32 = 2;
pub const TEXT: u32 = 3;
/// Classes above this are keywords.
const KEYWORD: u32 = 1 << 31;

#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub class: u32,
    /// Identifies what is written, not only its class.
    pub word: u32,
    /// Byte range in the text.
    pub from: u32,
    pub to: u32,
    /// Zero-based line.
    pub line: u32,
    pub first_on_line: bool,
    /// Tokens with the same number follow each other without a barrier such as an import.
    pub run: u32,
}

impl Token {
    pub fn is_keyword(&self) -> bool {
        self.class & KEYWORD != 0
    }

    pub fn is(&self, sign: u8) -> bool {
        self.class == sign_class(&[sign])
    }

    pub fn is_word(&self) -> bool {
        matches!(self.class, NAME | NUMBER | TEXT)
    }
}

fn sign_class(sign: &[u8]) -> u32 {
    sign.iter().fold(0, |sum, &byte| (sum << 8) | u32::from(byte)) + 4
}

fn hash(bytes: &[u8]) -> u32 {
    let mut hasher = FxHasher::default();
    bytes.hash(&mut hasher);
    let sum = hasher.finish();
    (sum ^ (sum >> 32)) as u32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    /// `//` and `/* */`.
    Curly,
    Rust,
    Python,
    /// `#`.
    Hash,
    /// `--`.
    Dash,
    /// `<!-- -->`.
    Markup,
}

fn family(path: &str) -> Family {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.').map_or(name, |(_, end)| end) {
        "rs" => Family::Rust,
        "py" | "pyi" => Family::Python,
        "rb" | "sh" | "bash" | "zsh" | "fish" | "r" | "pl" | "pm" | "ex" | "exs" | "nix" | "tf" | "cmake" | "jl"
        | "ps1" | "mk" | "Dockerfile" | "Makefile" | "Rakefile" | "Gemfile" => Family::Hash,
        "sql" | "lua" | "hs" | "elm" => Family::Dash,
        "html" | "htm" => Family::Markup,
        _ => Family::Curly,
    }
}

fn keyword(word: &str) -> bool {
    matches!(
        word,
        "abstract"
            | "and"
            | "as"
            | "async"
            | "await"
            | "begin"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "def"
            | "default"
            | "defer"
            | "del"
            | "delete"
            | "do"
            | "elif"
            | "else"
            | "elsif"
            | "end"
            | "enum"
            | "except"
            | "export"
            | "extends"
            | "extern"
            | "final"
            | "finally"
            | "fn"
            | "for"
            | "foreach"
            | "from"
            | "func"
            | "function"
            | "go"
            | "goto"
            | "if"
            | "impl"
            | "implements"
            | "in"
            | "instanceof"
            | "interface"
            | "is"
            | "lambda"
            | "let"
            | "local"
            | "loop"
            | "match"
            | "mod"
            | "mut"
            | "namespace"
            | "new"
            | "not"
            | "of"
            | "or"
            | "override"
            | "private"
            | "protected"
            | "pub"
            | "public"
            | "raise"
            | "ref"
            | "return"
            | "select"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "switch"
            | "then"
            | "this"
            | "throw"
            | "throws"
            | "trait"
            | "try"
            | "type"
            | "typeof"
            | "unless"
            | "until"
            | "unsafe"
            | "using"
            | "val"
            | "var"
            | "virtual"
            | "void"
            | "when"
            | "where"
            | "while"
            | "with"
            | "yield"
    )
}

const PAIRS: [&[u8; 2]; 20] = [
    b"=>", b"->", b"::", b"==", b"!=", b"<=", b">=", b"&&", b"||", b"??", b"?.", b"+=", b"-=", b"*=", b"/=", b":=",
    b"..", b"++", b"--", b"|>",
];

struct Cutter<'a> {
    bytes: &'a [u8],
    at: usize,
    line: u32,
    family: Family,
    fresh: bool,
    out: Vec<Token>,
}

pub fn cut(text: &str, path: &str) -> Vec<Token> {
    let mut cutter = Cutter {
        bytes: text.as_bytes(),
        at: 0,
        line: 0,
        family: family(path),
        fresh: true,
        out: Vec::with_capacity(text.len() / 4),
    };
    cutter.run(text);
    without_imports(cutter.out, text)
}

impl Cutter<'_> {
    fn run(&mut self, text: &str) {
        while let Some(&byte) = self.bytes.get(self.at) {
            if byte == b'\n' {
                self.at += 1;
                self.line += 1;
                self.fresh = true;
                continue;
            }
            if byte.is_ascii_whitespace() {
                self.at += 1;
                continue;
            }
            if self.comment() {
                continue;
            }
            let (from, line) = (self.at, self.line);
            let class = self.token(byte, text);
            self.out.push(Token {
                class,
                word: hash(&self.bytes[from..self.at]),
                from: from as u32,
                to: self.at as u32,
                line,
                first_on_line: std::mem::take(&mut self.fresh),
                run: 0,
            });
        }
    }

    fn starts(&self, what: &[u8]) -> bool {
        self.bytes[self.at..].starts_with(what)
    }

    fn comment(&mut self) -> bool {
        let line: &[&[u8]] = match self.family {
            Family::Curly | Family::Rust => &[b"//"],
            Family::Python | Family::Hash => &[b"#"],
            Family::Dash => &[b"--"],
            Family::Markup => &[],
        };
        if line.iter().any(|mark| self.starts(mark)) {
            while self.bytes.get(self.at).is_some_and(|&byte| byte != b'\n') {
                self.at += 1;
            }
            return true;
        }
        let (open, close): (&[u8], &[u8]) = match self.family {
            Family::Curly | Family::Rust | Family::Dash => (b"/*", b"*/"),
            Family::Markup => (b"<!--", b"-->"),
            _ => return false,
        };
        if !self.starts(open) {
            return false;
        }
        self.at += open.len();
        self.until(close);
        true
    }

    /// Moves past the next `close`, or to the end.
    fn until(&mut self, close: &[u8]) {
        while self.at < self.bytes.len() {
            if self.starts(close) {
                self.at += close.len();
                return;
            }
            self.line += u32::from(self.bytes[self.at] == b'\n');
            self.at += 1;
        }
    }

    fn token(&mut self, byte: u8, text: &str) -> u32 {
        if byte.is_ascii_digit() {
            while self.bytes.get(self.at).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
                self.at += 1;
            }
            return NUMBER;
        }
        if self.family == Family::Rust && self.raw_string() {
            return TEXT;
        }
        if byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'$') || byte >= 0x80 {
            let from = self.at;
            while self
                .bytes
                .get(self.at)
                .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | 0x80..))
            {
                self.at += 1;
            }
            let word = &text[from..self.at];
            if keyword(word) {
                return hash(word.as_bytes()) | KEYWORD;
            }
            let literal = matches!(word, "true" | "false" | "null" | "None" | "nil" | "True" | "False" | "undefined");
            return if literal { NUMBER } else { NAME };
        }
        if matches!(byte, b'"' | b'\'' | b'`') {
            return self.string(byte);
        }
        if let Some(pair) = PAIRS.iter().find(|pair| self.starts(&pair[..])) {
            self.at += 2;
            return sign_class(&pair[..]);
        }
        self.at += 1;
        sign_class(&[byte])
    }

    fn raw_string(&mut self) -> bool {
        let rest = &self.bytes[self.at..];
        let Some(rest) = rest.strip_prefix(b"r").or_else(|| rest.strip_prefix(b"br")) else { return false };
        let hashes = rest.iter().take_while(|&&byte| byte == b'#').count();
        if rest.get(hashes) != Some(&b'"') {
            return false;
        }
        self.at = self.bytes.len() - rest.len() + hashes + 1;
        let close: Vec<u8> = std::iter::once(b'"').chain(std::iter::repeat_n(b'#', hashes)).collect();
        self.until(&close);
        true
    }

    fn string(&mut self, quote: u8) -> u32 {
        if self.family == Family::Python && self.starts(&[quote; 3]) {
            self.at += 3;
            self.until(&[quote; 3]);
            return TEXT;
        }
        // A lifetime such as 'a is a name, a character such as 'a' is not.
        if self.family == Family::Rust && quote == b'\'' {
            let next = self.bytes.get(self.at + 1).copied().unwrap_or(b' ');
            if (next.is_ascii_alphabetic() || next == b'_') && self.bytes.get(self.at + 2) != Some(&b'\'') {
                self.at += 1;
                while self.bytes.get(self.at).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
                    self.at += 1;
                }
                return NAME;
            }
        }
        let many_lines = quote == b'`' || (self.family == Family::Rust && quote == b'"');
        self.at += 1;
        while let Some(&byte) = self.bytes.get(self.at) {
            if byte == b'\n' {
                if !many_lines {
                    break;
                }
                self.line += 1;
            }
            // An escaped line break still has to count as a line.
            let escaped = byte == b'\\' && self.bytes.get(self.at + 1).is_some_and(|&next| next != b'\n');
            self.at += if escaped { 2 } else { 1 };
            if byte == quote {
                break;
            }
        }
        self.at = self.at.min(self.bytes.len());
        TEXT
    }
}

/// Drops import statements, which repeat everywhere and mean nothing here.
fn without_imports(tokens: Vec<Token>, text: &str) -> Vec<Token> {
    let word = |token: &Token| text.get(token.from as usize..token.to as usize).unwrap_or_default();
    let mut kept = Vec::with_capacity(tokens.len());
    let (mut ix, mut run) = (0, 0);
    while ix < tokens.len() {
        if !tokens[ix].first_on_line || !is_import(&tokens[ix..], word) {
            kept.push(Token { run, ..tokens[ix] });
            ix += 1;
            continue;
        }
        run += 1;
        let mut depth = 0i32;
        while let Some(token) = tokens.get(ix) {
            ix += 1;
            if token.is(b'{') || token.is(b'(') {
                depth += 1;
            } else if token.is(b'}') || token.is(b')') {
                depth -= 1;
            }
            let ends = token.is(b';') || tokens.get(ix).is_none_or(|next| next.line != token.line);
            if ends && depth <= 0 {
                break;
            }
        }
    }
    kept
}

fn is_import<'a>(tokens: &[Token], word: impl Fn(&Token) -> &'a str) -> bool {
    let at = |ix: usize| tokens.get(ix).map_or("", &word);
    match at(0) {
        "import" | "package" => at(1) != "(" || at(2).starts_with('"'),
        "use" | "using" => !matches!(at(1), "=" | "." | "("),
        "require" | "require_once" | "include" => !matches!(at(1), "=" | "."),
        "from" => tokens.iter().take(12).any(|token| word(token) == "import"),
        "pub" => matches!(at(1), "use" | "mod") || (at(1) == "(" && matches!(at(4), "use" | "mod")),
        "mod" | "extern" => at(2) == ";",
        "export" => matches!(at(1), "{" | "*"),
        "#" => matches!(at(1), "include" | "pragma" | "import"),
        "const" | "let" | "var" => {
            tokens.iter().take_while(|token| token.line == tokens[0].line).any(|token| word(token) == "require")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str, path: &str) -> Vec<String> {
        cut(text, path).iter().map(|token| text[token.from as usize..token.to as usize].to_owned()).collect()
    }

    #[test]
    fn renamed_code_has_the_same_classes() {
        let classes = |text: &str| cut(text, "a.ts").iter().map(|token| token.class).collect::<Vec<_>>();
        assert_eq!(classes("if (user.age > 18) return \"yes\";"), classes("if (boat.size > 7)\n  return 'no'; // big"));
        assert_ne!(classes("if (a) return b"), classes("while (a) return b"));
    }

    #[test]
    fn strings_and_comments_follow_the_language() {
        assert_eq!(words("fn a<'x>(b: &'x str) { r#\"}\"}\"# 'c' }", "a.rs")[2..4], ["<", "'x"].map(str::to_owned)[..]);
        assert!(words("let a = r#\"one \" two\"#;", "a.rs").contains(&"r#\"one \" two\"#".to_owned()));
        assert_eq!(words("a = 1 # it's\nb", "a.py"), ["a", "=", "1", "b"]);
        assert_eq!(words("x // y\n/* z\n */ w", "a.go"), ["x", "w"]);
        let tokens = cut("a = `one\ntwo`\nb", "a.js");
        assert_eq!(tokens.last().map(|token| token.line), Some(2));
        assert_eq!(cut("'\\", "a.js").len(), 1);
        assert_eq!(cut("\"é\\é", "a.js").len(), 1);
    }

    #[test]
    fn imports_disappear_and_leave_a_barrier() {
        let text = "a()\nimport {\n  b,\n  c,\n} from \"d\";\ne()";
        assert_eq!(words(text, "a.ts"), ["a", "(", ")", "e", "(", ")"]);
        let tokens = cut(text, "a.ts");
        assert_ne!(tokens[0].run, tokens[3].run);
        assert!(words("use std::{\n    a,\n    b,\n};\npub use c::d;\nmod e;\n#include <f>\n", "a.rs").is_empty());
        assert!(words("from a import (\n  b,\n)\nimport c\n", "a.py").is_empty());
        assert_eq!(words("const a = from(b);", "a.ts").len(), 8);
    }
}
