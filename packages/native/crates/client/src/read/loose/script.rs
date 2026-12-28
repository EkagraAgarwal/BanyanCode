//! Imports, exports and functions of a TS/JS file.

use std::ops::Range;

use super::lex::{Code, Kind};

#[derive(Debug)]
pub struct Import {
    pub spec: String,
    /// The piece that holds the path.
    pub tok: usize,
    /// Names as the other file exports them, and the piece that names them.
    pub names: Vec<(String, usize)>,
    /// Brings in everything, so nothing can be said about single names.
    pub whole: bool,
    /// The pieces of the whole statement.
    pub toks: Range<usize>,
}

#[derive(Debug)]
pub struct Export {
    pub name: String,
    /// What the declaration calls it: function, class, type. Empty for `export { a }`.
    pub what: &'static str,
    pub tok: usize,
    pub decorated: bool,
}

#[derive(Debug, Default)]
pub struct Script {
    pub imports: Vec<Import>,
    pub exports: Vec<Export>,
    /// Paths of `export * from`.
    pub stars: Vec<String>,
    /// `export { … }` lists.
    pub lists: Vec<Range<usize>>,
    /// Exports that cannot be listed, like `module.exports`.
    pub unclear: bool,
}

impl Script {
    pub fn read(code: &Code) -> Self {
        let mut found = Self::default();
        let (mut ix, mut depth) = (0, 0usize);
        while ix < code.toks.len() {
            match code.punct(ix) {
                Some(b'(' | b'[' | b'{') => depth += 1,
                Some(b')' | b']' | b'}') => depth = depth.saturating_sub(1),
                _ => {}
            }
            let word = code.word(ix).filter(|_| !code.before(ix, "."));
            ix = match word {
                Some("import") if code.is(ix + 1, "(") => found.call(code, ix, ix + 2),
                Some("import") if depth == 0 => found.import(code, ix),
                Some("require") if code.is(ix + 1, "(") => found.call(code, ix, ix + 2),
                Some("export") if depth == 0 => found.export(code, ix),
                Some("module") if code.is(ix + 1, ".") && code.is(ix + 2, "exports") => {
                    found.unclear = true;
                    ix + 1
                }
                Some("exports") => {
                    found.unclear = true;
                    ix + 1
                }
                _ => ix + 1,
            };
        }
        found
    }

    fn call(&mut self, code: &Code, start: usize, ix: usize) -> usize {
        if let Some(spec) = code.string(ix).filter(|_| code.is(ix + 1, ")") || code.is(ix + 1, ",")) {
            self.imports.push(Import {
                spec: spec.to_owned(),
                tok: ix,
                names: Vec::new(),
                whole: true,
                toks: start..ix + 1,
            });
        }
        start + 1
    }

    fn import(&mut self, code: &Code, start: usize) -> usize {
        let mut ix = start + 1;
        let (mut names, mut whole) = (Vec::new(), false);
        if code.is(ix, "type") && !code.is(ix + 1, "from") && !code.is(ix + 1, ",") {
            ix += 1;
        }
        loop {
            if let Some(spec) = code.string(ix) {
                self.imports.push(Import { spec: spec.to_owned(), tok: ix, names, whole, toks: start..ix + 1 });
                return ix + 1;
            }
            match code.punct(ix) {
                Some(b'{') => {
                    let end = code.close(ix);
                    names.extend(list(code, ix + 1..end).into_iter().map(|(name, _, tok)| (name, tok)));
                    ix = end;
                }
                // `* as name`
                Some(b'*') => {
                    whole = true;
                    ix += 2;
                }
                Some(b',') => {}
                Some(_) => return start + 1,
                None => match code.word(ix) {
                    Some("from") if code.string(ix + 1).is_some() => {}
                    Some(_) => names.push(("default".to_owned(), ix)),
                    None => return start + 1,
                },
            }
            ix += 1;
        }
    }

