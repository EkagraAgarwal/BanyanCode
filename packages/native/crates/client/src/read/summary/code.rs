//! Names a piece of code declares: exports, tests, constants, routes. Reads lines, not a syntax
//! tree, because a diff only shows parts of a file.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Language {
    Script,
    Rust,
    Python,
    Go,
}

impl Language {
    pub(super) fn of(path: &str) -> Option<Self> {
        Some(match path.rsplit_once('.')?.1 {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Self::Script,
            "rs" => Self::Rust,
            "py" => Self::Python,
            "go" => Self::Go,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Function,
    Type,
    Value,
}

/// Something a file exports, starting at line `at` of the lines given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Export {
    pub name: String,
    pub what: What,
    /// With spacing evened out. Empty for plain values.
    pub signature: String,
    pub at: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mark {
    Runs,
    Skipped,
    /// `.only`: every other test in the file is left out.
    Alone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Test {
    pub name: String,
    pub mark: Mark,
    pub at: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Route {
    pub method: &'static str,
    pub path: String,
    /// The variable it is added to.
    pub on: String,
    pub at: usize,
}

/// One router placed under a path of another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Mount {
    pub path: String,
    pub router: String,
    pub at: usize,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The name at the start of the text, and what follows it.
fn word(text: &str) -> Option<(&str, &str)> {
    let end = text.find(|c| !is_word(c)).unwrap_or(text.len());
    (end > 0).then(|| text.split_at(end))
}

/// Removes leading keywords, in the order given, where they are there.
fn without<'a>(mut text: &'a str, keywords: &[&str]) -> &'a str {
    for keyword in keywords {
        if let Some(rest) = text.strip_prefix(keyword).and_then(|rest| rest.strip_prefix(' ')) {
            text = rest.trim_start();
        }
    }
    text
}

fn keyword<'a>(text: &'a str, keywords: &[&str]) -> Option<&'a str> {
    keywords.iter().find_map(|keyword| text.strip_prefix(keyword)?.strip_prefix(' ')).map(str::trim_start)
}

/// The first quoted text.
fn quoted(text: &str) -> Option<String> {
    let start = text.find(['"', '\'', '`'])?;
    let mark = text[start..].chars().next()?;
    let mut out = String::new();
    let mut chars = text[start + 1..].chars();
    while let Some(c) = chars.next() {
        if c == mark {
            return Some(out);
        }
        if c == '\\' {
            out.extend(chars.next());
            continue;
        }
        out.push(c);
    }
    None
}

pub(super) fn exports(lines: &[&str], language: Language) -> Vec<Export> {
    lines
        .iter()
        .enumerate()
        .flat_map(|(at, line)| match language {
            Language::Script => script_exports(lines, at, line.trim_start()),
            Language::Rust => rust_export(lines, at, line.trim_start()).into_iter().collect(),
            Language::Python => python_export(lines, at, line).into_iter().collect(),
            Language::Go => go_export(lines, at, line).into_iter().collect(),
        })
        .collect()
}

fn script_exports(lines: &[&str], at: usize, line: &str) -> Vec<Export> {
    let Some(rest) = line.strip_prefix("export ") else { return Vec::new() };
    let rest = without(rest.trim_start(), &["default", "declare", "abstract", "async"]);
    let names = rest.strip_prefix("type ").unwrap_or(rest).trim_start();
    if let Some(list) = names.strip_prefix('{').and_then(|list| list.split_once('}')) {
        return list
            .0
            .split(',')
            .filter_map(|name| {
                let name = name.trim();
                let name = name.rsplit_once(" as ").map_or(name, |(_, alias)| alias).trim();
                let name = name.strip_prefix("type ").unwrap_or(name);
                (!name.is_empty() && name.chars().all(is_word)).then(|| Export {
                    name: name.to_owned(),
                    what: What::Value,
                    signature: String::new(),
                    at,
                })
            })
            .collect();
    }
    let one = |after: &str, what: What, end: End| {
        let (name, _) = word(after)?;
        let signature = match end {
            End::Nothing => String::new(),
            end => signature(lines, at, line.len() - after.len(), end, Language::Script),
        };
        Some(Export { name: name.to_owned(), what, signature, at })
    };
    let found = if let Some(after) = rest.strip_prefix("function") {
        one(after.trim_start_matches(['*', ' ']), What::Function, End::Body)
    } else if let Some(after) = keyword(rest, &["class"]) {
        one(after, What::Type, End::Brace)
    } else if let Some(after) = keyword(rest, &["interface", "enum", "const enum"]) {
        one(after, What::Type, End::Block)
    } else if let Some(after) = keyword(rest, &["type"]) {
        one(after, What::Type, End::Statement)
    } else if let Some(after) = keyword(rest, &["const", "let", "var"]) {
        let function = is_arrow(lines, at, after);
        let (what, end) = if function { (What::Function, End::Arrow) } else { (What::Value, End::Nothing) };
        one(after, what, end)
    } else {
        None
    };
    found.into_iter().collect()
}

/// Whether `name = (…) =>` or `name = async (…) =>` starts here.
fn is_arrow(lines: &[&str], at: usize, after: &str) -> bool {
    let Some((_, value)) = after.split_once('=') else { return false };
    let value = without(value.trim_start(), &["async"]);
    if !value.starts_with(['(', '<']) && !word(value).is_some_and(|(_, rest)| rest.trim_start().starts_with("=>")) {
        return false;
    }
    lines[at..].iter().take(20).take_while(|line| !line.trim().is_empty()).any(|line| line.contains("=>"))
}

fn rust_export(lines: &[&str], at: usize, line: &str) -> Option<Export> {
    let rest = line.strip_prefix("pub ")?;
    let start = |after: &str| line.len() - after.len();
    let bare = without(rest, &["const", "async", "unsafe"]);
    if let Some(after) = bare.strip_prefix("fn ") {
        let signature = signature(lines, at, start(after), End::Body, Language::Rust);
        return Some(Export { name: word(after)?.0.to_owned(), what: What::Function, signature, at });
    }
    if let Some(after) = keyword(rest, &["struct", "enum", "union"]) {
        let signature = signature(lines, at, start(after), End::Block, Language::Rust);
        return Some(Export { name: word(after)?.0.to_owned(), what: What::Type, signature, at });
    }
    if let Some(after) = keyword(bare, &["trait", "type"]) {
        let signature = signature(lines, at, start(after), End::Brace, Language::Rust);
        return Some(Export { name: word(after)?.0.to_owned(), what: What::Type, signature, at });
    }
    let after = keyword(rest, &["const", "static"])?;
    Some(Export { name: word(after)?.0.to_owned(), what: What::Value, signature: String::new(), at })
}

fn python_export(lines: &[&str], at: usize, line: &str) -> Option<Export> {
    let rest = without(line, &["async"]);
    let (after, what) = match keyword(rest, &["def"]) {
        Some(after) => (after, What::Function),
        None => (keyword(rest, &["class"])?, What::Type),
    };
    let name = word(after)?.0;
    if name.starts_with('_') || name.starts_with("test_") {
        return None;
    }
    let signature = signature(lines, at, line.len() - after.len(), End::Colon, Language::Python);
    Some(Export { name: name.to_owned(), what, signature, at })
}

fn go_export(lines: &[&str], at: usize, line: &str) -> Option<Export> {
    let (mut after, what, end) = match line.strip_prefix("func ") {
        Some(after) => (after, What::Function, End::Body),
        None => (line.strip_prefix("type ")?, What::Type, End::Block),
    };
    if what == What::Function && after.starts_with('(') {
        after = after.split_once(") ")?.1;
    }
    let name = word(after)?.0;
    if !name.starts_with(char::is_uppercase) || is_go_test(name) {
        return None;
    }
    let signature = signature(lines, at, line.len() - after.len(), end, Language::Go);
    Some(Export { name: name.to_owned(), what, signature, at })
}

fn is_go_test(name: &str) -> bool {
    name.strip_prefix("Test").is_some_and(|rest| !rest.starts_with(char::is_lowercase))
}

/// Where a signature stops.
#[derive(Clone, Copy, PartialEq)]
enum End {
    Nothing,
    /// At the `{` or `;` after the parameters.
    Body,
    /// At the first `{` or `;`.
    Brace,
    /// After the braces close, or at `;`.
    Block,
    /// At `;`, or where the lines stop belonging together.
    Statement,
    /// At the `=>` after the parameters.
    Arrow,
    /// At the `:` outside all brackets.
    Colon,
}

/// Reads on from a column of the trimmed line `at` until the declaration ends or the lines do.
fn signature(lines: &[&str], at: usize, column: usize, end: End, language: Language) -> String {
    let mut out = String::new();
    let (mut depth, mut parameters, mut braces) = (0i32, false, false);
    let mut quote: Option<char> = None;
    'lines: for (ix, line) in lines.iter().enumerate().skip(at).take(60) {
        let text = if ix == at { line.trim_start().get(column..).unwrap_or_default() } else { line };
        if ix > at {
            let ended = end == End::Statement && depth == 0 && !out.trim_end().ends_with(['=', '|', '&']);
            if ended && !text.trim_start().starts_with(['|', '&', '?', ':']) {
                break;
            }
            out.push(' ');
        }
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if let Some(mark) = quote {
                out.push(c);
                if c == '\\' {
                    out.extend(chars.next());
                } else if c == mark {
                    quote = None;
                }
                continue;
            }
            let comment = match language {
                Language::Python => c == '#',
                _ => c == '/' && chars.peek() == Some(&'/'),
            };
            if comment {
                break;
            }
            if depth == 0 {
                let before = out.trim_end().chars().last();
                let stop = match end {
                    End::Body => c == ';' || (c == '{' && parameters && !before.is_some_and(|c| ":|&<,".contains(c))),
                    End::Brace => c == '{' || c == ';',
                    End::Block | End::Statement => c == ';',
                    End::Arrow => c == '=' && chars.peek() == Some(&'>'),
                    End::Colon => c == ':',
                    End::Nothing => true,
                };
                if stop {
                    break 'lines;
                }
            }
            out.push(c);
            match c {
                '"' | '`' => quote = Some(c),
                // In Rust and Go this starts a lifetime or a rune, not a longer text.
                '\'' if matches!(language, Language::Script | Language::Python) => quote = Some(c),
                '(' | '[' | '{' => {
                    depth += 1;
                    braces |= c == '{';
                }
                ')' | ']' | '}' => {
                    depth -= 1;
                    parameters |= c == ')' && depth == 0;
                    if end == End::Block && braces && depth == 0 {
                        break 'lines;
                    }
                }
                _ => {}
            }
        }
    }
    even(&out)
}

