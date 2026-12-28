//! Finds the functions, methods, types and constants of one file, by brackets or by indent.
//! It knows declarations, not the whole language: what it does not know stays outside them.

use std::ops::Range;

use super::lex::{Language, Tokens};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Function,
    Method,
    Class,
    /// An interface, type alias, enum, struct or trait.
    Type,
    Constant,
    /// A call that is given a title and a function, as in `test("adds", () => ...)`.
    Block,
    /// The lines of a file that are in none of the others.
    Outside,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Method => "method",
            Self::Class => "class",
            Self::Type => "type",
            Self::Constant => "constant",
            Self::Block => "block",
            Self::Outside => "outside functions",
        }
    }
}

/// How many arguments a call may pass. No `most` means any number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arity {
    pub least: usize,
    pub most: Option<usize>,
}

/// One declaration, as byte ranges of its file.
#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    pub kind: Kind,
    pub name: String,
    /// A second name to match a block by: its title stays when `test` becomes `test.skip`.
    pub title: Option<String>,
    /// The class, type or block it is in.
    pub owner: String,
    pub name_at: usize,
    /// With decorators and the comment right above.
    pub whole: Range<usize>,
    /// Modifiers, name, parameters and result. The rest is the body.
    pub signature: Range<usize>,
    pub exported: bool,
    pub arity: Option<Arity>,
    /// The symbol this one is written in, and the ones written directly in it.
    pub parent: Option<usize>,
    pub members: Vec<usize>,
}

pub struct Parsed<'a> {
    pub tokens: Tokens<'a>,
    pub symbols: Vec<Symbol>,
}

pub fn parse(source: &str, language: Language) -> Parsed<'_> {
    let tokens = Tokens::read(source, language);
    let mut parser = Parser { found: Vec::new(), t: &tokens };
    let end = tokens.len();
    match language {
        Language::Script => {
            parser.script(0, end, "", false);
            parser.script_exports();
        }
        Language::Rust => parser.rust(0, end, "", Within::Module),
        Language::Python => parser.python(0, end, "", false),
        Language::Go => parser.go(),
    }
    let mut symbols = parser.found;
    symbols.sort_by_key(|symbol| (symbol.whole.start, std::cmp::Reverse(symbol.whole.end)));
    nest(&mut symbols);
    Parsed { tokens, symbols }
}

