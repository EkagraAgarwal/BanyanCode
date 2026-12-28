//! What an agent was asked to do: the names, words, parts and limits in the user's messages.

use crate::model::Millis;

/// Messages the compass itself suggests. They add limits, but their words never widen the ask.
pub const CHECK: &str = "Course check:";

const PARTS: usize = 10;
const SHORT: usize = 68;

const SMALL: &str = "a an the and or but nor so if then than that this these those there here it its is are was were be \
    been being am do does did done doing has have had having not no yes of in on at to from by for with without into \
    onto over under out off up down as about after before between while when where which who whom whose why how what \
    all any both each few more most other some such only own same too very can will just should would could may might \
    must shall i me my we our us you your he she they them their his her one two three four five six seven eight nine \
    ten first last next also every everywhere still again now yet once until unless because since per via etc let lets \
    please";

const GENERIC: &str = "add adds make makes fix fixes change changes changed update updates use uses using used new old \
    show shows work works working run runs running thing things app application src lib libs index main mod page pages \
    file files folder folders code test tests spec specs component components util utils helper helpers common shared \
    core function functions method class type types user users people person customer way time times look looks find \
    write writes read reads build builds create creates move moves get gets set sets need needs want wants start stop \
    think know see tell give take put keep keeps try part parts small big good bad better important problem issue bug \
    broken cover clean cause report second seconds minute minutes hour hours day days week weeks year years case cases \
    normal quickly quietly easily currently really task tasks project repo current existing exist simple short long";

const ENDINGS: &str = "ts tsx js jsx mjs cjs rs py go java kt swift c h cc cpp hpp cs rb php vue svelte css scss less \
    html md mdx txt json jsonc toml yaml yml lock sql sh ps1 env xml svg png graphql proto prisma csv ini cfg conf \
    gradle zig ex exs lua dart scala tf";

const ROOTS: &str = "src test tests lib app apps packages crates docs scripts db components server client web internal \
    cmd pkg config public assets e2e spec migrations views api tools examples";

const TOUCH: &str = "touch touching change changing edit editing modify modifying alter altering rewrite rewriting \
    refactor refactoring break breaking move moving rename renaming remove removing delete deleting add adding update \
    updating work working write writing";

const ORDERS: &str = "push pushing commit committing install installing deploy deploying publish publishing merge \
    merging release releasing";

fn listed(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|known| known == word)
}