    fn export(&mut self, code: &Code, start: usize) -> usize {
        let decorated = start.checked_sub(1).is_some_and(|before| {
            // `@Component({ … }) export class` and `@injectable export class`.
            let name = if code.is(before, ")") { opened(code, before).saturating_sub(1) } else { before };
            code.word(name).is_some() && code.before(name, "@")
        });
        let mut add = |name: &str, what, tok| {
            self.exports.push(Export { name: name.to_owned(), what, tok, decorated });
        };
        let mut ix = start + 1;
        loop {
            match code.word(ix) {
                Some("declare" | "abstract" | "async") => ix += 1,
                Some("type") if code.is(ix + 1, "{") || code.is(ix + 1, "*") => ix += 1,
                _ => break,
            }
        }
        if code.is(ix, "=") {
            self.unclear = true;
            return ix;
        }
        if code.is(ix, "*") {
            let named = code.is(ix + 1, "as");
            let from = if named { ix + 3 } else { ix + 1 };
            if named && let Some(name) = code.word(ix + 2) {
                add(name, "", ix + 2);
            }
            let Some(spec) = code.string(from + 1).filter(|_| code.is(from, "from")) else { return ix };
            if !named {
                self.stars.push(spec.to_owned());
            }
            let toks = start..from + 2;
            self.imports.push(Import { spec: spec.to_owned(), tok: from + 1, names: Vec::new(), whole: true, toks });
            return from + 2;
        }
        if code.is(ix, "{") {
            let end = code.close(ix);
            let names = list(code, ix + 1..end);
            for (_, outer, tok) in &names {
                add(outer, "", *tok);
            }
            self.lists.push(ix..end);
            if let Some(spec) = code.string(end + 2).filter(|_| code.is(end + 1, "from")) {
                let names = names.into_iter().map(|(name, _, tok)| (name, tok)).collect();
                self.imports.push(Import {
                    spec: spec.to_owned(),
                    tok: end + 2,
                    names,
                    whole: false,
                    toks: start..end + 3,
                });
            }
            return end + 1;
        }
        let what = match code.word(ix) {
            Some("default") => {
                add("default", "", ix);
                return ix + 1;
            }
            Some("function") => "function",
            Some("class") => "class",
            Some("interface" | "type") => "type",
            Some("enum") => "enum",
            Some("const" | "let" | "var") if code.is(ix + 1, "enum") => {
                ix += 1;
                "enum"
            }
            Some("const" | "let" | "var") => "value",
            Some("namespace" | "module") => "namespace",
            _ => {
                self.unclear = true;
                return ix;
            }
        };
        ix += 1;
        if code.is(ix, "*") {
            ix += 1;
        }
        if what == "value" && matches!(code.punct(ix), Some(b'{' | b'[')) {
            let end = code.close(ix);
            for tok in ix..end {
                if let Some(name) = code.word(tok).filter(|_| !code.is(tok + 1, ":")) {
                    add(name, "value", tok);
                }
            }
            return end;
        }
        if let Some(name) = code.word(ix) {
            add(name, what, ix);
        }
        ix + 1
    }
}

/// The bracket that opens the one at `ix`.
fn opened(code: &Code, ix: usize) -> usize {
    let mut depth = 0usize;
    for at in (0..=ix).rev() {
        match code.punct(at) {
            Some(b')' | b']' | b'}') => depth += 1,
            Some(b'(' | b'[' | b'{') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return at;
                }
            }
            _ => {}
        }
    }
    0
}

/// The parts of `{ a, type b, c as d }`: the inner name, the outer name and where it stands.
fn list(code: &Code, inside: Range<usize>) -> Vec<(String, String, usize)> {
    let mut names = Vec::new();
    for part in code.split(inside, false) {
        let mut ix = part.start;
        if code.is(ix, "type") && ix + 1 < part.end && !code.is(ix + 1, "as") {
            ix += 1;
        }
        let Some(name) = code.word(ix).or(code.string(ix)) else { continue };
        let outer = if code.is(ix + 1, "as") && ix + 2 < part.end { code.word(ix + 2) } else { None };
        names.push((name.to_owned(), outer.unwrap_or(name).to_owned(), ix));
    }
    names
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub tok: usize,
    pub optional: bool,
    /// Members of a type written in place, like `{ passkey: boolean; device?: string }`.
    pub fields: Vec<(String, usize)>,
    /// Taken apart where it is declared, so its parts are names of their own.
    pub open: bool,
    /// `...rest`, or `*args` and `**options`.
    pub rest: bool,
}

#[derive(Clone, Debug)]
pub struct Func {
    pub name: String,
    pub params: Vec<Param>,
    pub body: Range<usize>,
}