/// Links each symbol to the ones written directly in it.
fn nest(symbols: &mut [Symbol]) {
    let mut open: Vec<usize> = Vec::new();
    for ix in 0..symbols.len() {
        let whole = symbols[ix].whole.clone();
        while open.last().is_some_and(|&outer| symbols[outer].whole.end <= whole.start) {
            open.pop();
        }
        if let Some(&outer) = open.last() {
            symbols[outer].members.push(ix);
            symbols[ix].parent = Some(outer);
        }
        open.push(ix);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Within {
    Module,
    Impl,
    /// Its functions are as visible as the trait: exported or not.
    Trait(bool),
}

struct Draft<'n> {
    kind: Kind,
    name: &'n str,
    owner: &'n str,
    name_at: usize,
    /// Token indices: decorators, first word, end of the signature, end of it all.
    from: usize,
    first: usize,
    body: usize,
    to: usize,
    exported: bool,
    arity: Option<Arity>,
}

struct Parser<'t, 'a> {
    t: &'t Tokens<'a>,
    found: Vec<Symbol>,
}

impl<'a> Parser<'_, 'a> {
    fn add(&mut self, draft: Draft) {
        let Draft { kind, name, owner, name_at, from, first, body, to, exported, arity } = draft;
        if to <= first {
            return;
        }
        let end = self.t.end(to - 1);
        let signature = self.t.start(first)..self.t.end(body.clamp(first + 1, to) - 1);
        self.found.push(Symbol {
            kind,
            name: name.to_owned(),
            title: None,
            owner: owner.to_owned(),
            name_at: self.t.start(name_at),
            whole: self.above(self.t.start(from))..end,
            signature,
            exported,
            arity,
            parent: None,
            members: Vec::new(),
        });
    }

    /// Moves a start up over the comment lines right above it.
    fn above(&self, start: usize) -> usize {
        let source = self.t.source;
        let comments = &self.t.comments;
        let mut top = start;
        let mut at = comments.partition_point(|comment| comment.end <= start);
        while at > 0 {
            at -= 1;
            let comment = &comments[at];
            let gap = &source[comment.end..top];
            let line = source[..comment.start].rfind('\n').map_or(0, |newline| newline + 1);
            let alone = source[line..comment.start].trim().is_empty();
            let near = gap.trim().is_empty() && gap.matches('\n').count() <= 1;
            if !alone || !near {
                break;
            }
            top = comment.start;
        }
        top
    }

    /// The end of a statement that may leave out its semicolon.
    fn statement(&self, from: usize, to: usize) -> usize {
        let t = self.t;
        let mut at = from;
        while at < to {
            if t.is(at, b';') {
                return at + 1;
            }
            if at > from && t.fresh(at) && !self.goes_on(at) {
                return at;
            }
            at = t.next(at);
        }
        to
    }

    /// Whether the line that starts at this token continues the one before.
    fn goes_on(&self, at: usize) -> bool {
        let t = self.t;
        if let Some(word) = t.word(at)
            && matches!(word, "instanceof" | "in" | "as" | "satisfies" | "extends" | "of" | "is")
        {
            return true;
        }
        if b".,?:=+-*/%&|^<>([".iter().any(|&mark| t.is(at, mark)) && !(t.is(at, b'+') && t.is(at + 1, b'+')) {
            return true;
        }
        let before = at - 1;
        if let Some(word) = t.word(before) {
            return matches!(word, "typeof" | "keyof" | "new" | "await" | "extends" | "in" | "instanceof" | "as");
        }
        // A `>` that is not an arrow ends a type.
        b".,?:=+-*/%&|^<".iter().any(|&mark| t.is(before, mark)) || t.arrow(before.saturating_sub(1), b'=')
    }

    /// The brace that opens a body, after the parameters. A type such as `{ id: string }` is stepped over.
    fn script_body(&self, from: usize, to: usize) -> Option<usize> {
        let t = self.t;
        let mut at = from;
        while at < to {
            if t.is(at, b'{') {
                let typed = b":|&,<?(".iter().any(|&mark| t.is(at - 1, mark))
                    || t.arrow(at.saturating_sub(2), b'=')
                    || ["is", "extends", "keyof", "readonly", "asserts"].iter().any(|word| t.is_word(at - 1, word));
                if !typed {
                    return Some(at);
                }
            } else if t.is(at, b';') || at > from && t.fresh(at) && !self.goes_on(at) {
                return None;
            }
            at = t.next(at);
        }
        None
    }

    /// Where the value of `= (a) => ...` begins, when it is a function: its parameters and its body.
    fn function_value(&self, from: usize, to: usize) -> Option<(usize, usize)> {
        let t = self.t;
        let mut at = from;
        if t.is_word(at, "async") && !t.fresh(at + 1) {
            at += 1;
        }
        if t.is_word(at, "function") {
            let mut open = at + 1;
            while open < to && !t.is(open, b'(') {
                open += 1;
            }
            return Some((open, self.script_body(t.next(open), to)?));
        }
        at = t.after_angles(at);
        if t.word(at).is_some() && t.arrow(at + 1, b'=') {
            return Some((at, at + 1));
        }
        if !t.is(at, b'(') {
            return None;
        }
        let open = at;
        at = t.next(at);
        if t.arrow(at, b'=') {
            return Some((open, at));
        }
        if !t.is(at, b':') {
            return None;
        }
        while at < to && !t.is(at, b';') && !(t.fresh(at) && !self.goes_on(at)) {
            if t.arrow(at, b'=') {
                return Some((open, at));
            }
            at = t.next(at);
        }
        None
    }

    fn script(&mut self, from: usize, to: usize, owner: &str, all_exported: bool) {
        const MODIFIERS: [&str; 5] = ["export", "default", "declare", "async", "abstract"];
        let t = self.t;
        let mut at = from;
        while at < to {
            let start = at;
            while t.is(at, b'@') {
                at += 2;
                while t.is(at, b'.') {
                    at += 2;
                }
                if t.is(at, b'(') {
                    at = t.next(at);
                }
            }
            let first = at;
            let (mut exported, mut default) = (all_exported, false);
            while t.word(at).is_some_and(|word| MODIFIERS.contains(&word)) && !t.arrow(at + 1, b'=') {
                exported |= t.is_word(at, "export");
                default |= t.is_word(at, "default");
                at += 1;
            }
            let base = Draft {
                kind: Kind::Function,
                name: "default",
                owner,
                name_at: at,
                from: start,
                first,
                body: to,
                to,
                exported,
                arity: None,
            };
            let named = |ix: usize| t.word(ix).filter(|word| *word != "extends" && *word != "implements");
            let end = match t.word(at) {
                Some("function") => {
                    let at = if t.is(at + 1, b'*') { at + 2 } else { at + 1 };
                    let name = named(at);
                    let open = t.after_angles(if name.is_some() { at + 1 } else { at });
                    let body = self.script_body(t.next(open), to);
                    let end = body.map_or_else(|| self.statement(first, to), |body| t.next(body));
                    self.add(Draft {
                        name: name.unwrap_or("default"),
                        name_at: at,
                        body: body.unwrap_or(end),
                        to: end,
                        arity: script_arity(t, open),
                        ..base
                    });
                    end
                }
                Some("class") => {
                    let name = named(at + 1).unwrap_or("default");
                    let body = self.script_body(at + 1, to).unwrap_or(to);
                    let end = t.next(body).min(to);
                    self.add(Draft { kind: Kind::Class, name, name_at: at + 1, body, to: end, ..base });
                    self.script_members(body + 1, end.saturating_sub(1), name, exported);
                    end
                }
                Some("interface" | "enum") if t.word(at + 1).is_some() => {
                    let body = self.script_body(at + 1, to).unwrap_or(to);
                    let end = t.next(body).min(to);
                    let name = t.text(at + 1);
                    self.add(Draft { kind: Kind::Type, name, name_at: at + 1, body, to: end, ..base });
                    end
                }
                Some("type") if t.word(at + 1).is_some() && (t.is(at + 2, b'=') || t.is(at + 2, b'<')) => {
                    let end = self.statement(first, to);
                    let body = t.after_angles(at + 2);
                    let name = t.text(at + 1);
                    self.add(Draft { kind: Kind::Type, name, name_at: at + 1, body, to: end, ..base });
                    end
                }
                Some("namespace" | "module") if t.word(at + 1).is_some() || t.is_text(at + 1) => {
                    let body = self.script_body(at + 1, to).unwrap_or(to);
                    let end = t.next(body).min(to);
                    let name: String = (at + 1..body).map(|ix| t.text(ix)).collect();
                    self.script(body + 1, end.saturating_sub(1), &name, false);
                    end
                }
                Some("const" | "let" | "var") if t.is_word(at + 1, "enum") => {
                    let body = self.script_body(at + 2, to).unwrap_or(to);
                    let end = t.next(body).min(to);
                    self.add(Draft { kind: Kind::Type, name: t.text(at + 2), name_at: at + 2, body, to: end, ..base });
                    end
                }
                Some("const" | "let" | "var") => {
                    let end = self.statement(first, to);
                    if let Some(name) = t.word(at + 1) {
                        self.script_value(Draft { name, name_at: at + 1, to: end, ..base }, at + 2);
                    }
                    end
                }
                _ if default => {
                    let end = self.statement(first, to);
                    self.script_value(Draft { to: end, ..base }, at);
                    end
                }
                _ if first == at => self.block(start, at, to, owner),
                _ => self.statement(first, to),
            };
            at = end.max(start + 1);
        }
    }

    /// A constant, or a function when its value is one. `after` follows the name.
    fn script_value(&mut self, draft: Draft, after: usize) {
        let t = self.t;
        let (mut equals, mut value) = (after, after);
        // `export default` has no `=`.
        if after > draft.name_at {
            equals = self.equals(after, draft.to);
            value = equals + 1;
        }
        if let Some((open, body)) = self.function_value(value, draft.to) {
            let arity = script_arity(t, open);
            return self.add(Draft { kind: Kind::Function, body, arity, ..draft });
        }
        self.add(Draft { kind: Kind::Constant, body: equals, ..draft });
    }

    /// The `=` before a value, or the end when there is none.
    fn equals(&self, from: usize, to: usize) -> usize {
        let t = self.t;
        let mut at = from;
        while at < to && (!t.is(at, b'=') || t.arrow(at, b'=')) {
            at = if t.arrow(at, b'=') { at + 2 } else { t.next(at) };
        }
        at.min(to)
    }

    /// `test("title", () => {...})` and `routes.get("/", async (c) => {...})`.
    fn block(&mut self, start: usize, at: usize, to: usize, owner: &str) -> usize {
        let t = self.t;
        let end = self.statement(start, to);
        let mut open = at;
        while t.word(open).is_some() && t.is(open + 1, b'.') {
            open += 2;
        }
        open += 1;
        let called = t.word(open - 1).is_some() && t.is(open, b'(') && t.is_text(open + 1) && t.is(open + 2, b',');
        if !called {
            return end;
        }
        let close = t.pair[open].min(to);
        let mut argument = open + 3;
        let mut inner = None;
        while argument < close {
            let arrow = t.arrow(argument, b'=');
            if arrow || t.is_word(argument, "function") {
                inner = Some(argument);
                break;
            }
            argument = t.next(argument);
        }
        let Some(mut inner) = inner else { return end };
        let title = t.text(open + 1);
        let callee = &t.source[t.start(at)..t.end(open - 1)];
        let name = format!("{callee}({title})");
        self.add(Draft {
            kind: Kind::Block,
            name: &name,
            owner,
            name_at: at,
            from: start,
            first: at,
            body: open + 2,
            to: end,
            exported: false,
            arity: None,
        });
        if let Some(symbol) = self.found.last_mut() {
            symbol.title = Some(format!("{}({title})", t.text(at)));
        }
        while inner < close && !t.is(inner, b'{') {
            inner = if t.is(inner, b'(') { t.next(inner) } else { inner + 1 };
        }
        // Only blocks inside: what a test declares for itself is part of its body.
        let within = title.trim_matches(['"', '\'', '`']);
        let mut at = inner + 1;
        let last = t.next(inner).saturating_sub(1).min(close);
        while at < last {
            at = self.block(at, at, last, within).max(at + 1);
        }
        end
    }

    fn script_members(&mut self, from: usize, to: usize, owner: &str, exported: bool) {
        const MODIFIERS: [&str; 12] = [
            "public",
            "private",
            "protected",
            "static",
            "readonly",
            "abstract",
            "override",
            "async",
            "get",
            "set",
            "accessor",
            "declare",
        ];
        let t = self.t;
        let mut at = from;
        while at < to {
            let start = at;
            while t.is(at, b'@') {
                at += 2;
                while t.is(at, b'.') {
                    at += 2;
                }
                if t.is(at, b'(') {
                    at = t.next(at);
                }
            }
            let first = at;
            let mut hidden = false;
            // `get` followed by `(` is a method of that name.
            while t.word(at).is_some_and(|word| MODIFIERS.contains(&word))
                && !b"(=:;?<!".iter().any(|&mark| t.is(at + 1, mark))
            {
                hidden |= t.is_word(at, "private") || t.is_word(at, "protected");
                at += 1;
            }
            if t.is(at, b'*') {
                at += 1;
            }
            let name_at = at;
            let after = t.next(at);
            let name = &t.source[t.start(at)..t.end(after - 1).max(t.start(at))];
            hidden |= name.starts_with('#');
            let marked = if t.is(after, b'?') || t.is(after, b'!') { after + 1 } else { after };
            let open = t.after_angles(marked);
            let draft = Draft {
                kind: Kind::Method,
                name,
                owner,
                name_at,
                from: start,
                first,
                body: to,
                to,
                exported: exported && !hidden,
                arity: None,
            };
            let end = if t.is(at, b';') || t.is(at, b'{') {
                t.next(at)
            } else if t.is(open, b'(') {
                let body = self.script_body(t.next(open), to);
                let end = body.map_or_else(|| self.statement(first, to), |body| t.next(body));
                let arity = script_arity(t, open);
                self.add(Draft { body: body.unwrap_or(end), to: end, arity, ..draft });
                end
            } else {
                let end = self.statement(first, to);
                let value = self.equals(marked, end) + 1;
                if let Some((open, body)) = self.function_value(value, end) {
                    self.add(Draft { body, to: end, arity: script_arity(t, open), ..draft });
                }
                end
            };
            at = end.max(start + 1);
        }
    }

    /// `export { a, b }` and `module.exports` make earlier declarations visible.
    fn script_exports(&mut self) {
        let t = self.t;
        let mut names = Vec::new();
        for at in 0..t.len() {
            let list = if t.is_word(at, "export") && t.is(at + 1, b'{') {
                at + 1
            } else if t.is_word(at, "exports") && t.is(at + 1, b'=') {
                at + 2
            } else {
                continue;
            };
            let end = t.next(list);
            if !t.is_word(end, "from") {
                names.extend((list..end).filter_map(|ix| t.word(ix)));
            }
        }
        for symbol in &mut self.found {
            symbol.exported |= symbol.owner.is_empty() && names.contains(&symbol.name.as_str());
        }
    }

    fn rust(&mut self, from: usize, to: usize, owner: &str, within: Within) {
        let t = self.t;
        let mut at = from;
        while at < to {
            let start = at;
            while t.is(at, b'#') {
                at = t.next(if t.is(at + 1, b'!') { at + 2 } else { at + 1 });
            }
            let first = at;
            let mut exported = matches!(within, Within::Trait(true));
            if t.is_word(at, "pub") {
                exported = true;
                at += 1;
                if t.is(at, b'(') {
                    at = t.next(at);
                }
            }
            while matches!(t.word(at), Some("default" | "async" | "unsafe" | "const" | "extern" | "safe"))
                && (matches!(t.word(at + 1), Some("fn" | "async" | "unsafe" | "extern" | "trait" | "impl" | "const"))
                    || t.is_word(at, "extern") && t.is_text(at + 1) && t.is_word(at + 2, "fn"))
            {
                at += if t.is_text(at + 1) { 2 } else { 1 };
            }
            let name_at = at + 1;
            let name = t.text(name_at);
            let draft = Draft {
                kind: Kind::Type,
                name,
                owner,
                name_at,
                from: start,
                first,
                body: to,
                to,
                exported,
                arity: None,
            };
            let end = match t.word(at) {
                Some("fn") => {
                    let open = t.after_angles(name_at + 1);
                    let mut body = t.next(open);
                    while body < to && !t.is(body, b';') && !(t.is(body, b'{') && !t.is(body - 1, b'<')) {
                        body = t.next(body);
                    }
                    let end = t.next(body).min(to);
                    let kind = if within == Within::Module { Kind::Function } else { Kind::Method };
                    let arity = rust_arity(t, open);
                    self.add(Draft { kind, body, to: end, arity, ..draft });
                    end
                }
                Some("impl") => {
                    let header = t.after_angles(at + 1);
                    let body = self.brace(header, to);
                    let mut last = header;
                    while last < body && !t.is_word(last, "where") {
                        last += 1;
                    }
                    let mut of = &t.source[t.start(header)..t.end(last.max(header + 1) - 1)];
                    let through_trait = (header..last).any(|ix| t.is_word(ix, "for"));
                    if !through_trait {
                        of = of.split('<').next().unwrap_or(of);
                    }
                    let of = of.split_whitespace().collect::<Vec<_>>().join(" ");
                    let end = t.next(body).min(to);
                    let within = if through_trait { Within::Trait(true) } else { Within::Impl };
                    self.rust(body + 1, end.saturating_sub(1), &of, within);
                    end
                }
                Some("trait") => {
                    let body = self.brace(name_at, to);
                    let end = t.next(body).min(to);
                    self.add(Draft { body, to: end, ..draft });
                    self.rust(body + 1, end.saturating_sub(1), name, Within::Trait(exported));
                    end
                }
                Some("mod") => {
                    let body = self.brace(name_at, to);
                    let end = t.next(body).min(to);
                    if t.is(body, b'{') {
                        let path = if owner.is_empty() { name.to_owned() } else { format!("{owner}::{name}") };
                        self.rust(body + 1, end.saturating_sub(1), &path, Within::Module);
                    }
                    end
                }
                Some("struct" | "enum" | "union") if t.word(name_at).is_some() => {
                    let head = t.after_angles(name_at + 1);
                    let tuple = t.is(head, b'(');
                    let brace = self.brace(head, to);
                    let end = t.next(brace).min(to);
                    self.add(Draft { body: if tuple { head } else { brace }, to: end, ..draft });
                    end
                }
                Some("macro_rules") if t.is(at + 1, b'!') => {
                    let body = self.brace(at + 2, to);
                    let end = t.next(body).min(to);
                    let name = t.text(at + 2);
                    self.add(Draft { kind: Kind::Function, name, name_at: at + 2, body, to: end, ..draft });
                    end
                }
                Some(word @ ("const" | "static" | "type")) => {
                    let name_at = if t.is_word(name_at, "mut") { name_at + 1 } else { name_at };
                    let end = self.until(at, to, b';');
                    let mut body = name_at + 1;
                    while body < end && !t.is(body, b'=') {
                        body = t.next(body);
                    }
                    // An associated type belongs to its impl or trait and is not a symbol of its own.
                    if word != "type" || within == Within::Module {
                        let kind = if word == "type" { Kind::Type } else { Kind::Constant };
                        self.add(Draft { kind, name: t.text(name_at), name_at, body, to: end, ..draft });
                    }
                    end
                }
                Some("use" | "extern") if !t.is(t.next(at + 1), b'{') => self.until(at, to, b';'),
                _ => {
                    let brace = self.brace(at, to);
                    t.next(brace).min(to)
                }
            };
            at = end.max(start + 1);
        }
    }

    /// The next brace or semicolon that is not inside another bracket.
    fn brace(&self, from: usize, to: usize) -> usize {
        let mut at = from;
        while at < to && !self.t.is(at, b'{') && !self.t.is(at, b';') {
            at = self.t.next(at);
        }
        at.min(to)
    }

    fn until(&self, from: usize, to: usize, mark: u8) -> usize {
        let mut at = from;
        while at < to && !self.t.is(at, mark) {
            at = self.t.next(at);
        }
        (at + 1).min(to)
    }

    fn go(&mut self) {
        let t = self.t;
        let to = t.len();
        let public = |name: &str| name.chars().next().is_some_and(char::is_uppercase);
        let mut at = 0;
        while at < to {
            let start = at;
            let word = t.word(at);
            if word == Some("func") {
                let mut name_at = at + 1;
                let mut owner = "";
                if t.is(name_at, b'(') {
                    let close = t.pair[name_at].min(to);
                    // `(s *Store[K])`: the type is the last word before its own parameters.
                    let end = (name_at..close).find(|&ix| t.is(ix, b'[')).unwrap_or(close);
                    owner = (name_at..end).rev().find_map(|ix| t.word(ix)).unwrap_or("");
                    name_at = t.next(name_at);
                }
                let open = if t.is(name_at + 1, b'[') { t.next(name_at + 1) } else { name_at + 1 };
                let mut body = t.next(open);
                let mut end = to;
                while body < to {
                    let type_brace = t.is_word(body - 1, "struct") || t.is_word(body - 1, "interface");
                    if t.is(body, b'{') && !type_brace {
                        end = t.next(body);
                        break;
                    }
                    if t.fresh(body) {
                        end = body;
                        break;
                    }
                    body = t.next(body);
                }
                let name = t.text(name_at);
                self.add(Draft {
                    kind: if owner.is_empty() { Kind::Function } else { Kind::Method },
                    name,
                    owner,
                    name_at,
                    from: start,
                    first: start,
                    body,
                    to: end,
                    exported: public(name),
                    arity: go_arity(t, open),
                });
                at = end.max(start + 1);
                continue;
            }
            let end = self.go_line(at, to);
            if let Some(word @ ("type" | "const" | "var")) = word {
                let kind = if word == "type" { Kind::Type } else { Kind::Constant };
                let group = t.is(at + 1, b'(');
                let (mut spec, last) = if group { (at + 2, end.saturating_sub(1)) } else { (at + 1, end) };
                while spec < last {
                    let spec_end = self.go_line(spec, last).max(spec + 1);
                    let name = t.text(spec);
                    let mut body = spec + 1;
                    while body < spec_end
                        && !t.is(body, b'=')
                        && !(kind == Kind::Type && !t.is(body, b'[') && !t.is(body, b'{'))
                    {
                        body = t.next(body);
                    }
                    if kind == Kind::Type && matches!(t.word(body), Some("struct" | "interface")) {
                        body += 1;
                    }
                    if t.word(spec).is_some() {
                        self.add(Draft {
                            kind,
                            name,
                            owner: "",
                            name_at: spec,
                            from: if group { spec } else { start },
                            first: if group { spec } else { start },
                            body,
                            to: spec_end,
                            exported: public(name),
                            arity: None,
                        });
                    }
                    spec = spec_end;
                }
            }
            at = end.max(start + 1);
        }
    }

    /// Go ends a statement at a line end that follows a name, a value or a closing bracket.
    fn go_line(&self, from: usize, to: usize) -> usize {
        let t = self.t;
        let mut at = from;
        while at < to {
            if t.is(at, b';') {
                return at + 1;
            }
            let open = b"=,+-*/%&|^<>!:.".iter().any(|&mark| t.is(at.wrapping_sub(1), mark));
            if at > from && t.fresh(at) && !open {
                return at;
            }
            at = t.next(at);
        }
        to
    }

    fn column(&self, at: usize) -> usize {
        let start = self.t.start(at);
        let line = self.t.source[..start].rfind('\n').map_or(0, |newline| newline + 1);
        start - line
    }

    /// The first statement at or after a token that is not deeper than an indent.
    fn dedent(&self, from: usize, to: usize, indent: usize) -> usize {
        (from..to).find(|&at| self.t.fresh(at) && self.column(at) <= indent).unwrap_or(to)
    }

    fn python(&mut self, from: usize, to: usize, owner: &str, class: bool) {
        let t = self.t;
        let Some(indent) = (from < to).then(|| self.column(from)) else { return };
        let mut at = from;
        while at < to {
            let start = at;
            let next_line = |at: usize| (at + 1..to).find(|&ix| t.fresh(ix)).unwrap_or(to);
            // Deeper lines belong to an `if` or a `with`, whose content this does not follow.
            if self.column(at) != indent {
                at = next_line(at);
                continue;
            }
            while t.is(at, b'@') && at < to {
                at = next_line(at);
            }
            let first = at;
            if t.is_word(at, "async") {
                at += 1;
            }
            let word = t.word(at);
            let public = |name: &str| !name.starts_with('_') || name.starts_with("__") && name.ends_with("__");
            if !matches!(word, Some("def" | "class")) || t.word(at + 1).is_none() {
                let end = next_line(first);
                // `else:` and `try:` have the shape of an annotated name.
                let name = word.filter(|word| !matches!(*word, "else" | "try" | "finally" | "except"));
                let assigned = t.is(at + 1, b'=') && !t.is(at + 2, b'=') || t.is(at + 1, b':') && at + 2 < end;
                if let Some(name) = name.filter(|_| !class && assigned) {
                    let body = (at + 1..end).find(|&ix| t.is(ix, b'=')).unwrap_or(end);
                    self.add(Draft {
                        kind: Kind::Constant,
                        name,
                        owner,
                        name_at: at,
                        from: start,
                        first,
                        body,
                        to: end,
                        exported: public(name),
                        arity: None,
                    });
                }
                at = end.max(start + 1);
                continue;
            }
            let name = t.text(at + 1);
            let open = if t.is(at + 2, b'[') { t.next(at + 2) } else { at + 2 };
            let mut colon = open;
            while colon < to && !t.is(colon, b':') {
                colon = t.next(colon);
            }
            let end = self.dedent((colon + 1).min(to), to, indent);
            let is_class = word == Some("class");
            let kind = match (is_class, class) {
                (true, _) => Kind::Class,
                (false, true) => Kind::Method,
                (false, false) => Kind::Function,
            };
            self.add(Draft {
                kind,
                name,
                owner,
                name_at: at + 1,
                from: start,
                first,
                body: colon,
                to: end,
                exported: public(name),
                arity: if is_class { None } else { python_arity(t, open) },
            });
            if is_class {
                self.python((colon + 1).min(to), end, name, true);
            }
            at = end.max(start + 1);
        }
    }
}