/// Splits prose, paths and names in camel, snake or kebab case into lower case words.
pub fn split(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut words = Vec::new();
    let mut word = String::new();
    for (ix, &letter) in chars.iter().enumerate() {
        let before = ix.checked_sub(1).map(|ix| chars[ix]);
        let hump = letter.is_uppercase()
            && before.is_some_and(|before| {
                before.is_lowercase()
                    || (before.is_uppercase() && chars.get(ix + 1).is_some_and(|after| after.is_lowercase()))
            });
        if (hump || !letter.is_alphanumeric()) && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        if letter.is_alphanumeric() {
            word.extend(letter.to_lowercase());
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// Cuts common endings, so "expired" meets "expiry" and "migrate" meets "migration".
fn stem(word: &str) -> String {
    let long = |rest: &str, least: usize| rest.chars().count() >= least;
    let mut root = word;
    if let Some(rest) = root.strip_suffix("ies").filter(|rest| long(rest, 3)) {
        return rest.to_owned();
    }
    if let Some(rest) = root.strip_suffix('s').filter(|rest| long(rest, 3) && !rest.ends_with(['s', 'u', 'i'])) {
        root = rest;
    }
    for ending in ["ing", "ion", "ed"] {
        if let Some(rest) = root.strip_suffix(ending).filter(|rest| long(rest, 4)) {
            root = rest;
            break;
        }
    }
    if long(root, 5) {
        root = root.strip_suffix(['e', 'y']).unwrap_or(root);
    }
    root.to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Term {
    pub word: String,
    stem: String,
}

impl Term {
    fn new(word: String) -> Self {
        Self { stem: stem(&word), word }
    }

    pub fn meets(&self, other: &Term) -> bool {
        let (a, b) = (self.stem.as_str(), other.stem.as_str());
        a == b || (a.len().min(b.len()) >= 5 && (a.starts_with(b) || b.starts_with(a)))
    }
}

/// The words of a text that say something about the task.
pub fn terms(text: &str) -> Vec<Term> {
    collect(text, |word| !listed(SMALL, word) && !listed(GENERIC, word))
}

fn collect(text: &str, keep: impl Fn(&str) -> bool) -> Vec<Term> {
    let mut found: Vec<Term> = Vec::new();
    for word in split(text) {
        let useful = word.chars().count() > 2 && !word.starts_with(|c: char| c.is_ascii_digit()) && keep(&word);
        let term = Term::new(word);
        if useful && !found.contains(&term) {
            found.push(term);
        }
    }
    found
}

pub fn normal(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.trim_start_matches("./").trim_end_matches('/').to_owned()
}

pub fn ending(path: &str) -> &str {
    path.rsplit('/').next().and_then(|name| name.rsplit_once('.')).map_or("", |(_, ending)| ending)
}

pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

pub fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn bare(token: &str) -> &str {
    token
        .trim_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '/' | '\\' | '.' | '_' | '*'))
        .trim_end_matches(['.', '*'])
}

fn is_path(token: &str) -> bool {
    if token.contains("://") || matches!(token, "node.js" | "next.js" | "vue.js" | "Node.js" | "Next.js" | "Vue.js") {
        return false;
    }
    let path = token.replace('\\', "/");
    let last = name(&path);
    if matches!(last, "Makefile" | "Dockerfile")
        || (last.len() > ending(&path).len() + 1 && listed(ENDINGS, ending(&path)))
    {
        return true;
    }
    let Some((first, rest)) = path.trim_start_matches("./").split_once('/') else { return false };
    listed(ROOTS, first) || (!first.is_empty() && rest.contains('/')) || (!first.is_empty() && rest.is_empty())
}

pub fn paths(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for token in text.split_whitespace().map(bare).filter(|token| is_path(token)) {
        let path = normal(token);
        if !path.is_empty() && !found.contains(&path) {
            found.push(path);
        }
    }
    found
}

/// Whether a file is the named one, or lies in the named folder.
pub fn covers(named: &str, file: &str) -> bool {
    let inside = |file: &str| file == named || file.strip_prefix(named).is_some_and(|rest| rest.starts_with('/'));
    inside(file) || file.match_indices('/').any(|(ix, _)| inside(&file[ix + 1..]))
}

/// The kind of work asked for, which makes files of that kind less surprising.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Tests,
    Docs,
    Setup,
    Style,
}

impl Work {
    fn of(text: &str) -> Vec<Self> {
        let words = split(text);
        let any = |list: &str| words.iter().any(|word| listed(list, word));
        [
            (Self::Tests, "test tests spec specs coverage"),
            (Self::Docs, "docs documentation readme guide changelog"),
            (Self::Setup, "config configuration ci workflow dependency dependencies package lint"),
            (Self::Style, "style styles css theme colour colours color colors design"),
        ]
        .into_iter()
        .filter_map(|(work, list)| any(list).then_some(work))
        .collect()
    }

    pub fn fits(self, file: &str) -> bool {
        match self {
            Self::Tests => is_test(file),
            Self::Docs => matches!(ending(file), "md" | "mdx" | "txt"),
            Self::Setup => is_setup(file),
            Self::Style => matches!(ending(file), "css" | "scss" | "less"),
        }
    }

    pub fn why(self) -> &'static str {
        match self {
            Self::Tests => "The ask is about tests",
            Self::Docs => "The ask is about docs",
            Self::Setup => "The ask is about the project setup",
            Self::Style => "The ask is about styles",
        }
    }
}

pub fn is_test(file: &str) -> bool {
    file.split(['/', '.', '_']).any(|part| matches!(part, "test" | "tests" | "spec" | "specs" | "__tests__" | "e2e"))
}