/// One space between words, none inside brackets' edges, and no trailing comma, so a signature
/// that was only wrapped differently reads the same.
pub(super) fn even(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    text.replace("( ", "(").replace(", )", ")").replace(",)", ")").replace(" )", ")").replace(", }", " }")
}

/// `NAME = value` with a name in capitals, on one line.
pub(super) fn constant<'a>(line: &'a str, language: Language) -> Option<(&'a str, &'a str)> {
    let line = line.trim_start();
    let line = match language {
        Language::Script => keyword(without(line, &["export"]), &["const", "let", "var"])?,
        Language::Rust => keyword(without(line, &["pub", "pub(crate)", "pub(super)"]), &["const", "static"])?,
        Language::Go => without(line, &["const", "var"]),
        Language::Python => line,
    };
    let (name, rest) = word(line)?;
    let capitals = name.len() > 1 && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    let (kind, value) = rest.split_once('=')?;
    if !capitals || !name.starts_with(|c: char| c.is_ascii_uppercase()) || value.starts_with(['=', '>']) {
        return None;
    }
    let typed = kind.trim();
    if !typed.is_empty() && !typed.starts_with(':') && language != Language::Go {
        return None;
    }
    let value = value.trim().trim_end_matches(';').trim();
    // An open bracket means that the value goes on below.
    (!value.is_empty() && !value.ends_with(['(', '[', '{'])).then_some((name, value))
}