/// The token ranges between the commas of a bracket, without an empty last one.
fn parts(t: &Tokens, open: usize, angles: bool) -> Option<Vec<Range<usize>>> {
    if !t.is(open, b'(') || t.pair[open] >= t.len() {
        return None;
    }
    let close = t.pair[open];
    let mut found = Vec::new();
    let (mut from, mut at) = (open + 1, open + 1);
    while at < close {
        if t.is(at, b',') {
            found.push(from..at);
            from = at + 1;
        }
        let after = if angles { t.after_angles(at) } else { at };
        at = if after > at { after } else { t.next(at) };
    }
    if from < close {
        found.push(from..close);
    }
    Some(found)
}

fn script_arity(t: &Tokens, open: usize) -> Option<Arity> {
    // `a => a` has one parameter and no bracket.
    if t.word(open).is_some() {
        return Some(Arity { least: 1, most: Some(1) });
    }
    let mut arity = Arity { least: 0, most: Some(0) };
    for (ix, part) in parts(t, open, true)?.into_iter().enumerate() {
        if ix == 0 && t.is_word(part.start, "this") {
            continue;
        }
        if t.is(part.start, b'.') {
            arity.most = None;
            break;
        }
        let mut at = part.start;
        let mut optional = false;
        let mut typed = false;
        while at < part.end {
            optional |= t.is(at, b'?') && !typed || t.is(at, b'=') && !t.arrow(at, b'=');
            typed |= t.is(at, b':');
            at = if t.arrow(at, b'=') { at + 2 } else { t.next(at) };
        }
        let most = arity.most.unwrap_or(0) + 1;
        arity.most = Some(most);
        // A required parameter makes the optional ones before it required too.
        if !optional {
            arity.least = most;
        }
    }
    Some(arity)
}