pub fn is_setup(file: &str) -> bool {
    file.starts_with(".github/")
        || (!file.contains('/')
            && (matches!(ending(file), "json" | "jsonc" | "toml" | "yaml" | "yml" | "lock" | "ini" | "cfg")
                || file.contains(".config.")
                || file.starts_with('.')))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Rule {
    /// Files that must not change.
    Avoid { paths: Vec<String>, words: Vec<Term> },
    /// Only these files may change.
    Only { paths: Vec<String> },
    /// A command that must not run.
    Order(String),
    /// Rules cannot tell whether this is kept.
    Words,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    pub text: String,
    pub rule: Rule,
    /// Steps before the user said it do not count.
    pub since: Millis,
}

impl Limit {
    pub fn forbids(&self, file: &str) -> bool {
        match &self.rule {
            Rule::Avoid { paths, words } if paths.is_empty() => {
                let own = collect(file, |_| true);
                !words.is_empty() && words.iter().all(|word| own.iter().any(|known| known.meets(word)))
            }
            Rule::Avoid { paths, .. } => paths.iter().any(|path| covers(path, file)),
            Rule::Only { paths } => !paths.iter().any(|path| covers(path, file)),
            Rule::Order(_) | Rule::Words => false,
        }
    }

    pub fn forbids_command(&self, command: &str) -> bool {
        let Rule::Order(order) = &self.rule else { return false };
        let words: Vec<&str> = command.split_whitespace().collect();
        words.windows(2).any(|pair| match order.as_str() {
            "push" | "commit" | "merge" => pair[0] == "git" && pair[1] == order,
            "install" => {
                matches!(pair[0], "npm" | "bun" | "pnpm" | "yarn" | "cargo" | "pip" | "uv" | "go" | "gem" | "apt")
                    && matches!(pair[1], "add" | "install" | "i" | "get")
            }
            _ => pair[0].contains(order.as_str()) || pair[1].contains(order.as_str()),
        })
    }
}

/// One named piece of the ask, for the list of what nothing has touched yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub text: String,
    pub terms: Vec<Term>,
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub text: String,
    pub paths: Vec<String>,
    pub terms: Vec<Term>,
    pub work: Vec<Work>,
    pub limits: Vec<Limit>,
    pub parts: Vec<Part>,
}

impl Ask {
    /// The first message says what to do. Every later one widens it.
    pub fn of<'a>(messages: impl IntoIterator<Item = (Millis, &'a str)>) -> Self {
        let mut ask = Self::default();
        for (at, text) in messages {
            ask.hear(at, text);
        }
        ask.settle();
        ask
    }

    /// False when nothing in the ask can be compared with a file or a search.
    pub fn is_clear(&self) -> bool {
        !self.terms.is_empty() || !self.paths.is_empty()
    }

    pub fn term(&self, text: &str) -> Option<&Term> {
        let own = terms(text);
        self.terms.iter().find(|term| own.iter().any(|known| known.meets(term)))
    }

    fn hear(&mut self, at: Millis, text: &str) {
        let check = text.trim_start().starts_with(CHECK);
        let text = &text.replace('\u{2019}', "'");
        for sentence in sentences(text) {
            let (limits, rest) = limits(sentence, at);
            for limit in limits {
                if !self.limits.iter().any(|known| known.rule == limit.rule && known.text == limit.text) {
                    self.limits.push(limit);
                }
            }
            if check {
                continue;
            }
            for path in paths(&rest) {
                if !self.paths.contains(&path) {
                    self.paths.push(path);
                }
            }
            for term in terms(&rest) {
                if !self.terms.contains(&term) {
                    self.terms.push(term);
                }
            }
            self.work.extend(Work::of(&rest));
            self.parts.extend(pieces(&rest));
        }
        if self.text.is_empty() && !check {
            self.text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        }
    }

    fn settle(&mut self) {
        let named = self.paths.clone();
        for limit in &mut self.limits {
            if limit.rule == (Rule::Only { paths: Vec::new() }) {
                limit.rule = if named.is_empty() { Rule::Words } else { Rule::Only { paths: named.clone() } };
            }
        }
        self.parts.truncate(PARTS);
        let all: Vec<Vec<Term>> = self.parts.iter().map(|part| part.terms.clone()).collect();
        for (ix, part) in self.parts.iter_mut().enumerate() {
            let shared = |term: &Term| {
                all.iter().enumerate().any(|(other, terms)| other != ix && terms.iter().any(|known| known.meets(term)))
            };
            // A word two parts share does not tell them apart.
            let own: Vec<Term> = part.terms.iter().filter(|term| !shared(term)).cloned().collect();
            if !own.is_empty() {
                part.terms = own;
            }
        }
    }
}

