//! Declarations of Rust and Python files.

use super::lex::Code;
use super::script::{Func, Param};

/// A name other files can use.
#[derive(Debug)]
pub struct Item {
    pub name: String,
    pub what: &'static str,
    pub tok: usize,
    /// Something outside the code may use it: an attribute, a decorator.
    pub marked: bool,
}

/// `mod name;`
#[derive(Debug)]
pub struct Module {
    pub name: String,
    pub tok: usize,
    /// It has an attribute, like `path` or `cfg`.
    pub marked: bool,
}

/// What a Rust file offers, and the modules it names.
pub fn rust(code: &Code) -> (Vec<Item>, Vec<Module>) {
    let (mut items, mut modules) = (Vec::new(), Vec::new());
    let (mut ix, mut depth) = (0, 0usize);
    // Whether the declaration that follows has an attribute that may register it somewhere.
    let (mut any, mut special) = (false, false);
    while ix < code.toks.len() {
        if code.is(ix, "#") {
            let open = if code.is(ix + 1, "!") { ix + 2 } else { ix + 1 };
            if code.is(open, "[") {
                any |= open == ix + 1;
                special |= !matches!(
                    code.word(open + 1),
                    Some("derive" | "allow" | "expect" | "inline" | "must_use" | "doc" | "repr" | "default")
                );
                ix = code.close(open) + 1;
                continue;
            }
        }
        match code.punct(ix) {
            Some(b'(' | b'[' | b'{') => depth += 1,
            Some(b')' | b']' | b'}') => depth = depth.saturating_sub(1),
            _ => {}
        }
        if code.is(ix, "mod")
            && depth == 0
            && code.is(ix + 2, ";")
            && let Some(name) = code.word(ix + 1)
        {
            modules.push(Module { name: name.to_owned(), tok: ix + 1, marked: any });
        }
        if code.is(ix, "pub") {
            let mut at = ix + 1;
            if code.is(at, "(") {
                at = code.close(at) + 1;
            }
            while matches!(code.word(at), Some("async" | "unsafe" | "extern"))
                || code.string(at).is_some()
                || (code.is(at, "const") && matches!(code.word(at + 1), Some("fn" | "unsafe" | "async")))
            {
                at += 1;
            }
            let what = match code.word(at) {
                Some("fn") => "function",
                Some("struct" | "enum" | "type" | "union") => "type",
                Some("trait") => "trait",
                Some("const" | "static") => "constant",
                _ => "",
            };
            let name = if code.is(at + 1, "mut") { at + 2 } else { at + 1 };
            if !what.is_empty()
                && let Some(text) = code.word(name)
            {
                items.push(Item { name: text.to_owned(), what, tok: name, marked: special });
                ix = name;
            }
        }
        if matches!(code.punct(ix), Some(b';' | b'{' | b'}' | b',')) {
            (any, special) = (false, false);
        }
        ix += 1;
    }
    (items, modules)
}

/// `import a.b` or `from ..a import b`.
#[derive(Debug)]
pub struct PyImport {
    /// Leading dots.
    pub up: usize,
    pub module: String,
    pub names: Vec<(String, usize)>,
    pub tok: usize,
}

#[derive(Debug, Default)]
pub struct Python {
    pub imports: Vec<PyImport>,
    pub items: Vec<Item>,
    pub funcs: Vec<Func>,
}

fn dotted(code: &Code, mut ix: usize) -> (usize, String, usize) {
    let mut up = 0;
    while code.is(ix, ".") {
        up += 1;
        ix += 1;
    }
    let mut module = String::new();
    while let Some(word) = code.word(ix).filter(|word| *word != "import") {
        module.push_str(word);
        ix += 1;
        if !code.is(ix, ".") {
            break;
        }
        module.push('.');
        ix += 1;
    }
    (up, module, ix)
}

pub fn python(code: &Code) -> Python {
    let mut found = Python::default();
    let mut marked = false;
    let mut ix = 0;
    while ix < code.toks.len() {
        if !code.starts_line(ix) {
            ix += 1;
            continue;
        }
        let flush = code.flush(ix);
        match code.word(ix) {
            Some("import") => {
                let mut at = ix + 1;
                loop {
                    let (up, module, next) = dotted(code, at);
                    found.imports.push(PyImport { up, module, names: Vec::new(), tok: at });
                    at = if code.is(next, "as") { next + 2 } else { next };
                    if !code.is(at, ",") {
                        break;
                    }
                    at += 1;
                }
            }
            Some("from") => {
                let (up, module, next) = dotted(code, ix + 1);
                if code.is(next, "import") {
                    let mut names = Vec::new();
                    let group = code.is(next + 1, "(");
                    let end = if group {
                        code.close(next + 1)
                    } else {
                        (next + 1..code.toks.len()).find(|&at| code.starts_line(at)).unwrap_or(code.toks.len())
                    };
                    let mut at = if group { next + 2 } else { next + 1 };
                    while at < end {
                        if code.before(at, "as") {
                            at += 1;
                            continue;
                        }
                        if code.is(at, "*") {
                            names.push(("*".to_owned(), at));
                        }
                        if let Some(name) = code.word(at).filter(|name| *name != "as") {
                            names.push((name.to_owned(), at));
                        }
                        at += 1;
                    }
                    found.imports.push(PyImport { up, module, names, tok: ix + 1 });
                }
            }
            Some(word) if flush => {
                let at = if word == "async" { ix + 1 } else { ix };
                let what = match code.word(at) {
                    Some("def") => "function",
                    Some("class") => "class",
                    _ if code.is(ix + 1, "=") && !code.is(ix + 2, "=") => "value",
                    _ => "",
                };
                let tok = if what == "value" { ix } else { at + 1 };
                if !what.is_empty()
                    && let Some(name) = code.word(tok)
                {
                    found.items.push(Item { name: name.to_owned(), what, tok, marked });
                    if what == "function" {
                        found.funcs.extend(def(code, name, tok + 1));
                    }
                }
            }
            _ => {}
        }
        if flush {
            marked = code.is(ix, "@");
        }
        ix += 1;
    }
    found
}

fn def(code: &Code, name: &str, open: usize) -> Option<Func> {
    if !code.is(open, "(") {
        return None;
    }
    let end = code.close(open);
    let params = code
        .split(open + 1..end, false)
        .into_iter()
        .filter_map(|part| {
            let rest = code.is(part.start, "*");
            let tok = part.clone().find(|&ix| code.word(ix).is_some())?;
            let mut at = tok;
            while at < part.end && !code.is(at, "=") {
                at = if code.punct(at) == Some(b'[') { code.close(at) + 1 } else { at + 1 };
            }
            Some(Param {
                name: code.word(tok)?.to_owned(),
                tok,
                optional: at < part.end,
                fields: Vec::new(),
                open: false,
                rest,
            })
        })
        .collect();
    let stop = (end + 1..code.toks.len()).find(|&at| code.flush(at)).unwrap_or(code.toks.len());
    Some(Func { name: name.to_owned(), params, body: end + 1..stop })
}