/// Functions declared at the top of the file, with a body.
pub fn functions(code: &Code) -> Vec<Func> {
    let mut found = Vec::new();
    let (mut ix, mut depth) = (0, 0usize);
    while ix < code.toks.len() {
        match code.punct(ix) {
            Some(b'(' | b'[' | b'{') => depth += 1,
            Some(b')' | b']' | b'}') => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0
            && let Some(func) = function(code, ix)
        {
            ix = func.body.end.max(ix);
            found.push(func);
        }
        ix += 1;
    }
    found
}

fn function(code: &Code, ix: usize) -> Option<Func> {
    let arrow = code.word(ix) == Some("const");
    if !arrow && code.word(ix) != Some("function") {
        return None;
    }
    let mut at = ix + 1;
    if code.is(at, "*") {
        at += 1;
    }
    let name = code.word(at)?.to_owned();
    at += 1;
    if arrow {
        if !code.is(at, "=") {
            return None;
        }
        at += 1;
        if code.is(at, "async") {
            at += 1;
        }
    }
    if code.is(at, "<") {
        let mut angle = 0usize;
        while at < code.toks.len() {
            match code.punct(at) {
                Some(b'<') => angle += 1,
                Some(b'>') if !code.before(at, "=") => angle = angle.saturating_sub(1),
                _ => {}
            }
            at += 1;
            if angle == 0 {
                break;
            }
        }
    }
    if !code.is(at, "(") {
        return None;
    }
    let end = code.close(at);
    let params = code.split(at + 1..end, true).into_iter().filter_map(|part| param(code, part)).collect();
    let mut open = end + 1;
    if arrow {
        while !(code.is(open, "=") && code.is(open + 1, ">")) {
            if open >= code.toks.len() || code.is(open, ";") {
                return None;
            }
            open = if code.is(open, "{") || code.is(open, "(") { code.close(open) + 1 } else { open + 1 };
        }
        open += 2;
        let stop = if code.is(open, "{") {
            code.close(open)
        } else {
            let keyword = |at| {
                code.flush(at)
                    && matches!(
                        code.word(at),
                        Some("export" | "const" | "let" | "function" | "class" | "import" | "type" | "interface")
                    )
            };
            (open..code.toks.len()).find(|&at| keyword(at)).unwrap_or(code.toks.len()).saturating_sub(1)
        };
        return Some(Func { name, params, body: open..stop });
    }
    if code.is(open, ":") && code.is(open + 1, "{") {
        open = code.close(open + 1) + 1;
    }
    let mut angle = 0usize;
    loop {
        match code.punct(open) {
            Some(b'{') if angle == 0 => break,
            Some(b'{' | b'(' | b'[') => open = code.close(open),
            Some(b'<') => angle += 1,
            Some(b'>') if !code.before(open, "=") => angle = angle.saturating_sub(1),
            Some(b';') => return None,
            _ if open >= code.toks.len() => return None,
            _ => {}
        }
        open += 1;
    }
    Some(Func { name, params, body: open..code.close(open) })
}

fn param(code: &Code, part: Range<usize>) -> Option<Param> {
    let mut ix = part.start;
    let rest = code.is(ix, ".");
    while code.is(ix, ".") {
        ix += 1;
    }
    let tok = ix;
    let open = matches!(code.punct(ix), Some(b'{' | b'['));
    let name = if open { String::new() } else { code.word(ix)?.to_owned() };
    ix = if open { code.close(ix) + 1 } else { ix + 1 };
    let mut optional = code.is(ix, "?");
    if optional {
        ix += 1;
    }
    let mut fields = Vec::new();
    if code.is(ix, ":") && code.is(ix + 1, "{") {
        fields = members(code, ix + 1);
    }
    while ix < part.end {
        match code.punct(ix) {
            Some(b'(' | b'[' | b'{') => ix = code.close(ix),
            Some(b'=') if !code.is(ix + 1, ">") => optional = true,
            _ => {}
        }
        ix += 1;
    }
    Some(Param { name, tok, optional, fields, open, rest })
}

/// The names in a type written as `{ a: string; b?: number }`.
fn members(code: &Code, open: usize) -> Vec<(String, usize)> {
    let end = code.close(open);
    let (mut names, mut ix, mut fresh) = (Vec::new(), open + 1, true);
    while ix < end {
        if code.toks[ix].kind == Kind::Word && (fresh || code.starts_line(ix)) && !code.is(ix, "readonly") {
            let next = if code.is(ix + 1, "?") { ix + 2 } else { ix + 1 };
            if code.is(next, ":") || code.is(next, "(") {
                names.push((code.word(ix).unwrap_or_default().to_owned(), ix));
            }
        }
        fresh = matches!(code.punct(ix), Some(b';' | b',')) || code.is(ix, "readonly");
        if matches!(code.punct(ix), Some(b'(' | b'[' | b'{')) {
            ix = code.close(ix);
        }
        ix += 1;
    }
    names
}