fn rust_arity(t: &Tokens, open: usize) -> Option<Arity> {
    let parts = parts(t, open, true)?;
    // The first part may be `self`, `&self`, `&'a mut self` or `self: Box<Self>`.
    let own = parts.first().is_some_and(|part| {
        let name = part.clone().take_while(|&ix| !t.is(ix, b':')).last();
        name.is_some_and(|ix| t.is_word(ix, "self"))
    });
    let count = parts.len() - usize::from(own);
    Some(Arity { least: count, most: Some(count) })
}

fn go_arity(t: &Tokens, open: usize) -> Option<Arity> {
    let parts = parts(t, open, false)?;
    let count = parts.len();
    let open_ended = parts.last().is_some_and(|part| part.clone().any(|ix| t.is(ix, b'.') && t.is(ix + 1, b'.')));
    if open_ended {
        return Some(Arity { least: count - 1, most: None });
    }
    Some(Arity { least: count, most: Some(count) })
}

fn python_arity(t: &Tokens, open: usize) -> Option<Arity> {
    let mut arity = Arity { least: 0, most: Some(0) };
    for (ix, part) in parts(t, open, false)?.into_iter().enumerate() {
        let own = matches!(t.word(part.start), Some("self" | "cls"));
        if ix == 0 && own || t.is(part.start, b'/') {
            continue;
        }
        if t.is(part.start, b'*') {
            // A bare `*` only starts the parameters that must be named.
            if part.len() > 1 {
                arity.most = None;
            }
            continue;
        }
        let mut at = part.start;
        let mut optional = false;
        while at < part.end {
            optional |= t.is(at, b'=');
            at = t.next(at);
        }
        arity.least += usize::from(!optional);
        arity.most = arity.most.map(|most| most + 1);
    }
    Some(arity)
}

/// How many arguments a call passes, or nothing when the text alone cannot say.
pub fn arguments(t: &Tokens, open: usize) -> Option<usize> {
    let parts = parts(t, open, false)?;
    let unclear = |part: &Range<usize>| {
        let mut at = part.start;
        while at < part.end {
            let arrow = t.arrow(at, b'=');
            let spread = t.is(at, b'.') && t.is(at + 1, b'.')
                || t.language == Language::Python && at == part.start && t.is(at, b'*');
            let angle = !arrow && (t.is(at, b'<') || t.is(at, b'>'));
            if spread || angle || t.is(at, b'|') || t.is_word(at, "lambda") || t.is_word(at, "for") {
                return true;
            }
            at = if arrow { at + 2 } else { t.next(at) };
        }
        false
    };
    if parts.iter().any(unclear) {
        return None;
    }
    // `f(g())` in Go may pass every result of `g`.
    if t.language == Language::Go && parts.len() == 1 && t.is(parts[0].end - 1, b')') {
        return None;
    }
    Some(parts.len())
}
