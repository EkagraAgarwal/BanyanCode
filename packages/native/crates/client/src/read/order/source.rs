//! A light reading of source text: words, strings, imports and top-level names. It is no parser,
//! so callers say what was seen and not what the code means.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    Script,
    Rust,
    Python,
    Go,
}

impl Language {
    pub fn of(path: &str) -> Option<Self> {
        Some(match path.rsplit('/').next()?.rsplit_once('.')?.1 {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" | "vue" | "svelte" | "astro" => Self::Script,
            "rs" => Self::Rust,
            "py" | "pyi" => Self::Python,
            "go" => Self::Go,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token<'a> {
    Word(&'a str),
    /// What stands between the quotes.
    Text(&'a str),
    Mark(u8),
}

/// Something another file provides, as the importing file writes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Import {
    /// `import { a, b } from "./x"`. No names means the whole module.
    Script { from: String, names: Vec<String> },
    /// `crate::a::b::Name`, with `super` counted against inline modules already.
    Rust(Vec<String>),
    /// `from ..a.b import name`: two dots, `a.b` and the name.
    Python { dots: usize, module: Vec<String>, name: Option<String> },
    /// The names used as `package.Name`.
    Go { package: String, names: Vec<String> },
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// The position after a template string that starts at `at`, with the templates inside it.
fn template_end(bytes: &[u8], mut at: usize) -> usize {
    // One entry per open template: how many braces of its `${` part are open.
    let mut open = vec![0usize];
    at += 1;
    while let (Some(&byte), Some(depth)) = (bytes.get(at), open.last_mut()) {
        match byte {
            b'\\' => at += 1,
            b'`' if *depth == 0 => {
                open.pop();
                if open.is_empty() {
                    return at + 1;
                }
            }
            b'`' => open.push(0),
            b'$' if *depth == 0 && bytes.get(at + 1) == Some(&b'{') => {
                *depth = 1;
                at += 1;
            }
            b'{' if *depth > 0 => *depth += 1,
            b'}' if *depth > 0 => *depth -= 1,
            _ => {}
        }
        at += 1;
    }
    bytes.len()
}

/// The position after a quoted string, which ends at the line's end when its quote is missing.
fn quote_end(bytes: &[u8], at: usize) -> usize {
    let quote = bytes[at];
    let mut end = at + 1;
    while let Some(&byte) = bytes.get(end) {
        match byte {
            b'\\' => end += 1,
            b'\n' => return end,
            _ if byte == quote => return end + 1,
            _ => {}
        }
        end += 1;
    }
    bytes.len()
}

fn find(bytes: &[u8], from: usize, what: &[u8]) -> usize {
    bytes
        .get(from..)
        .and_then(|rest| rest.windows(what.len().max(1)).position(|window| window == what))
        .map_or(bytes.len(), |found| from + found + what.len())
}

/// Words, strings and marks, without comments. Python also gets its line ends.
pub fn tokens(text: &str, language: Language) -> Vec<Token<'_>> {
    let bytes = text.as_bytes();
    let mut found = Vec::with_capacity(bytes.len() / 5);
    let (mut at, mut depth) = (0, 0i32);
    while let Some(&byte) = bytes.get(at) {
        let next = bytes.get(at + 1).copied().unwrap_or(0);
        if language == Language::Python && byte == b'#' {
            at = find(bytes, at, b"\n").saturating_sub(1).max(at + 1);
            continue;
        }
        if language != Language::Python && byte == b'/' && next == b'/' {
            at = find(bytes, at, b"\n");
            continue;
        }
        if language != Language::Python && byte == b'/' && next == b'*' {
            at = find(bytes, at + 2, b"*/");
            continue;
        }
        if is_word(byte) {
            let start = at;
            while bytes.get(at).copied().is_some_and(is_word) {
                at += 1;
            }
            let word = &text[start..at];
            if language == Language::Rust && matches!(word, "r" | "br" | "cr") {
                let hashes = bytes[at..].iter().take_while(|&&byte| byte == b'#').count();
                if bytes.get(at + hashes) == Some(&b'"') {
                    let close = [b"\"".as_slice(), &vec![b'#'; hashes]].concat();
                    at = find(bytes, at + hashes + 1, &close);
                    found.push(Token::Text(""));
                    continue;
                }
            }
            found.push(Token::Word(word));
            continue;
        }
        let start = at;
        match byte {
            b'"' | b'\'' if language == Language::Python && bytes[at..].starts_with(&[byte; 3]) => {
                at = find(bytes, at + 3, &[byte; 3]);
                found.push(Token::Text(""));
            }
            b'\'' if language == Language::Rust => {
                let ends = if next == b'\\' {
                    Some(quote_end(bytes, at))
                } else {
                    let size = text[at + 1..].chars().next().map_or(0, char::len_utf8);
                    (bytes.get(at + 1 + size) == Some(&b'\'')).then_some(at + 2 + size)
                };
                // Without a closing quote it is a lifetime.
                at = ends.unwrap_or(at + 1);
            }
            b'"' if language == Language::Rust => {
                at += 1;
                while bytes.get(at).is_some_and(|&byte| byte != b'"') {
                    at += 1 + usize::from(bytes[at] == b'\\');
                }
                at = (at + 1).min(bytes.len());
                found.push(Token::Text(""));
            }
            b'"' | b'\'' => {
                at = quote_end(bytes, at).min(bytes.len());
                let end = if at > start + 1 && bytes[at - 1] == byte { at - 1 } else { at };
                found.push(Token::Text(text.get(start + 1..end).unwrap_or("")));
            }
            b'`' if language == Language::Script => {
                at = template_end(bytes, at).min(bytes.len());
                found.push(Token::Text(""));
            }
            b'`' if language == Language::Go => {
                at = find(bytes, at + 1, b"`");
                found.push(Token::Text(text.get(start + 1..at.saturating_sub(1)).unwrap_or("")));
            }
            b'/' if language == Language::Script && starts_pattern(found.last()) => at = pattern_end(bytes, at),
            b'\n' => {
                if language == Language::Python && depth == 0 {
                    found.push(Token::Mark(b'\n'));
                }
                at += 1;
            }
            _ => {
                match byte {
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' => depth = (depth - 1).max(0),
                    b'\\' if next == b'\n' => at += 1,
                    _ => {}
                }
                if !byte.is_ascii_whitespace() {
                    found.push(Token::Mark(byte));
                }
                at += 1;
            }
        }
    }
    found
}

/// Whether a slash after this begins a regular expression and not a division.
fn starts_pattern(before: Option<&Token>) -> bool {
    match before {
        None => true,
        Some(Token::Mark(mark)) => !matches!(mark, b')' | b']' | b'}' | b'<'),
        Some(Token::Word(word)) => matches!(*word, "return" | "typeof" | "case" | "in" | "of"),
        Some(Token::Text(_)) => false,
    }
}

fn pattern_end(bytes: &[u8], at: usize) -> usize {
    let (mut end, mut set) = (at + 1, false);
    while let Some(&byte) = bytes.get(end) {
        match byte {
            b'\\' => end += 1,
            b'[' => set = true,
            b']' => set = false,
            b'/' if !set => return end + 1,
            b'\n' => return at + 1,
            _ => {}
        }
        end += 1;
    }
    at + 1
}

pub fn imports(text: &str, language: Language) -> Vec<Import> {
    let tokens = tokens(text, language);
    match language {
        Language::Script => script_imports(&tokens),
        Language::Rust => rust_imports(&tokens),
        Language::Python => python_imports(&tokens),
        Language::Go => go_imports(&tokens),
    }
}

fn script_imports(tokens: &[Token]) -> Vec<Import> {
    let mut found = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        let Token::Text(from) = token else { continue };
        let before = |back: usize| at.checked_sub(back).and_then(|ix| tokens.get(ix));
        let whole = match (before(2), before(1)) {
            (_, Some(Token::Word("import"))) => true,
            (Some(Token::Word("import" | "require")), Some(Token::Mark(b'('))) => true,
            (_, Some(Token::Word("from"))) => false,
            _ => continue,
        };
        let names = if whole { Some(Vec::new()) } else { clause(&tokens[..at - 1]) };
        if let Some(names) = names {
            found.push(Import::Script { from: (*from).to_owned(), names });
        }
    }
    found
}

/// The names between `import` or `export` and `from`, as the other file calls them.
fn clause(before: &[Token]) -> Option<Vec<String>> {
    let start =
        before.iter().rposition(|token| matches!(token, Token::Word("import" | "export") | Token::Mark(b';')))?;
    let clause = &before[start + 1..];
    if matches!(before[start], Token::Mark(_)) {
        return None;
    }
    if clause.contains(&Token::Mark(b'*')) {
        return Some(Vec::new());
    }
    let (mut names, mut inside, mut fresh) = (Vec::new(), false, true);
    for (at, token) in clause.iter().enumerate() {
        match token {
            Token::Mark(b'{') => (inside, fresh) = (true, true),
            Token::Mark(b'}') => inside = false,
            Token::Mark(b',') => fresh = true,
            Token::Word("type") if matches!(clause.get(at + 1), Some(Token::Word(_) | Token::Mark(b'{'))) => {}
            Token::Word(name) if fresh => {
                names.push(if inside { (*name).to_owned() } else { "default".to_owned() });
                fresh = false;
            }
            _ => {}
        }
    }
    Some(names)
}

fn rust_imports(tokens: &[Token]) -> Vec<Import> {
    let mut paths: Vec<Vec<String>> = Vec::new();
    // What a `use` lets the rest of the file write shorter.
    let mut short: Vec<(String, Vec<String>)> = Vec::new();
    let mut modules: Vec<&str> = Vec::new();
    // The brace depth at which each inline module closes.
    let (mut inline, mut depth) = (Vec::new(), 0usize);
    let mut at = 0;
    while at < tokens.len() {
        match tokens[at] {
            Token::Mark(b'{') => depth += 1,
            Token::Mark(b'}') => {
                depth = depth.saturating_sub(1);
                if inline.last() == Some(&depth) {
                    inline.pop();
                }
            }
            Token::Word("mod") => {
                if let (Some(Token::Word(name)), Some(Token::Mark(mark))) = (tokens.get(at + 1), tokens.get(at + 2)) {
                    if *mark == b';' {
                        modules.push(name);
                    } else if *mark == b'{' {
                        inline.push(depth);
                    }
                    at += 1;
                }
            }
            Token::Word("use") => {
                let mut tree = Vec::new();
                at = use_tree(tokens, at + 1, &[], &mut tree);
                for (path, name) in tree {
                    let Some(path) = outward(path, inline.len()) else { continue };
                    if let Some(name) = name {
                        short.push((name, path.clone()));
                    }
                    paths.push(path);
                }
                continue;
            }
            Token::Word(first) if tokens.get(at + 1) == Some(&Token::Mark(b':')) => {
                let mut path = vec![first.to_owned()];
                while let (Some(Token::Mark(b':')), Some(Token::Mark(b':')), Some(Token::Word(next))) =
                    (tokens.get(at + 1), tokens.get(at + 2), tokens.get(at + 3))
                {
                    path.push((*next).to_owned());
                    at += 3;
                }
                if path.len() > 1
                    && let Some(path) = outward(path, inline.len())
                {
                    paths.push(path);
                }
            }
            _ => {}
        }
        at += 1;
    }
    let mut found: Vec<Vec<String>> = paths
        .into_iter()
        .filter_map(|path| {
            let first = path.first()?.as_str();
            if let Some((_, long)) = short.iter().find(|(name, long)| name == first && long.first() != path.first()) {
                return Some([long.as_slice(), &path[1..]].concat());
            }
            if modules.contains(&first) {
                return Some([&["self".to_owned()], path.as_slice()].concat());
            }
            Some(path)
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    found.into_iter().map(Import::Rust).collect()
}

/// `super` inside an inline module names this file and not the one above it.
fn outward(mut path: Vec<String>, inline: usize) -> Option<Vec<String>> {
    let ups = path.iter().take_while(|part| *part == "super").count();
    if inline == 0 || ups == 0 {
        return Some(path);
    }
    path.drain(..ups.min(inline));
    (ups > inline).then_some(path)
}

/// Reads `a::{b, c as d}` from `at` on into full paths and the names they get here.
fn use_tree(
    tokens: &[Token],
    mut at: usize,
    before: &[String],
    found: &mut Vec<(Vec<String>, Option<String>)>,
) -> usize {
    let mut path = before.to_vec();
    let mut grouped = false;
    while let Some(token) = tokens.get(at) {
        match token {
            Token::Word("as") => {
                if let Some(Token::Word(name)) = tokens.get(at + 1) {
                    found.push((std::mem::take(&mut path), Some((*name).to_owned())));
                    grouped = true;
                    at += 1;
                }
            }
            Token::Word("self") if !path.is_empty() => {}
            Token::Word(name) => path.push((*name).to_owned()),
            Token::Mark(b'*') => {
                found.push((std::mem::take(&mut path), None));
                grouped = true;
            }
            Token::Mark(b'{') => {
                at += 1;
                while !matches!(tokens.get(at), None | Some(Token::Mark(b'}' | b';'))) {
                    let before = at;
                    at = use_tree(tokens, at, &path, found);
                    // Skips the comma, and anything that is no path so that broken code still ends.
                    if at == before || tokens.get(at) == Some(&Token::Mark(b',')) {
                        at += 1;
                    }
                }
                grouped = true;
            }
            Token::Mark(b':') => {}
            _ => break,
        }
        at += 1;
    }
    if !grouped && path.len() > before.len().min(1) {
        let name = path.last().cloned();
        found.push((path, name));
    }
    at
}

fn python_imports(tokens: &[Token]) -> Vec<Import> {
    let mut found = Vec::new();
    for line in tokens.split(|token| matches!(token, Token::Mark(b'\n' | b';'))) {
        match line.first() {
            Some(Token::Word("import")) => {
                for part in line[1..].split(|token| *token == Token::Mark(b',')) {
                    let module = dotted(part);
                    if !module.is_empty() {
                        found.push(Import::Python { dots: 0, module, name: None });
                    }
                }
            }
            Some(Token::Word("from")) => {
                let dots = line[1..].iter().take_while(|token| **token == Token::Mark(b'.')).count();
                let Some(split) = line.iter().position(|token| *token == Token::Word("import")) else { continue };
                let module = dotted(line.get(1 + dots..split).unwrap_or(&[]));
                for part in line[split + 1..].split(|token| *token == Token::Mark(b',')) {
                    let name = part.iter().find_map(|token| match token {
                        Token::Word(name) => Some((*name).to_owned()),
                        _ => None,
                    });
                    if name.is_some() || part.contains(&Token::Mark(b'*')) {
                        found.push(Import::Python { dots, module: module.clone(), name });
                    }
                }
            }
            _ => {}
        }
    }
    found
}

fn dotted(tokens: &[Token]) -> Vec<String> {
    tokens
        .iter()
        .take_while(|token| **token != Token::Word("as"))
        .filter_map(|token| match token {
            Token::Word(name) => Some((*name).to_owned()),
            _ => None,
        })
        .collect()
}

fn go_imports(tokens: &[Token]) -> Vec<Import> {
    let mut packages: Vec<(String, String)> = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        if tokens[at] == Token::Word("import") {
            let group = tokens.get(at + 1) == Some(&Token::Mark(b'('));
            at += 1 + usize::from(group);
            let mut alias = None;
            while let Some(token) = tokens.get(at) {
                match token {
                    Token::Word(name) => alias = Some((*name).to_owned()),
                    Token::Text(path) => {
                        let last = path.rsplit('/').next().unwrap_or(path).to_owned();
                        packages.push((alias.take().unwrap_or(last), (*path).to_owned()));
                        if !group {
                            break;
                        }
                    }
                    Token::Mark(b'.') => alias = None,
                    _ => break,
                }
                at += 1;
            }
        }
        at += 1;
    }
    packages
        .into_iter()
        .map(|(alias, package)| {
            let mut names: Vec<String> = tokens
                .windows(3)
                .filter_map(|three| match three {
                    [Token::Word(owner), Token::Mark(b'.'), Token::Word(name)] if *owner == alias => {
                        Some((*name).to_owned())
                    }
                    _ => None,
                })
                .collect();
            names.sort_unstable();
            names.dedup();
            Import::Go { package, names }
        })
        .collect()
}

/// A name a line declares, and whether other files can use it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declared {
    pub name: String,
    pub exported: bool,
}

/// What an unindented line declares.
pub fn declared(line: &str, language: Language) -> Vec<Declared> {
    if line.starts_with([' ', '\t']) {
        return Vec::new();
    }
    let tokens = tokens(line, language);
    let one = |name: &str, exported: bool| vec![Declared { name: name.to_owned(), exported }];
    let word = |at: usize| match tokens.get(at) {
        Some(Token::Word(word)) => Some(*word),
        _ => None,
    };
    let after = |keywords: &[&str], limit: usize| {
        (0..tokens.len().min(limit)).find(|&at| word(at).is_some_and(|word| keywords.contains(&word)))
    };
    match language {
        Language::Script => {
            let exported = word(0) == Some("export");
            if exported && tokens.get(1) == Some(&Token::Mark(b'{')) {
                return tokens[2..]
                    .split(|token| *token == Token::Mark(b','))
                    .filter_map(|part| {
                        let end = part.iter().position(|token| *token == Token::Mark(b'}')).unwrap_or(part.len());
                        part[..end].iter().rev().find_map(|token| match token {
                            Token::Word(name) => Some(Declared { name: (*name).to_owned(), exported: true }),
                            _ => None,
                        })
                    })
                    .collect();
            }
            if word(0) == Some("exports") && tokens.get(1) == Some(&Token::Mark(b'.')) {
                return word(2).map_or(Vec::new(), |name| one(name, true));
            }
            if exported && word(1) == Some("default") {
                return one("default", true);
            }
            let kinds = ["function", "class", "interface", "type", "enum", "namespace", "const", "let", "var"];
            let Some(mut at) = after(&kinds, 5) else { return Vec::new() };
            if word(at) == Some("const") && word(at + 1) == Some("enum") {
                at += 1;
            }
            at += usize::from(tokens.get(at + 1) == Some(&Token::Mark(b'*')));
            word(at + 1).map_or(Vec::new(), |name| one(name, exported))
        }
        Language::Rust => {
            if word(0) == Some("impl") {
                let end = tokens.iter().position(|token| matches!(token, Token::Mark(b'{') | Token::Word("where")));
                let head = &tokens[..end.unwrap_or(tokens.len())];
                let from = head.iter().position(|token| *token == Token::Word("for")).map_or(1, |at| at + 1);
                let mut generic = 0;
                let name = head.iter().skip(from).find_map(|token| match token {
                    Token::Mark(b'<') => {
                        generic += 1;
                        None
                    }
                    Token::Mark(b'>') => {
                        generic -= 1;
                        None
                    }
                    Token::Word(name) if generic == 0 => Some(*name),
                    _ => None,
                });
                return name.map_or(Vec::new(), |name| one(name, true));
            }
            let kinds = ["fn", "struct", "enum", "trait", "type", "static", "const", "union", "mod"];
            let Some(mut at) = after(&kinds, 9) else { return Vec::new() };
            if word(at) == Some("const") && matches!(word(at + 1), Some("fn" | "unsafe")) {
                at = after(&["fn"], 9).unwrap_or(at);
            }
            word(at + 1).map_or(Vec::new(), |name| one(name, word(0) == Some("pub")))
        }
        Language::Python => {
            if let Some(at) = after(&["def", "class"], 2) {
                return word(at + 1).map_or(Vec::new(), |name| one(name, !name.starts_with('_')));
            }
            match (word(0), tokens.get(1), tokens.get(2)) {
                (Some(name), Some(Token::Mark(b'=' | b':')), next) if next != Some(&Token::Mark(b'=')) => {
                    let known = matches!(name, "if" | "else" | "try" | "for" | "while" | "with" | "finally" | "except");
                    if known { Vec::new() } else { one(name, !name.starts_with('_')) }
                }
                _ => Vec::new(),
            }
        }
        Language::Go => {
            let upper = |name: &str| name.starts_with(char::is_uppercase);
            let Some(at) = after(&["func", "type", "var", "const"], 1) else { return Vec::new() };
            let mut at = at + 1;
            if tokens.get(at) == Some(&Token::Mark(b'(')) {
                if word(0) != Some("func") {
                    return Vec::new();
                }
                at = tokens.iter().position(|token| *token == Token::Mark(b')')).map_or(tokens.len(), |end| end + 1);
            }
            word(at).map_or(Vec::new(), |name| one(name, upper(name)))
        }
    }
}

/// The top-level declaration a line belongs to, going by indentation.
pub fn enclosing(lines: &[&str], line: usize, language: Language) -> Option<Declared> {
    let mut at = line;
    let mut own = true;
    loop {
        let text = lines.get(at)?;
        let closes = text.starts_with(['}', ')', ']']);
        if !text.trim().is_empty() && !text.starts_with([' ', '\t']) && (own || !closes) {
            if let Some(found) = declared(text, language).into_iter().next() {
                return Some(found);
            }
            if !closes {
                return None;
            }
        }
        // A closed brace above means the line stands outside whatever it closed.
        if !own && text.starts_with('}') {
            return None;
        }
        own = false;
        at = at.checked_sub(1)?;
    }
}

/// Whether a changed line holds only a comment or nothing.
pub fn is_comment(line: &str, language: Language) -> bool {
    let line = line.trim();
    match language {
        _ if line.is_empty() => true,
        Language::Python => line.starts_with('#'),
        Language::Script => ["//", "/*", "* ", "*/"].iter().any(|start| line.starts_with(start)) || line == "*",
        Language::Rust | Language::Go => line.starts_with("//"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(text: &str) -> Vec<(String, Vec<String>)> {
        imports(text, Language::Script)
            .into_iter()
            .map(|import| match import {
                Import::Script { from, names } => (from, names),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn reads_the_ways_a_script_imports() {
        let text = r#"
import a, { b as c, type D } from "./one";
import type { E } from './two';
import * as all from "./three";
import "./four";
export { f } from "./five";
export * from "./six";
const g = await import("./seven");
const h = require("./eight");
// import x from "./no";
const i = `import y from "./no" ${`${"}"} from "./no"`}`;
const j = Array.from("./no"), k = /["'`]/.test("a");
import { l } from "./nine"
"#;
        let found = script(text);
        let from: Vec<&str> = found.iter().map(|(from, _)| from.as_str()).collect();
        assert_eq!(from, ["./one", "./two", "./three", "./four", "./five", "./six", "./seven", "./eight", "./nine"],);
        assert_eq!(found[0].1, ["default", "b", "D"]);
        assert_eq!(found[1].1, ["E"]);
        assert!(found[2].1.is_empty());
        assert_eq!(found[8].1, ["l"]);
    }

    #[test]
    fn reads_rust_paths_through_their_short_names() {
        let text = r##"
mod child;
use crate::git::{self, Scope, diff::{Hunk as Piece}};
use super::other::*;
const A: &str = r#"use crate::no::No;"#;
fn a<'a>(x: &'a str) { git::open(Piece::new('"')); child::run(); std::mem::drop(x) }
#[cfg(test)]
mod tests { use super::*; use super::super::above::Up; }
"##;
        let found: Vec<String> = imports(text, Language::Rust)
            .into_iter()
            .map(|import| match import {
                Import::Rust(path) => path.join("::"),
                other => panic!("{other:?}"),
            })
            .collect();
        for path in [
            "crate::git",
            "crate::git::Scope",
            "crate::git::diff::Hunk",
            "crate::git::diff::Hunk::new",
            "crate::git::open",
            "self::child::run",
            "super::other",
            "super::above::Up",
        ] {
            assert!(found.iter().any(|other| other == path), "{path} is not in {found:?}");
        }
        assert!(!found.iter().any(|path| path.contains("no::No")), "{found:?}");
    }

    #[test]
    fn reads_python_and_go() {
        let text = "\"\"\"\nimport no\n\"\"\"\nimport a.b as c, d\nfrom ..e import (\n  f,\n  g as h,  # note\n)\nfrom . import i\n";
        let found = imports(text, Language::Python);
        assert_eq!(found.len(), 5);
        let name = |name: &str| Some(name.to_owned());
        assert_eq!(found[3], Import::Python { dots: 2, module: vec!["e".into()], name: name("g") });
        assert_eq!(found[4], Import::Python { dots: 1, module: vec![], name: name("i") });
        let text =
            "package a\nimport (\n\t\"fmt\"\n\tst \"x.dev/m/store\"\n)\nfunc A() { st.Open(); fmt.Println(st.Max) }\n";
        let found = imports(text, Language::Go);
        assert_eq!(found[1], Import::Go { package: "x.dev/m/store".into(), names: vec!["Max".into(), "Open".into()] });
    }

    #[test]
    fn names_what_a_line_declares() {
        let name = |line: &str, language| {
            declared(line, language).into_iter().map(|found| (found.name, found.exported)).collect::<Vec<_>>()
        };
        let yes = |name: &str| vec![(name.to_owned(), true)];
        assert_eq!(name("export async function run() {", Language::Script), yes("run"));
        assert_eq!(name("export default class A {", Language::Script), yes("default"));
        assert_eq!(name("export { a, b as c } from \"./x\"", Language::Script).len(), 2);
        assert_eq!(name("const a = 1;", Language::Script), [("a".to_owned(), false)]);
        assert_eq!(name("pub(crate) const fn size() -> u32 {", Language::Rust), yes("size"));
        assert_eq!(name("impl<T: Copy> Show for Card<T> {", Language::Rust), yes("Card"));
        assert_eq!(name("async def _go():", Language::Python), [("_go".to_owned(), false)]);
        assert_eq!(name("func (s *Store) Open() error {", Language::Go), yes("Open"));
        assert!(name("return a;", Language::Script).is_empty());
    }

    #[test]
    fn finds_the_function_around_a_line() {
        let text =
            "import a\n\nexport function one(\n  x: number,\n): number {\n  return x;\n}\n\nconst two = 2;\nrun();";
        let lines: Vec<&str> = text.split('\n').collect();
        let around = |line| enclosing(&lines, line, Language::Script).map(|found| found.name);
        assert_eq!(around(5).as_deref(), Some("one"));
        assert_eq!(around(3).as_deref(), Some("one"));
        assert_eq!(around(6).as_deref(), Some("one"));
        assert_eq!(around(7), None);
        assert_eq!(around(8).as_deref(), Some("two"));
        assert_eq!(around(9), None);
    }
}