/// Names of environment settings that a line reads.
pub(super) fn environment(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    for start in ["process.env.", "import.meta.env.", "Bun.env."] {
        found.extend(line.split(start).skip(1).filter_map(|rest| Some(word(rest)?.0.to_owned())));
    }
    for start in
        ["process.env[", "env::var(", "env::var_os(", "os.environ[", "os.environ.get(", "os.getenv(", "os.Getenv("]
    {
        found.extend(line.split(start).skip(1).filter(|rest| rest.starts_with(['"', '\''])).filter_map(quoted));
    }
    found.retain(|name| {
        name.len() > 1 && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    });
    found
}

pub(super) fn tests(lines: &[&str], language: Language) -> Vec<Test> {
    match language {
        Language::Script => lines.iter().enumerate().filter_map(|(at, line)| script_test(lines, at, line)).collect(),
        Language::Rust => rust_tests(lines),
        Language::Python => python_tests(lines),
        Language::Go => lines
            .iter()
            .enumerate()
            .filter_map(|(at, line)| {
                let name = word(line.strip_prefix("func ")?)?.0;
                is_go_test(name).then(|| Test { name: name.to_owned(), mark: Mark::Runs, at })
            })
            .collect(),
    }
}

fn script_test(lines: &[&str], at: usize, line: &str) -> Option<Test> {
    let line = line.trim_start();
    let (call, rest) = line.split_once('(')?;
    let mut parts = call.split('.');
    let base = parts.next()?;
    let mark = match parts.next() {
        None | Some("each" | "concurrent" | "sequential") => Mark::Runs,
        Some("skip" | "todo" | "skipIf") => Mark::Skipped,
        Some("only") => Mark::Alone,
        _ => return None,
    };
    let mark = match base {
        "test" | "it" => mark,
        "xit" | "xtest" => Mark::Skipped,
        "describe" if mark != Mark::Runs => mark,
        _ => return None,
    };
    let own = rest.trim_start();
    let name = match own.is_empty() {
        true => quoted(lines.get(at + 1)?.trim_start()),
        false if own.starts_with(['"', '\'', '`']) => quoted(own),
        false => quoted(own.split_once(")(").map(|(_, rest)| rest)?),
    }?;
    Some(Test { name, mark, at })
}

