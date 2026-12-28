//! Finds the parts of a sentence that say something was done, and what they name. A phrase that is
//! not surely a report is left out: a missed claim costs little, a wrong one costs trust.

use std::ops::Range;

use super::text::{Mark, Sentence, Token, tokens};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NameKind {
    File,
    Folder,
    /// An identifier, looked for as a whole word.
    Symbol,
    /// Other code, looked for as written.
    Snippet,
    Command,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Name {
    pub kind: NameKind,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Check {
    Tests,
    Types,
    Lint,
    Build,
    Migration,
}

impl Check {
    pub fn noun(self) -> &'static str {
        match self {
            Self::Tests => "test run",
            Self::Types => "type check",
            Self::Lint => "lint run",
            Self::Build => "build",
            Self::Migration => "migration",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Create,
    Change,
    Remove,
    Rename,
    Fix,
    /// "X now does this": only counts when X turns out to be a file or a name in the diff.
    Now,
    AddTest,
    EditTests,
    Untouched,
    /// Nobody else uses it.
    NoOther,
    /// Nothing uses it any more.
    NoneLeft,
    /// A check passed.
    Passes(Check),
    /// A check or a command ran.
    Ran(Option<Check>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub kind: Kind,
    /// What was changed.
    pub names: Vec<Name>,
    /// Where: "to `a.ts`".
    pub places: Vec<Name>,
    /// Mentioned beside it: "using `foo`". Finding one supports the claim, missing it proves nothing.
    pub beside: Vec<Name>,
    /// The plain words of what was changed, in lower case.
    pub words: Vec<String>,
    /// The number in "21 tests pass".
    pub count: Option<u32>,
    /// "All tests", not just some.
    pub all: bool,
    /// The bytes of the sentence that make the claim.
    pub part: Range<usize>,
}

impl Claim {
    fn new(kind: Kind, part: Range<usize>) -> Self {
        let (names, places, beside, words) = Default::default();
        Self { kind, names, places, beside, words, count: None, all: false, part }
    }
}

/// Past form, plain form, what it does.
const VERBS: &[(&str, &str, Kind)] = &[
    ("added", "add", Kind::Create),
    ("created", "create", Kind::Create),
    ("introduced", "introduce", Kind::Create),
    ("implemented", "implement", Kind::Create),
    ("wrote", "write", Kind::Create),
    ("registered", "register", Kind::Create),
    ("mounted", "mount", Kind::Create),
    ("defined", "define", Kind::Create),
    ("inserted", "insert", Kind::Create),
    ("appended", "append", Kind::Create),
    ("documented", "document", Kind::Create),
    ("updated", "update", Kind::Change),
    ("changed", "change", Kind::Change),
    ("modified", "modify", Kind::Change),
    ("edited", "edit", Kind::Change),
    ("extended", "extend", Kind::Change),
    ("refactored", "refactor", Kind::Change),
    ("rewrote", "rewrite", Kind::Change),
    ("reworked", "rework", Kind::Change),
    ("replaced", "replace", Kind::Change),
    ("simplified", "simplify", Kind::Change),
    ("adjusted", "adjust", Kind::Change),
    ("switched", "switch", Kind::Change),
    ("converted", "convert", Kind::Change),
    ("migrated", "migrate", Kind::Change),
    ("wrapped", "wrap", Kind::Change),
    ("tightened", "tighten", Kind::Change),
    ("hardened", "harden", Kind::Change),
    ("bumped", "bump", Kind::Change),
    ("upgraded", "upgrade", Kind::Change),
    ("extracted", "extract", Kind::Change),
    ("exported", "export", Kind::Change),
    ("exposed", "expose", Kind::Change),
    ("wired", "wire", Kind::Change),
    ("moved", "move", Kind::Change),
    ("set", "set", Kind::Change),
    ("removed", "remove", Kind::Remove),
    ("deleted", "delete", Kind::Remove),
    ("dropped", "drop", Kind::Remove),
    ("stripped", "strip", Kind::Remove),
    ("renamed", "rename", Kind::Rename),
    ("fixed", "fix", Kind::Fix),
    ("patched", "patch", Kind::Fix),
    ("corrected", "correct", Kind::Fix),
    ("resolved", "resolve", Kind::Fix),
    ("ran", "run", Kind::Ran(None)),
    ("reran", "rerun", Kind::Ran(None)),
    ("re-ran", "re-run", Kind::Ran(None)),
    ("executed", "execute", Kind::Ran(None)),
    ("applied", "apply", Kind::Ran(None)),
];

/// Passive forms that differ from the past.
const PARTICIPLES: &[(&str, &str)] =
    &[("written", "wrote"), ("rewritten", "rewrote"), ("run", "ran"), ("rerun", "reran"), ("gone", "removed")];

/// Any of these before a verb, and the sentence is a plan, a wish or a condition.
const MODAL: &[&str] = &[
    "will",
    "won't",
    "would",
    "wouldn't",
    "should",
    "shouldn't",
    "could",
    "couldn't",
    "can",
    "can't",
    "cannot",
    "might",
    "may",
    "must",
    "shall",
    "if",
    "unless",
    "whether",
    "going",
    "gonna",
    "plan",
    "planning",
    "planned",
    "want",
    "wants",
    "wanted",
    "need",
    "needs",
    "needed",
    "let",
    "let's",
    "suggest",
    "recommend",
    "propose",
    "consider",
    "todo",
    "to-do",
    "i'll",
    "we'll",
    "you'll",
    "it'll",
    "they'll",
    "i'd",
    "we'd",
    "you'd",
    "please",
    "assuming",
    "suppose",
    "once",
    "suggestion",
    "expect",
    "tried",
    "trying",
    "failed",
    "unable",
];

const ADVERBS: &[&str] = &[
    "also",
    "then",
    "now",
    "just",
    "successfully",
    "finally",
    "first",
    "and",
    "have",
    "has",
    "i've",
    "we've",
    "only",
    "both",
    "all",
    "additionally",
    "simply",
    "therefore",
    "afterwards",
    "next",
];

/// Who may be the one who did it.
const DOERS: &[&str] = &[
    "i",
    "we",
    "coder",
    "coders",
    "agent",
    "agents",
    "subagent",
    "subagents",
    "scout",
    "reviewer",
    "writer",
    "planner",
    "builder",
    "orchestrator",
    "lead",
    "team",
    "change",
    "commit",
    "patch",
    "pr",
    "diff",
    "branch",
];

/// Signs that the thing happened at another time or by other hands.
const ELSEWHERE: &[&str] =
    &["upstream", "originally", "previously", "earlier", "already", "ago", "yesterday", "last", "2023", "2024", "2025"];

const PLACE: &[&str] = &["to", "in", "into", "inside", "under", "within", "at", "on", "across", "onto"];

const BESIDE: &[&str] = &[
    "with", "using", "for", "via", "like", "instead", "without", "between", "by", "as", "than", "against", "per",
    "rather", "based", "similar", "matching", "next", "through", "around", "over", "after", "before", "from",
];

/// The object ends here: what follows is a reason or another statement.
const STOP: &[&str] = &[
    "so",
    "which",
    "because",
    "that",
    "when",
    "while",
    "where",
    "since",
    "if",
    "but",
    "who",
    "until",
    "unless",
    "although",
    "though",
    "otherwise",
];

const FILLER: &[&str] = &[
    "the", "a", "an", "new", "all", "any", "its", "their", "our", "this", "these", "those", "some", "of", "and",
    "both", "it", "them", "one", "two", "three", "more", "each", "every", "single", "existing", "small", "few",
    "several", "other", "now", "also",
];

const EXTENSIONS: &[&str] = &[
    "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "rs", "py", "go", "java", "kt", "kts", "swift", "c", "h",
    "cc", "cpp", "hpp", "cs", "rb", "php", "ex", "exs", "erl", "hs", "ml", "scala", "clj", "lua", "dart", "zig",
    "json", "jsonc", "toml", "yaml", "yml", "xml", "ini", "cfg", "conf", "env", "lock", "md", "mdx", "txt", "rst",
    "css", "scss", "less", "html", "htm", "vue", "svelte", "astro", "sh", "bash", "ps1", "bat", "sql", "prisma",
    "graphql", "gql", "proto", "csv", "svg", "png", "snap", "gradle", "tf", "nix",
];

const FILES: &[&str] = &["dockerfile", "makefile", "justfile", "procfile", "gemfile", "rakefile", ".gitignore", ".env"];

const RUNNERS: &[&str] = &[
    "bun",
    "bunx",
    "npm",
    "npx",
    "pnpm",
    "yarn",
    "deno",
    "node",
    "cargo",
    "go",
    "python",
    "python3",
    "pytest",
    "uv",
    "make",
    "just",
    "tsc",
    "eslint",
    "vitest",
    "jest",
    "turbo",
    "git",
    "docker",
    "gradle",
    "./gradlew",
    "mvn",
    "ruff",
    "mypy",
    "rake",
    "bundle",
    "dotnet",
    "swift",
    "mix",
    "prisma",
];

/// Written like identifiers, but only names of products.
const BRANDS: &[&str] = &[
    "typescript",
    "javascript",
    "github",
    "gitlab",
    "webauthn",
    "postgresql",
    "macos",
    "graphql",
    "openai",
    "oauth",
    "ios",
    "youtube",
    "sqlite",
    "mysql",
    "mongodb",
    "websocket",
    "websockets",
    "opencode",
    "banyancode",
    "devops",
    "linkedin",
    "vscode",
    "webgl",
    "webgpu",
    "clickhouse",
    "dynamodb",
    "jsdoc",
    "eslint",
    "ipados",
    "iphone",
    "bittorrent",
    "powershell",
    "fastapi",
    "nextjs",
    "tailwindcss",
    "openapi",
    "webassembly",
];

/// The path of a file mention, without a line number behind it.
pub fn without_line(text: &str) -> &str {
    let text = text.split("#L").next().unwrap_or(text);
    let mut end = text.len();
    while let Some((head, tail)) = text[..end].rsplit_once(':') {
        if tail.is_empty() || !tail.chars().all(|c| c.is_ascii_digit() || c == '-') {
            break;
        }
        end = head.len();
    }
    &text[..end]
}

fn is_file(text: &str, code: bool) -> bool {
    if text.contains(char::is_whitespace) || text.contains("://") || text.contains(['(', '{', '<', '*', '"']) {
        return false;
    }
    let name = text.rsplit(['/', '\\']).next().unwrap_or(text);
    if FILES.contains(&name.to_lowercase().as_str()) {
        return code || name.starts_with(char::is_uppercase);
    }
    let Some((stem, extension)) = name.rsplit_once('.') else { return false };
    if !EXTENSIONS.contains(&extension.to_lowercase().as_str()) {
        return false;
    }
    // "Node.js" is a product, `.env` and "session.ts" are files.
    let product = !code && extension == "js" && name.starts_with(char::is_uppercase) && name == text;
    !product && (!stem.is_empty() || code)
}

fn is_identifier(text: &str) -> bool {
    text.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '$')
        && text.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
}

/// What a token names, if anything.
pub fn name_of(token: &Token) -> Option<Name> {
    let named = |kind, text: &str| Some(Name { kind, text: text.to_owned() });
    let code = match token.mark {
        Mark::Code => true,
        Mark::Word => false,
        Mark::Quote | Mark::Break => return None,
    };
    let text = without_line(&token.raw);
    if text.len() < 3 || text.len() > 160 {
        return None;
    }
    if is_file(text, code) {
        return named(NameKind::File, text);
    }
    let call = text.split_once('(').filter(|(head, _)| text.ends_with(')') && !head.is_empty());
    let bare = call.map_or(text, |(head, _)| head);
    if !code {
        let inner = bare.chars().zip(bare.chars().skip(1)).any(|(a, b)| a.is_lowercase() && b.is_uppercase());
        let shaped = inner || bare.trim_matches('_').contains('_') || call.is_some();
        let known = BRANDS.contains(&bare.to_lowercase().as_str());
        return (is_identifier(bare) && shaped && !known).then(|| Name { kind: NameKind::Symbol, text: bare.into() });
    }
    let mut words = text.split_whitespace();
    let first = words.next().unwrap_or_default();
    if words.next().is_some() {
        let kind = if RUNNERS.contains(&first) { NameKind::Command } else { NameKind::Snippet };
        return named(kind, text);
    }
    if is_identifier(bare) {
        return named(NameKind::Symbol, bare);
    }
    let folder = text.contains('/') && !text.starts_with(['/', '@']) && !text.contains(['(', '<', '*', ':', '"']);
    if folder {
        return named(NameKind::Folder, text.trim_end_matches('/'));
    }
    named(NameKind::Snippet, text)
}

/// Every claim one sentence makes.
pub fn claims(sentence: &Sentence) -> Vec<Claim> {
    let tokens = tokens(&sentence.text);
    let addressed = tokens.first().is_some_and(|first| matches!(first.low.as_str(), "you" | "your"));
    if sentence.text.trim_end().ends_with('?') || addressed {
        return Vec::new();
    }
    let line = Line { tokens: &tokens, done: sentence.done };
    let mut out = line.changes();
    out.extend(line.nows());
    out.extend(line.untouched());
    out.extend(line.others());
    out.extend(line.checks());
    if out.is_empty()
        && sentence.done
        && let Some(name) = tokens.first().and_then(name_of).filter(|name| name.kind == NameKind::File)
        && tokens.get(1).is_some_and(|token| token.mark == Mark::Break)
        && !line.modal(0, tokens.len())
    {
        let mut claim = Claim::new(Kind::Change, 0..sentence.text.len());
        claim.names.push(name);
        out.push(claim);
    }
    out.sort_by_key(|claim| claim.part.start);
    out
}

struct Line<'a> {
    tokens: &'a [Token],
    done: bool,
}

fn verb(low: &str) -> Option<Kind> {
    let low = PARTICIPLES.iter().find(|(form, _)| *form == low).map_or(low, |(_, past)| past);
    VERBS.iter().find(|(past, ..)| *past == low).map(|(.., kind)| *kind)
}

/// "Add" and "Adds", for lists of what was done.
fn listed_verb(low: &str) -> Option<Kind> {
    let same = |base: &str| {
        low == base
            || low.strip_suffix('s') == Some(base)
            || low.strip_suffix("es") == Some(base)
            || low.strip_suffix("ies").is_some_and(|stem| base.strip_suffix('y') == Some(stem))
    };
    VERBS.iter().find(|(_, base, _)| same(base)).map(|(.., kind)| *kind)
}

fn is_link(low: &str) -> bool {
    matches!(low, "and" | "but" | "then" | "or" | "plus")
}

impl Line<'_> {
    fn low(&self, at: usize) -> &str {
        self.tokens.get(at).map_or("", |token| token.low.as_str())
    }

    fn is_break(&self, at: usize) -> bool {
        self.tokens.get(at).is_some_and(|token| token.mark == Mark::Break)
    }

    /// Where the clause around `at` begins.
    fn start(&self, at: usize) -> usize {
        (0..at).rev().find(|&ix| self.is_break(ix) || is_link(self.low(ix))).map_or(0, |ix| ix + 1)
    }

    /// Whether a plan or condition stands before `to`, since the last hard stop.
    fn modal(&self, from: usize, to: usize) -> bool {
        let from = (from..to).rev().find(|&ix| self.low(ix) == ";").map_or(from, |ix| ix + 1);
        (from..to).any(|ix| MODAL.contains(&self.low(ix)))
    }

    fn part(&self, from: usize, to: usize) -> Range<usize> {
        let start = self.tokens.get(from).map_or(0, |token| token.span.start);
        let end = to.checked_sub(1).and_then(|ix| self.tokens.get(ix)).map_or(start, |token| token.span.end);
        start..end.max(start)
    }

    /// Whether the words before a verb let it be a report. `carried` is what the clause before said.
    fn may_report(&self, from: usize, at: usize, carried: Option<bool>) -> bool {
        let mut left: Vec<&str> = (from..at).map(|ix| self.low(ix)).collect();
        // Code and quotes have no words, so they count as a subject nobody knows.
        while left.first().is_some_and(|word| ADVERBS.contains(word)) {
            left.remove(0);
        }
        while left.last().is_some_and(|word| ADVERBS.contains(word)) {
            left.pop();
        }
        if let Some(subject) = left.last() {
            let clause = matches!(left[0], "when" | "after" | "before" | "until" | "since" | "as" | "while");
            return !clause && DOERS.contains(subject);
        }
        if let Some(carried) = carried {
            return carried;
        }
        if from == 0 {
            return true;
        }
        // "In `a.ts`, added": a place, a file or a word such as "Done" may stand in front.
        let before = self.start(from - 1);
        let short = from - 1 - before <= 2;
        let led = matches!(self.low(before), "in" | "to" | "for" | "on" | "under" | "inside" | "at" | "per" | "as");
        self.is_break(from - 1) && before == 0 && (short || led)
    }

    /// The thing a passive verb acted on: "`a.ts` was removed". Gives where it begins.
    fn passive(&self, from: usize, at: usize, kind: Kind) -> bool {
        let mut words: Vec<&str> = (from..at).map(|ix| self.low(ix)).collect();
        let now = words.contains(&"now");
        while words.last().is_some_and(|word| ADVERBS.contains(word) && !matches!(*word, "has" | "have")) {
            words.pop();
        }
        let aux = words.pop().unwrap_or_default();
        let fits = match aux {
            "was" | "were" => true,
            "been" => matches!(words.pop(), Some("has" | "have")),
            "is" | "are" => now || matches!(kind, Kind::Remove | Kind::Rename),
            _ => false,
        };
        let first = words.first().copied().unwrap_or_default();
        let vague = matches!(
            first,
            "" | "no"
                | "none"
                | "nothing"
                | "which"
                | "that"
                | "who"
                | "it"
                | "this"
                | "when"
                | "after"
                | "before"
                | "as"
        ) && self.tokens.get(from).is_none_or(|token| token.mark == Mark::Word);
        fits && !vague && !words.is_empty()
    }

    fn elsewhere(&self, from: usize, to: usize) -> bool {
        (from..to).any(|ix| {
            ELSEWHERE.contains(&self.low(ix)) || (self.low(ix) == "by" && matches!(self.low(ix + 1), "you" | "the"))
        })
    }

    fn changes(&self) -> Vec<Claim> {
        let mut out: Vec<Claim> = Vec::new();
        let mut carried = None;
        for at in 0..self.tokens.len() {
            let low = self.low(at);
            let from = self.start(at);
            let opens = self.done && (from..at).all(|ix| ADVERBS.contains(&self.low(ix)));
            let listed = opens.then(|| listed_verb(low)).flatten();
            let Some(kind) = verb(low).or(listed) else { continue };
            // "Set it before you start" is advice, and "run" is rarely a report.
            let bare = matches!(low, "set" | "run" | "rerun");
            let passive = self.passive(from, at, kind);
            let active = !passive
                && (self.may_report(from, at, carried) && (!bare || carried == Some(true) || from < at)
                    || listed.is_some() && self.may_report(from, at, carried.or(Some(true))));
            let end = self.object_end(at + 1);
            // "Updated types are exported" describes types.
            let describes = !passive
                && from == at
                && (at + 1..end)
                    .any(|ix| matches!(self.low(ix), "is" | "are" | "was" | "were" | "will" | "have" | "has"));
            let fine = (passive || active) && !describes && !self.modal(0, at) && !self.elsewhere(from, end);
            if !passive {
                carried = Some(fine);
            }
            if !fine {
                continue;
            }
            let mut claim = Claim::new(kind, self.part(from, if passive { at + 1 } else { end }));
            if passive {
                self.collect(from, at.saturating_sub(1), kind, &mut claim);
                self.collect_places(at + 1, end, &mut claim);
            } else {
                self.collect(at + 1, end, kind, &mut claim);
            }
            if claim.places.is_empty() && !passive {
                self.collect_lead(from, &mut claim);
            }
            if let Some(claim) = self.refine(claim, low, at + 1, end) {
                out.push(claim);
            }
        }
        out
    }

    /// Settles what kind of change it was, now that the object is known.
    fn refine(&self, mut claim: Claim, verb: &str, from: usize, end: usize) -> Option<Claim> {
        let tests = claim.words.iter().position(|word| matches!(word.as_str(), "test" | "tests" | "spec" | "specs"));
        let helper = tests.and_then(|ix| claim.words.get(ix + 1)).is_some_and(|word| {
            matches!(
                word.as_str(),
                "helper"
                    | "helpers"
                    | "file"
                    | "fixture"
                    | "fixtures"
                    | "utility"
                    | "command"
                    | "script"
                    | "id"
                    | "ids"
                    | "harness"
                    | "runner"
                    | "data"
                    | "page"
                    | "account"
                    | "environment"
            )
        });
        let tests = tests.is_some() && !helper;
        match claim.kind {
            Kind::Create if tests => claim.kind = Kind::AddTest,
            Kind::Change | Kind::Fix if tests && claim.names.is_empty() => claim.kind = Kind::EditTests,
            Kind::Change if verb.starts_with("move") => {
                let to = (from..end).any(|ix| matches!(self.low(ix), "to" | "into" | "→"));
                let file = |name: &Name| name.kind == NameKind::File;
                if to && claim.names.len() == 1 && file(&claim.names[0]) && claim.places.len() == 1 {
                    claim.kind = if file(&claim.places[0]) { Kind::Rename } else { Kind::Change };
                    claim.names.append(&mut claim.places);
                }
            }
            Kind::Rename => {
                let (mut places, mut beside) = (std::mem::take(&mut claim.places), std::mem::take(&mut claim.beside));
                claim.names.append(&mut places);
                claim.names.append(&mut beside);
                claim.names.truncate(2);
            }
            Kind::Ran(_) => return ran(claim, verb),
            _ => {}
        }
        let empty = claim.names.is_empty() && claim.places.is_empty() && claim.beside.is_empty();
        (!empty || !claim.words.is_empty()).then_some(claim)
    }

    fn object_end(&self, from: usize) -> usize {
        let mut at = from;
        while at < self.tokens.len() {
            let low = self.low(at);
            if STOP.contains(&low) || matches!(low, ";" | "." | "(" | "—" | "–" | "-") {
                return at;
            }
            if self.is_break(at) || is_link(low) {
                // Another verb or another doer starts the next statement.
                let next = (at + 1..self.tokens.len())
                    .find(|&ix| !(ADVERBS.contains(&self.low(ix)) || self.is_break(ix) || is_link(self.low(ix))));
                let Some(next) = next else { return at };
                let word = self.low(next);
                if verb(word).is_some() || matches!(word, "i" | "we" | "the" | "it" | "all" | "nothing" | "no" | "kept")
                {
                    return at;
                }
                let speaks = (next..self.tokens.len())
                    .take_while(|&ix| !self.is_break(ix) && !is_link(self.low(ix)))
                    .any(|ix| {
                        matches!(
                            self.low(ix),
                            "is" | "are" | "was" | "were" | "has" | "now" | "will" | "didn't" | "did"
                        )
                    });
                if speaks {
                    return at;
                }
            }
            at += 1;
        }
        at
    }

    fn collect(&self, from: usize, to: usize, kind: Kind, claim: &mut Claim) {
        #[derive(PartialEq)]
        enum At {
            Object,
            Place,
            Beside,
        }
        let mut at = At::Object;
        for ix in from..to {
            let token = &self.tokens[ix];
            let low = token.low.as_str();
            if token.mark == Mark::Break {
                continue;
            }
            if ix > from || kind != Kind::Ran(None) {
                let taken = kind == Kind::Remove && low == "from";
                if PLACE.contains(&low) || taken {
                    let next = (ix + 1..to)
                        .find(|&ix| !FILLER.contains(&self.low(ix)))
                        .and_then(|ix| name_of(&self.tokens[ix]))
                        .is_some_and(|name| matches!(name.kind, NameKind::File | NameKind::Folder | NameKind::Symbol));
                    at = if next { At::Place } else { At::Beside };
                    if !next {
                        // "to the sign-in sheet": still words that say what changed.
                        claim.words.extend(self.plain_words(ix + 1, to));
                        self.collect_beside(ix + 1, to, claim);
                        return;
                    }
                    continue;
                }
                if BESIDE.contains(&low) {
                    at = At::Beside;
                    continue;
                }
            }
            if let Some(name) = name_of(token) {
                match at {
                    At::Object => claim.names.push(name),
                    At::Place => claim.places.push(name),
                    At::Beside => claim.beside.push(name),
                }
                continue;
            }
            if at == At::Object && token.mark == Mark::Word && !FILLER.contains(&low) {
                claim.words.push(low.to_owned());
            }
        }
    }

    fn plain_words(&self, from: usize, to: usize) -> Vec<String> {
        (from..to)
            .take_while(|&ix| !self.is_break(ix) && !BESIDE.contains(&self.low(ix)))
            .filter(|&ix| self.tokens[ix].mark == Mark::Word && name_of(&self.tokens[ix]).is_none())
            .map(|ix| self.low(ix).to_owned())
            .filter(|word| !FILLER.contains(&word.as_str()))
            .collect()
    }

    fn collect_beside(&self, from: usize, to: usize, claim: &mut Claim) {
        claim.beside.extend((from..to).filter_map(|ix| name_of(&self.tokens[ix])));
    }

    fn collect_places(&self, from: usize, to: usize, claim: &mut Claim) {
        let places = (from..to).filter_map(|ix| name_of(&self.tokens[ix]));
        claim.places.extend(places.filter(|name| matches!(name.kind, NameKind::File | NameKind::Folder)));
    }

    /// The file in "In `a.ts`, added ..." and "`a.ts`: added ...".
    fn collect_lead(&self, from: usize, claim: &mut Claim) {
        if from == 0 || !self.is_break(from - 1) {
            return;
        }
        let before = self.start(from - 1);
        let led = matches!(self.low(before), "in" | "to" | "on" | "under" | "inside" | "for");
        let only = from - 1 - before == 1;
        if before == 0 && (led || only) {
            self.collect_places(before, from - 1, claim);
        }
    }

    /// "`createSession` now takes options", "The sign-in sheet now shows a button".
    fn nows(&self) -> Vec<Claim> {
        let mut out = Vec::new();
        for at in 1..self.tokens.len() {
            let from = self.start(at);
            let next = self.low(at + 1);
            if self.low(at) != "now" || from == at || matches!(next, "" | "that" | "and") || self.modal(0, at) {
                continue;
            }
            if verb(next).is_some() || matches!(self.low(from), "i" | "we" | "it" | "right" | "you" | "there" | "for") {
                continue;
            }
            let end = (at..self.tokens.len())
                .find(|&ix| self.is_break(ix) || STOP.contains(&self.low(ix)))
                .unwrap_or(self.tokens.len());
            let mut claim = Claim::new(Kind::Now, self.part(from, end));
            self.collect(from, at, Kind::Now, &mut claim);
            claim.words.retain(|word| !matches!(word.as_str(), "is" | "are"));
            if !claim.names.is_empty() || claim.words.len() > 1 {
                out.push(claim);
            }
        }
        out
    }

    fn untouched(&self) -> Vec<Claim> {
        let mut out = Vec::new();
        for at in 0..self.tokens.len() {
            let low = self.low(at);
            let from = self.start(at);
            let touch =
                |word: &str| ["touch", "chang", "modif", "edit", "alter"].iter().any(|stem| word.starts_with(stem));
            let not = matches!(low, "didn't" | "haven't" | "without")
                || (low == "not" && at > 0 && matches!(self.low(at - 1), "did" | "have" | "has"));
            let subject = (from..at).map(|ix| self.low(ix)).find(|word| !matches!(*word, "did" | "have" | "also"));
            let theirs = low != "without" && subject.is_some_and(|word| !DOERS.contains(&word));
            let mut claim = Claim::new(Kind::Untouched, 0..0);
            if not && touch(self.low(at + 1)) && !theirs {
                let end = self.object_end(at + 2);
                claim.part = self.part(if low == "without" { at } else { from }, end);
                self.collect(at + 2, end, Kind::Untouched, &mut claim);
            } else if matches!(low, "left" | "kept") && self.may_report(from, at, Some(true)) {
                let end = self.object_end(at + 1);
                let as_is = |ix: usize| {
                    matches!(self.low(ix), "alone" | "untouched" | "unchanged" | "intact" | "as-is")
                        || (self.low(ix) == "as" && self.low(ix + 1) == "is")
                };
                let Some(last) = (at + 1..end).find(|&ix| as_is(ix)) else { continue };
                claim.part = self.part(from, last + 1);
                self.collect(at + 1, last, Kind::Untouched, &mut claim);
            } else if matches!(low, "unchanged" | "untouched")
                && at > from
                && matches!(self.low(at - 1), "is" | "are" | "was" | "were" | "stays" | "stay" | "remains" | "remain")
            {
                claim.part = self.part(from, at + 1);
                self.collect(from, at - 1, Kind::Untouched, &mut claim);
                claim.words.clear();
            } else if low == "changes"
                && self.low(at.wrapping_sub(1)) == "no"
                && matches!(self.low(at + 1), "to" | "in")
            {
                let end = self.object_end(at + 2);
                claim.part = self.part(at - 1, end);
                self.collect(at + 2, end, Kind::Untouched, &mut claim);
            } else {
                continue;
            }
            let modal = self.modal(0, at);
            claim.names.append(&mut claim.places);
            if !modal && !(claim.names.is_empty() && claim.words.is_empty()) {
                out.push(claim);
            }
        }
        out
    }

    /// "No other callers of `x`", "`x` is no longer used", "nothing else reads `x`".
    fn others(&self) -> Vec<Claim> {
        let uses = |word: &str| {
            matches!(
                word,
                "caller"
                    | "callers"
                    | "usage"
                    | "usages"
                    | "use"
                    | "uses"
                    | "reference"
                    | "references"
                    | "consumer"
                    | "consumers"
                    | "importer"
                    | "importers"
                    | "imports"
                    | "reader"
                    | "readers"
                    | "site"
                    | "sites"
            )
        };
        let acts = |word: &str| {
            matches!(
                word,
                "uses" | "calls" | "reads" | "imports" | "references" | "used" | "referenced" | "called" | "imported"
            )
        };
        for at in 0..self.tokens.len() {
            let low = self.low(at);
            let end = (at..self.tokens.len()).find(|&ix| self.is_break(ix) || is_link(self.low(ix)));
            let end = end.unwrap_or(self.tokens.len());
            let near = (at + 1..end.min(at + 5)).find(|&ix| uses(self.low(ix)));
            let word = (at + 1..end.min(at + 9)).find(|&ix| acts(self.low(ix)));
            let next = self.low(at + 1);
            let (kind, last) = match (low, near, word) {
                ("no", _, Some(ix)) if next == "longer" => (Kind::NoneLeft, ix),
                ("no", Some(ix), _) if matches!(next, "remaining" | "more" | "references") || ix == at + 1 => {
                    (Kind::NoneLeft, ix)
                }
                ("no", Some(ix), _) if next == "other" => (Kind::NoOther, ix),
                ("nothing" | "nobody", _, Some(ix)) if next == "else" => (Kind::NoOther, ix),
                ("nothing" | "nobody", _, Some(ix)) => (Kind::NoneLeft, ix),
                _ => continue,
            };
            if self.modal(0, at) || matches!(self.low(self.start(at)), "check" | "verify" | "confirm" | "make") {
                return Vec::new();
            }
            let named = |from: usize, to: usize| -> Option<Name> {
                (from..to)
                    .filter_map(|ix| name_of(&self.tokens[ix]))
                    .find(|name| matches!(name.kind, NameKind::File | NameKind::Symbol | NameKind::Snippet))
            };
            let from = self.start(at);
            let mut claim = Claim::new(kind, self.part(from, end));
            claim.names.extend(named(last + 1, end).or_else(|| named(from, at)).or_else(|| named(0, from)));
            claim.words = self.plain_words(from, end);
            return vec![claim];
        }
        Vec::new()
    }

    /// "All 21 tests pass", "typecheck is clean", "no lint errors".
    fn checks(&self) -> Vec<Claim> {
        let bad = |ix: usize| {
            let low = self.low(ix);
            let zero = ix > 0 && matches!(self.low(ix - 1), "0" | "no" | "zero" | "without" | "never");
            (low.starts_with("fail") || matches!(low, "except" | "broken" | "red" | "apart")) && !zero
        };
        if (0..self.tokens.len()).any(bad) {
            return Vec::new();
        }
        let mut out: Vec<Claim> = Vec::new();
        let mut from = 0;
        while from < self.tokens.len() {
            let end = (from..self.tokens.len()).find(|&ix| matches!(self.low(ix), "," | ";" | "(" | ")" | "—" | "–"));
            let end = end.unwrap_or(self.tokens.len());
            self.check(from, end, &mut out);
            from = end + 1;
        }
        out
    }

    fn check(&self, from: usize, end: usize, out: &mut Vec<Claim>) {
        let noun = |ix: usize| -> Option<Check> {
            let token = self.tokens.get(ix)?;
            if token.mark == Mark::Code {
                return super::log::checks_of(&token.raw).first().copied();
            }
            Some(match token.low.as_str() {
                "tests" | "test" | "suite" | "specs" | "suites" => Check::Tests,
                "typecheck" | "typechecks" | "type-check" | "type-checks" | "typechecking" | "tsc" | "compiles" => {
                    Check::Types
                }
                "type" if matches!(self.low(ix + 1), "check" | "checks" | "checking" | "errors") => Check::Types,
                "types" if matches!(self.low(ix + 1), "check" | "pass" | "are") => Check::Types,
                "lint" | "lints" | "linter" | "linting" | "eslint" | "clippy" | "biome" | "ruff" => Check::Lint,
                "build" | "builds" => Check::Build,
                _ => return None,
            })
        };
        let good = |ix: usize| {
            matches!(
                self.low(ix),
                "pass"
                    | "passes"
                    | "passed"
                    | "passing"
                    | "green"
                    | "clean"
                    | "cleanly"
                    | "succeeds"
                    | "succeeded"
                    | "succeed"
                    | "successful"
                    | "successfully"
            )
        };
        let mut seen: Vec<Check> = Vec::new();
        for at in from..end {
            let Some(check) = noun(at).filter(|check| !seen.contains(check)) else { continue };
            let low = self.low(at);
            let zero = |ix: usize| matches!(self.low(ix), "no" | "0" | "zero" | "without" | "any");
            let errors = |ix: usize| matches!(self.low(ix), "error" | "errors" | "warnings" | "issues" | "problems");
            // "No type errors", "without lint warnings".
            let clear = at > from && zero(at - 1) && (errors(at + 1) || errors(at + 2));
            let after =
                (at + 1..end.min(at + 9)).find(|&ix| good(ix) || (zero(ix) && (errors(ix + 1) || errors(ix + 2))));
            // "Passes all tests", but not "passing tests", which describes them.
            let before = (from..at).rev().take(4).find(|&ix| {
                matches!(self.low(ix), "pass" | "passes" | "passed")
                    && (ix + 1..at).all(|ix| FILLER.contains(&self.low(ix)))
            });
            let whole = matches!(low, "compiles")
                && at > from
                && matches!(self.low(at - 1), "it" | "everything" | "code" | "project" | "still" | "all");
            let last = match (clear, after, before) {
                (true, ..) => at + 1,
                (_, Some(ix), _) if !matches!(self.low(ix + 1), "through" | "in" | "the" | "a") => ix,
                (_, _, Some(_)) => at,
                _ if whole => at,
                _ => continue,
            };
            let first = before.unwrap_or(at).min(at);
            let blocked = (from..=last).any(|ix| {
                let low = self.low(ix);
                low.ends_with("n't")
                    || matches!(
                        low,
                        "not"
                            | "never"
                            | "make"
                            | "makes"
                            | "making"
                            | "ensure"
                            | "get"
                            | "getting"
                            | "keep"
                            | "so"
                            | "until"
                            | "when"
                            | "whenever"
                            | "before"
                            | "to"
                            | "check"
                            | "verify"
                            | "confirm"
                            | "see"
                            | "expected"
                            | "that's"
                            | "previously"
                            | "that"
                            | "which"
                            | "as"
                            | "for"
                            | "while"
                            | "waiting"
                            | "you"
                    ) && !self.told(ix, at)
            });
            if blocked || self.modal(0, last.max(first)) {
                continue;
            }
            seen.push(check);
            let head = self.start(first).max(from);
            let mut claim = Claim::new(Kind::Passes(check), self.part(head, last + 1));
            claim.all = (head..at).any(|ix| matches!(self.low(ix), "all" | "every" | "everything" | "full" | "whole"));
            let number = |ix: usize| self.low(ix).replace(',', "").parse::<u32>().ok();
            claim.count = (at.saturating_sub(2)..last).filter(|&ix| ix >= from).find_map(number);
            claim.names.extend(name_of(&self.tokens[at]).filter(|name| name.kind == NameKind::Command));
            out.push(claim);
        }
    }

    /// "Verified that the tests pass" and "the type check passes" do report.
    fn told(&self, ix: usize, noun: usize) -> bool {
        match self.low(ix) {
            "that" => ix > 0 && matches!(self.low(ix - 1), "verified" | "confirmed" | "checked" | "saw"),
            "check" => ix == noun + 1,
            _ => false,
        }
    }
}

fn ran(mut claim: Claim, verb: &str) -> Option<Claim> {
    let has = |list: &[&str]| claim.words.iter().any(|word| list.contains(&word.as_str()));
    let check = if has(&["migration", "migrations"]) {
        Some(Check::Migration)
    } else if verb == "applied" || verb == "apply" {
        return None;
    } else if has(&["test", "tests", "suite"]) {
        Some(Check::Tests)
    } else if has(&["typecheck", "type-check", "typechecker", "tsc"]) {
        Some(Check::Types)
    } else if has(&["lint", "linter", "clippy", "eslint"]) {
        Some(Check::Lint)
    } else if has(&["build"]) {
        Some(Check::Build)
    } else {
        None
    };
    claim.names.retain(|name| name.kind == NameKind::Command);
    claim.kind = Kind::Ran(check);
    (check.is_some() || !claim.names.is_empty()).then_some(claim)
}
