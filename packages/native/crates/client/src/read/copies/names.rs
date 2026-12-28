//! Function names: finding them in tokens, and telling when two mean the same.

use super::tokens::{NAME, Token};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Named<'a> {
    pub name: &'a str,
    /// Index of the name's token.
    pub at: usize,
}

/// Every named function that starts in these tokens.
pub fn functions<'a>(tokens: &[Token], text: &'a str) -> Vec<Named<'a>> {
    let word = |ix: usize| {
        tokens.get(ix).and_then(|token| text.get(token.from as usize..token.to as usize)).unwrap_or_default()
    };
    let is_name = |ix: usize| tokens.get(ix).is_some_and(|token| token.class == NAME);
    let mut found = Vec::new();
    for (ix, token) in tokens.iter().enumerate() {
        if !token.is_keyword() {
            continue;
        }
        let at = match word(ix) {
            "fn" | "def" | "function" => ix + 1,
            // Go writes the receiver before the name.
            "func" if word(ix + 1) == "(" => match (ix + 2..ix + 12).find(|&at| word(at) == ")") {
                Some(close) => close + 1,
                None => continue,
            },
            "func" => ix + 1,
            "const" | "let" if word(ix + 2) == "=" && is_arrow(tokens, ix + 3, &word) => ix + 1,
            _ => continue,
        };
        if is_name(at) {
            found.push(Named { name: word(at), at });
        }
    }
    found
}

/// Whether `(a, b) =>`, `async a =>` or `function (` starts here.
fn is_arrow<'a>(tokens: &[Token], at: usize, word: &impl Fn(usize) -> &'a str) -> bool {
    let at = at + usize::from(word(at) == "async");
    if word(at) == "function" || word(at + 1) == "=>" {
        return true;
    }
    if word(at) != "(" {
        return false;
    }
    let mut depth = 0;
    for ix in at..tokens.len().min(at + 80) {
        match word(ix) {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            // A return type may stand between the parameters and the arrow.
            return (ix + 1..ix + 12).take_while(|&ix| !matches!(word(ix), ";" | "")).any(|ix| word(ix) == "=>");
        }
    }
    false
}

/// What a name means, so that two names can be compared: its words in one spelling, with verbs
/// that mean the same as one verb and without words that add nothing. None when too little is left.
pub fn meaning(name: &str) -> Option<String> {
    let mut words = words(name).into_iter();
    let verb = verb(words.next()?);
    let mut rest: Vec<String> = words.map(|word| spelling(&word)).filter(|word| !vague(word)).collect();
    if rest.is_empty() || matches!(verb.as_str(), "test" | "main" | "on" | "it" | "should" | "with") {
        return None;
    }
    rest.sort();
    rest.dedup();
    Some(format!("{verb} {}", rest.join(" ")))
}

fn words(name: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let letters: Vec<char> = name.chars().collect();
    let mut open = false;
    for (ix, &letter) in letters.iter().enumerate() {
        if !letter.is_alphanumeric() {
            open = false;
            continue;
        }
        let before = ix.checked_sub(1).and_then(|ix| letters.get(ix)).copied().unwrap_or('_');
        let after = letters.get(ix + 1).copied().unwrap_or('_');
        let starts = letter.is_uppercase() && (before.is_lowercase() || before.is_numeric() || after.is_lowercase());
        if !open || starts {
            words.push(String::new());
            open = true;
        }
        if let Some(word) = words.last_mut() {
            word.extend(letter.to_lowercase());
        }
    }
    words
}

/// British and American spelling, and plurals, as one.
fn spelling(word: &str) -> String {
    let word = word.replace("isation", "ization").replace("colour", "color").replace("behaviour", "behavior");
    let word = match word.strip_suffix("ise") {
        Some(stem) if stem.len() > 3 => format!("{stem}ize"),
        _ => word,
    };
    match word.strip_suffix('s') {
        Some(one) if one.len() > 2 && !one.ends_with(['s', 'u', 'i']) => one.to_owned(),
        _ => word,
    }
}

fn verb(word: String) -> String {
    let same = match word.as_str() {
        "get" | "fetch" | "load" | "find" | "read" | "retrieve" | "lookup" | "query" => "get",
        "create" | "make" | "build" | "generate" | "construct" => "create",
        "delete" | "remove" | "drop" | "erase" | "destroy" => "delete",
        "update" | "modify" | "edit" | "change" | "patch" => "update",
        "check" | "validate" | "verify" | "ensure" | "assert" => "check",
        "show" | "display" | "render" | "draw" => "show",
        "send" | "post" | "emit" | "publish" => "send",
        "save" | "store" | "write" | "persist" => "save",
        "convert" | "transform" | "to" => "convert",
        "calculate" | "calc" | "compute" => "compute",
        "clean" | "sanitize" | "sanitise" | "normalize" | "normalise" | "canonicalize" => "normalize",
        "start" | "begin" | "launch" => "start",
        "stop" | "end" | "halt" => "stop",
        _ => return spelling(&word),
    };
    same.to_owned()
}

fn vague(word: &str) -> bool {
    matches!(
        word,
        "address"
            | "data"
            | "info"
            | "value"
            | "object"
            | "string"
            | "str"
            | "helper"
            | "util"
            | "item"
            | "record"
            | "async"
            | "sync"
            | "safe"
            | "the"
            | "a"
            | "all"
            | "new"
            | "from"
            | "to"
            | "of"
            | "for"
            | "in"
            | "input"
            | "result"
            | "list"
    )
}

#[cfg(test)]
mod tests {
    use super::super::tokens::cut;
    use super::*;

    #[test]
    fn close_names_mean_the_same() {
        let same = |a: &str, b: &str| meaning(a).is_some() && meaning(a) == meaning(b);
        assert!(same("normalizeEmail", "normaliseEmailAddress"));
        assert!(same("getUser", "fetch_user_data"));
        assert!(same("removeHTTPHeader", "delete_http_headers"));
        assert!(!same("findUserByEmail", "findUserById"));
        assert!(!same("createUser", "deleteUser"));
        assert!(!same("render", "show"), "one word says too little");
    }

    #[test]
    fn finds_functions_in_several_languages() {
        let names = |text: &str, path: &str| {
            functions(&cut(text, path), text).iter().map(|found| found.name.to_owned()).collect::<Vec<_>>()
        };
        let ts = "export async function one() {}\nconst two = async (a: string): Promise<void> => {};\nconst no = (1 + 2);\nconst three = a => a;";
        assert_eq!(names(ts, "a.ts"), ["one", "two", "three"]);
        assert_eq!(names("func (s *Store) Load(id int) {}\nfunc Save() {}", "a.go"), ["Load", "Save"]);
        assert_eq!(names("pub fn a() {}\nlet f: fn(u8) = b;", "a.rs"), ["a"]);
        assert_eq!(names("class A:\n  def go(self): pass", "a.py"), ["go"]);
    }
}