fn rust_tests(lines: &[&str]) -> Vec<Test> {
    let mut found = Vec::new();
    let mut pending: Option<Mark> = None;
    for (at, line) in lines.iter().enumerate() {
        let line = line.trim();
        if line.starts_with("#[") {
            if line == "#[test]" || line.contains("::test]") || line.contains("::test(") {
                pending = Some(pending.unwrap_or(Mark::Runs));
            } else if line.starts_with("#[ignore") {
                pending = Some(Mark::Skipped);
            }
            continue;
        }
        let Some(mark) = pending.take() else { continue };
        let Some(after) = without(line, &["pub", "async"]).strip_prefix("fn ") else { continue };
        if let Some((name, _)) = word(after) {
            found.push(Test { name: name.to_owned(), mark, at });
        }
    }
    found
}

fn python_tests(lines: &[&str]) -> Vec<Test> {
    let mut found = Vec::new();
    let mut skipped = false;
    for (at, line) in lines.iter().enumerate() {
        let line = line.trim();
        if line.starts_with('@') {
            skipped |= line.contains(".skip") || line.contains(".xfail");
            continue;
        }
        let name = without(line, &["async"]).strip_prefix("def ").and_then(word).map(|found| found.0);
        if let Some(name) = name.filter(|name| name.starts_with("test_")) {
            let mark = if skipped { Mark::Skipped } else { Mark::Runs };
            found.push(Test { name: name.to_owned(), mark, at });
        }
        skipped = false;
    }
    found
}

const METHODS: [(&str, &str); 7] = [
    ("get", "GET"),
    ("post", "POST"),
    ("put", "PUT"),
    ("patch", "PATCH"),
    ("delete", "DELETE"),
    ("options", "OPTIONS"),
    ("all", "ANY"),
];