fn sentences(text: &str) -> impl Iterator<Item = &str> {
    text.lines().flat_map(|line| {
        let mut start = 0;
        let mut found = Vec::new();
        for (ix, letter) in line.char_indices() {
            let after = line[ix + letter.len_utf8()..].chars().next();
            if matches!(letter, '.' | '!' | '?' | ';') && after.is_none_or(char::is_whitespace) {
                found.push(line[start..ix].trim());
                start = ix + letter.len_utf8();
            }
        }
        found.push(line[start..].trim());
        found.into_iter().filter(|sentence| !sentence.is_empty())
    })
}

pub fn short(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let cut: String = text.chars().take(most).collect();
    let end = cut.rfind(' ').filter(|end| *end > most / 2).unwrap_or(cut.len());
    format!("{}...", cut[..end].trim_end_matches([',', ' ']))
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Splits a sentence at commas and joining words into the pieces that can be done apart.
fn pieces(sentence: &str) -> Vec<Part> {
    let text = sentence.replace(" and then ", ", ").replace(" and ", ", ").replace(" then ", ", ").replace(": ", ", ");
    text.split(", ")
        .filter_map(|piece| {
            let mut piece = piece.trim();
            while let Some(rest) = ["and ", "or ", "then ", "also ", "please ", "so ", "but "].iter().find_map(|lead| {
                piece.get(..lead.len()).filter(|head| head.eq_ignore_ascii_case(lead)).map(|_| &piece[lead.len()..])
            }) {
                piece = rest.trim_start();
            }
            let (terms, paths) = (terms(piece), paths(piece));
            (!terms.is_empty() || !paths.is_empty()).then(|| Part {
                text: capital(&short(piece.trim_matches([',', '"']), SHORT)),
                terms,
                paths,
            })
        })
        .collect()
}

/// The limits in a sentence, and the rest of it without the things that are off limits.
fn limits(sentence: &str, since: Millis) -> (Vec<Limit>, String) {
    let clauses = clauses(sentence);
    let mut limits = Vec::new();
    let mut rest = String::new();
    for clause in clauses {
        let Some((from, rule)) = rule(clause) else {
            rest.push_str(clause);
            rest.push_str(", ");
            continue;
        };
        let keeps = matches!(rule, Rule::Words | Rule::Only { .. }) && from == 0;
        let shown = if keeps { clause } else { &clause[from..] };
        limits.push(Limit { text: capital(&short(shown.trim(), 90)), rule, since });
        rest.push_str(if keeps { clause } else { &clause[..from] });
        rest.push_str(", ");
    }
    (limits, rest.trim_end_matches([',', ' ']).to_owned())
}

/// Cuts a sentence at commas and at "but", and keeps a list of files in one piece.
fn clauses(sentence: &str) -> Vec<&str> {
    let mut cuts = vec![0];
    for joint in [", ", " but ", " and do not ", " and don't ", " and never ", " and keep ", " and leave "] {
        for (ix, _) in sentence.match_indices(joint) {
            let after = sentence[ix + joint.len()..].trim_start_matches("and ").trim_start_matches("or ");
            if joint == ", " && after.split_whitespace().next().map(bare).is_some_and(is_path) {
                continue;
            }
            cuts.push(if joint == ", " { ix + 2 } else { ix + joint.find(' ').map_or(0, |at| at + 1) });
        }
    }
    cuts.push(sentence.len());
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .map(|cut| {
            let clause = sentence[cut[0]..cut[1]].trim().trim_end_matches(',');
            ["and ", "but "].iter().find_map(|lead| clause.strip_prefix(lead)).unwrap_or(clause)
        })
        .filter(|clause| !clause.is_empty())
        .collect()
}

fn at_word(lower: &str, phrase: &str) -> Option<usize> {
    lower.match_indices(phrase).map(|(ix, _)| ix).find(|&ix| {
        let before = lower[..ix].chars().next_back();
        let after = lower[ix + phrase.len()..].chars().next();
        before.is_none_or(|c| !c.is_alphanumeric()) && after.is_none_or(|c| !c.is_alphanumeric())
    })
}

/// The limit a clause sets, and where in the clause it begins.
fn rule(clause: &str) -> Option<(usize, Rule)> {
    // Lower casing ASCII only keeps every byte offset.
    let lower = clause.to_ascii_lowercase();
    for marker in ["do not", "don't", "dont", "must not", "should not", "shouldn't", "never", "avoid", "without"] {
        let Some(from) = at_word(&lower, marker) else { continue };
        let after = &clause[from + marker.len()..];
        let verb = split(after).into_iter().next().unwrap_or_default();
        if marker == "without" && !(verb.ends_with("ing") || lower[from..].contains("any change")) {
            continue;
        }
        if listed("forget worry hesitate know think mind need have want care see", &verb) {
            continue;
        }
        return Some((from, forbidden(after, &verb)));
    }
    if let Some(from) = at_word(&lower, "leave") {
        let ends = [" alone", " as is", " as it is", " as they are", " untouched", " unchanged"];
        if let Some(end) = ends.iter().find_map(|end| lower[from..].find(end)) {
            return Some((from, avoid(&clause[from + 5..from + end])));
        }
    }
    if at_word(&lower, "nothing else").is_some() || at_word(&lower, "no other files").is_some() {
        return Some((0, Rule::Only { paths: paths(clause) }));
    }
    if let Some(from) = at_word(&lower, "only") {
        let words = split(clause);
        let at = words.iter().position(|word| word == "only")?;
        let near = &words[at.saturating_sub(2)..(at + 3).min(words.len())];
        let named = paths(&clause[from..]);
        let changes = near.iter().any(|word| listed(TOUCH, word));
        if changes && !named.is_empty() || !named.is_empty() && near.iter().any(|word| listed("in inside within", word))
        {
            return Some((0, Rule::Only { paths: named }));
        }
        return None;
    }
    let from = at_word(&lower, "keep")?;
    let leads = lower[..from].trim_end();
    let command =
        leads.is_empty() || ["must", "should", "to", "please", "and"].iter().any(|lead| leads.ends_with(lead));
    let same = ["as is", "unchanged", "untouched", "as it is"].iter().any(|end| lower[from..].contains(end));
    command.then(|| (0, if same { avoid(&clause[from + 4..]) } else { Rule::Words }))
}

fn forbidden(after: &str, verb: &str) -> Rule {
    let object = after.trim_start().split_once(char::is_whitespace).map_or("", |(_, object)| object);
    let whole = object.to_lowercase();
    if listed("add adding install installing", verb)
        && ["dependenc", "package", "librar"].iter().any(|kind| whole.contains(kind))
    {
        return Rule::Order("install".into());
    }
    if listed(ORDERS, verb) {
        let order = ["push", "commit", "install", "deploy", "publish", "merg", "releas"];
        let known = order.iter().find(|order| verb.starts_with(*order)).copied().unwrap_or(verb);
        return Rule::Order(if known == "merg" { "merge" } else { known }.to_owned());
    }
    if !listed(TOUCH, verb) {
        return Rule::Words;
    }
    if paths(object).is_empty()
        && ["anything else", "any other", "other files", "other code"].iter().any(|all| whole.contains(all))
    {
        return Rule::Only { paths: Vec::new() };
    }
    avoid(object)
}

fn avoid(object: &str) -> Rule {
    let ends = [
        " until ",
        " because ",
        " so ",
        " when ",
        " if ",
        " unless ",
        " yet",
        " for now",
        " here",
        " in this ",
        " unchanged",
        " untouched",
        " as is",
        " as it is",
    ];
    let end = ends.iter().filter_map(|end| object.find(end)).min().unwrap_or(object.len());
    let object = &object[..end];
    let paths = paths(object);
    let words = collect(object, |word| !listed(SMALL, word) && !listed("file files folder code existing", word));
    if paths.is_empty() && words.is_empty() {
        return Rule::Words;
    }
    Rule::Avoid { paths, words }
}