/// Whether a variable is named like something that holds routes. A client such as `api.get` is not.
fn is_router(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(name.as_str(), "app" | "server" | "fastify" | "r") || name.ends_with("router") || name.ends_with("routes")
}

pub(super) fn routes(lines: &[&str], language: Language) -> (Vec<Route>, Vec<Mount>) {
    let (mut routes, mut mounts) = (Vec::new(), Vec::new());
    for (at, line) in lines.iter().enumerate() {
        let line = line.trim();
        if line.starts_with("//") || line.starts_with('#') || line.starts_with('*') {
            continue;
        }
        let line = if language == Language::Python {
            let Some(line) = line.strip_prefix('@') else { continue };
            line
        } else {
            line
        };
        let Some((on, rest)) = word(line).or(line.starts_with('.').then_some(("", line))) else { continue };
        let Some((call, inside)) = rest.strip_prefix('.').and_then(|rest| rest.split_once('(')) else { continue };
        let own =
            if inside.trim().is_empty() { lines.get(at + 1).map_or("", |line| line.trim()) } else { inside.trim() };
        let Some(path) = quoted(own).filter(|path| path.starts_with('/') && own.starts_with(['"', '\'', '`'])) else {
            continue;
        };
        let after = own.get(path.len() + 2..).unwrap_or_default().trim_start_matches([',', ' ']);
        if call == "route" && language == Language::Rust {
            routes.extend(
                METHODS.iter().filter(|(name, _)| after.contains(&format!("{name}("))).map(|(_, method)| Route {
                    method,
                    path: path.clone(),
                    on: String::new(),
                    at,
                }),
            );
            continue;
        }
        if !on.is_empty() && !is_router(on) {
            continue;
        }
        if matches!(call, "route" | "use" | "register" | "mount") {
            if let Some((router, _)) = word(after).filter(|(name, _)| is_router(name)) {
                mounts.push(Mount { path, router: router.to_owned(), at });
            }
            continue;
        }
        if let Some((_, method)) = METHODS.iter().find(|(name, _)| *name == call) {
            routes.push(Route { method, path, on: on.to_owned(), at });
        }
    }
    (routes, mounts)
}

/// Names of parameters that only the new signature has, when nothing else differs.
pub(super) fn new_parameters(old: &str, new: &str) -> Vec<String> {
    let start: usize = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    let end: usize = old[start..]
        .chars()
        .rev()
        .zip(new[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    if start + end != old.len() {
        return Vec::new();
    }
    let added = &new[start..new.len() - end];
    let depth = new[..start].chars().fold(0i32, |depth, c| depth + i32::from(c == '(') - i32::from(c == ')'));
    if depth < 1 {
        return Vec::new();
    }
    let mut names = Vec::new();
    let mut nested = 0;
    for piece in added.split_inclusive([',', ';', '{', '}', '(', ')', '<', '>']) {
        if nested == 0
            && let Some((name, _)) = piece.split_once(':')
        {
            let name = name.trim().trim_end_matches('?').trim_start_matches("mut ");
            if !name.is_empty() && name.chars().all(is_word) {
                names.push(name.to_owned());
            }
        }
        nested += i32::from(piece.ends_with(['{', '(', '<'])) - i32::from(piece.ends_with(['}', ')', '>']));
        nested = nested.max(0);
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(text: &str) -> Vec<Export> {
        exports(&text.lines().collect::<Vec<_>>(), Language::Script)
    }

    #[test]
    fn reads_script_exports() {
        let found = script(
            "export async function a(x: { y: number }, z = \")\"): Promise<{ ok: boolean }> { return 1 }\n\
             export const b = async (\n  one: string,\n  two: number,\n): Promise<void> => {\n\
             };\nexport const c = new Map();\nexport interface D {\n  id: string;\n}\nexport type E =\n  | \"x\"\n  | \"y\";\n\
             export { f as g, type H } from \"./f\";\nconst hidden = () => 1;\n",
        );
        let short: Vec<_> = found.iter().map(|export| (export.name.as_str(), export.signature.as_str())).collect();
        assert_eq!(
            short,
            [
                ("a", "a(x: { y: number }, z = \")\"): Promise<{ ok: boolean }>"),
                ("b", "b = async (one: string, two: number): Promise<void>"),
                ("c", ""),
                ("D", "D { id: string; }"),
                ("E", "E = | \"x\" | \"y\""),
                ("g", ""),
                ("H", ""),
            ]
        );
    }

    #[test]
    fn reads_other_languages() {
        let rust: Vec<&str> =
            "pub fn a<'a>(x: &'a str) -> Vec<u8> {\npub(crate) fn no() {}\n    pub const fn b(&self) -> u32 { 1 }\npub struct C;\npub const D: u8 = 1;"
                .lines()
                .collect();
        let found = exports(&rust, Language::Rust);
        let short: Vec<_> = found.iter().map(|export| (export.name.as_str(), export.signature.as_str())).collect();
        assert_eq!(short, [("a", "a<'a>(x: &'a str) -> Vec<u8>"), ("b", "b(&self) -> u32"), ("C", "C"), ("D", "")]);
        let python = exports(&["def run(a: int = 1) -> str:", "def _no():", "    def inner():"], Language::Python);
        assert_eq!(python.len(), 1);
        assert_eq!(python[0].signature, "run(a: int = 1) -> str");
        let go = exports(&["func (s *Store) Get(id string) (Item, error) {", "func get() {"], Language::Go);
        assert_eq!(go.len(), 1);
        assert_eq!(go[0].signature, "Get(id string) (Item, error)");
    }

    #[test]
    fn reads_tests_and_whether_they_run() {
        let lines =
            ["it.only('one', () => {", "test.each([1])(\"two\", () => {", "testing(\"no\")", "xit(", "  \"three\","];
        let short: Vec<_> = tests(&lines, Language::Script).into_iter().map(|test| (test.name, test.mark)).collect();
        assert_eq!(short, [("one".into(), Mark::Alone), ("two".into(), Mark::Runs), ("three".into(), Mark::Skipped)]);
        let lines = ["#[test]", "#[ignore = \"slow\"]", "fn a() {", "#[tokio::test]", "async fn b() {", "fn c() {"];
        let short: Vec<_> = tests(&lines, Language::Rust).into_iter().map(|test| (test.name, test.mark)).collect();
        assert_eq!(short, [("a".into(), Mark::Skipped), ("b".into(), Mark::Runs)]);
    }

    #[test]
    fn a_client_call_is_not_a_route() {
        let lines = ["app.get(\"/a\", list)", "api.get(\"/b\", list)", "cache.get(\"c\")", "app.use(\"/d\", guard)"];
        let (routes, mounts) = routes(&lines, Language::Script);
        assert_eq!(routes.len(), 1);
        assert!(mounts.is_empty());
        let (routes, _) = super::routes(&[".route(\"/x\", get(a).post(b))"], Language::Rust);
        assert_eq!(routes.iter().map(|route| route.method).collect::<Vec<_>>(), ["GET", "POST"]);
    }

    #[test]
    fn names_only_new_parameters() {
        assert_eq!(new_parameters("f(a: X)", "f(a: X, b?: { c: Y }, d: Z)"), ["b", "d"]);
        assert!(new_parameters("f(a: X)", "f(a: X): { ok: boolean }").is_empty());
        assert!(new_parameters("f(a: X)", "f(a: Y, b: Z)").is_empty());
    }

    #[test]
    fn reads_constants_and_settings() {
        assert_eq!(constant("export const MAX_AGE: number = 60 * 2;", Language::Script), Some(("MAX_AGE", "60 * 2")));
        assert_eq!(constant("const max = 2;", Language::Script), None);
        assert_eq!(constant("if MAX == 2 {", Language::Go), None);
        assert_eq!(environment("process.env.PORT ?? os.getenv(\"HOST\")"), ["PORT", "HOST"]);
    }
}
