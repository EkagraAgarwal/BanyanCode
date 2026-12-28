//! Takes an agent's markdown apart into sentences, and leaves out what cannot be a report: code,
//! quotes, plans and suggestions.

use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sentence {
    pub text: String,
    /// It stands under a heading such as "Changes", where "Add a route" means it was added.
    pub done: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Plain,
    Done,
    /// A plan, a list of next steps, a proposal. Nothing in it is a report.
    Ahead,
}

const AHEAD: &[&str] = &[
    "plan",
    "plans",
    "planned",
    "next",
    "todo",
    "to-do",
    "suggestion",
    "suggestions",
    "suggest",
    "suggested",
    "recommend",
    "recommended",
    "recommendation",
    "recommendations",
    "follow-up",
    "follow-ups",
    "followups",
    "followup",
    "remaining",
    "left",
    "proposal",
    "proposed",
    "propose",
    "needed",
    "needs",
    "could",
    "should",
    "would",
    "will",
    "i'll",
    "we'll",
    "can",
    "option",
    "options",
    "question",
    "questions",
    "idea",
    "ideas",
    "later",
    "how",
    "before",
    "want",
    "steps",
    "approach",
    "task",
    "tasks",
    "goal",
    "goals",
    "example",
    "examples",
    "if",
];

const DONE: &[&str] = &[
    "change",
    "changes",
    "changed",
    "done",
    "did",
    "summary",
    "added",
    "fixed",
    "removed",
    "updated",
    "result",
    "results",
    "implemented",
    "completed",
    "delivered",
    "verification",
    "validation",
];

fn section(title: &str) -> Section {
    let title = title.to_lowercase().replace('’', "'");
    let has = |list: &[&str]| {
        title.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '\'')).any(|word| list.contains(&word))
    };
    if title.trim_end().ends_with('?') || has(AHEAD) {
        return Section::Ahead;
    }
    if has(DONE) { Section::Done } else { Section::Plain }
}

#[derive(Default)]
struct Reader {
    out: Vec<Sentence>,
    block: String,
    /// Whether `block` came from a list item or a table row.
    item: bool,
    heading: Option<Section>,
    /// From a line such as "Next steps:", for the list under it.
    lead: Option<Section>,
    checked: bool,
    header: Option<Vec<String>>,
}

impl Reader {
    fn flush(&mut self) {
        let block = std::mem::take(&mut self.block);
        let text = plain(block.trim());
        let checked = std::mem::take(&mut self.checked);
        let item = std::mem::take(&mut self.item);
        if text.is_empty() {
            return;
        }
        if !item {
            self.lead = None;
        }
        let here =
            if checked { Section::Done } else { self.lead.filter(|_| item).or(self.heading).unwrap_or(Section::Plain) };
        if !item && text.ends_with(':') {
            self.lead = Some(match section(&text) {
                Section::Plain => here,
                known => known,
            });
        }
        if here == Section::Ahead {
            return;
        }
        let done = here == Section::Done;
        self.out.extend(split(&text).into_iter().map(|text| Sentence { text, done }));
    }

    fn row(&mut self, line: &str) {
        let cells: Vec<String> = line.trim().trim_matches('|').split('|').map(|cell| cell.trim().to_owned()).collect();
        if cells.iter().all(|cell| !cell.is_empty() && cell.chars().all(|c| matches!(c, '-' | ':' | ' '))) {
            return;
        }
        let Some(header) = &self.header else {
            self.header = Some(cells);
            return;
        };
        // Only a table that says what changed may report in its rows without a verb.
        let tells = section(&header.join(" ")) == Section::Done;
        let (first, rest) = cells.split_first().map_or(("", &cells[..]), |(first, rest)| (first.as_str(), rest));
        let rest: Vec<&str> = rest.iter().map(String::as_str).filter(|cell| !cell.is_empty()).collect();
        self.block = if rest.is_empty() { first.to_owned() } else { format!("{first}: {}", rest.join(", ")) };
        self.item = true;
        self.checked = tells && self.lead.or(self.heading) != Some(Section::Ahead);
        self.flush();
    }
}

/// The sentences that may report something, in order.
pub fn sentences(markdown: &str) -> Vec<Sentence> {
    let mut reader = Reader::default();
    let mut fence: Option<&str> = None;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if let Some(mark) = fence {
            if trimmed.starts_with(mark) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with('|') {
            reader.flush();
            reader.row(trimmed);
            continue;
        }
        reader.header = None;
        if let Some(mark) = ["```", "~~~"].into_iter().find(|mark| trimmed.starts_with(mark)) {
            reader.flush();
            fence = Some(mark);
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('>') || trimmed.chars().all(|c| matches!(c, '-' | '*' | '_')) {
            reader.flush();
            continue;
        }
        if trimmed.starts_with('#') {
            reader.flush();
            reader.lead = None;
            reader.heading = Some(section(trimmed));
            continue;
        }
        let bold = trimmed.trim_end_matches(':').strip_prefix("**").and_then(|rest| rest.strip_suffix("**"));
        if let Some(title) = bold.filter(|title| !title.contains("**") && title.split_whitespace().count() <= 6) {
            reader.flush();
            reader.lead = None;
            reader.heading = Some(section(title));
            continue;
        }
        if let Some(rest) = bullet(trimmed) {
            reader.flush();
            if rest.starts_with("[ ]") {
                continue;
            }
            let ticked = rest.strip_prefix("[x]").or_else(|| rest.strip_prefix("[X]"));
            reader.checked = ticked.is_some();
            reader.block = ticked.unwrap_or(rest).to_owned();
            reader.item = true;
            continue;
        }
        if reader.item && !line.starts_with([' ', '\t']) {
            reader.flush();
        }
        if !reader.block.is_empty() {
            reader.block.push(' ');
        }
        reader.block.push_str(trimmed);
    }
    reader.flush();
    reader.out
}

fn bullet(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix(['-', '*', '+']).and_then(|rest| rest.strip_prefix(' ')) {
        return Some(rest.trim_start());
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let rest = line.get(digits..).filter(|_| (1..=3).contains(&digits))?;
    rest.strip_prefix(['.', ')']).and_then(|rest| rest.strip_prefix(' ')).map(str::trim_start)
}

/// Takes out bold marks and link targets, but leaves code spans as they are.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut code = false;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        code ^= c == '`';
        if !code {
            if let Some(after) = rest.strip_prefix("**").or_else(|| rest.strip_prefix("__")) {
                rest = after;
                continue;
            }
            if let Some((label, after)) = rest.strip_prefix('[').and_then(link) {
                out.push_str(label);
                rest = after;
                continue;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn link(rest: &str) -> Option<(&str, &str)> {
    let (label, after) = rest.split_once("](")?;
    let (_, after) = after.split_once(')')?;
    (!label.contains('[')).then_some((label, after))
}

fn split(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut code = false;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        code ^= c == '`';
        if code || !matches!(c, '.' | '!' | '?') {
            continue;
        }
        let gap = chars.peek().is_none_or(|(_, next)| next.is_whitespace());
        let word = text[start..at].rsplit([' ', '(']).next().unwrap_or_default().to_lowercase();
        if !gap || matches!(word.as_str(), "e.g" | "i.e" | "etc" | "vs" | "approx") {
            continue;
        }
        let end = at + c.len_utf8();
        out.push(text[start..end].trim().to_owned());
        start = end;
    }
    out.push(text[start..].trim().to_owned());
    out.retain(|sentence| sentence.chars().any(char::is_alphanumeric));
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Word,
    Code,
    /// Words someone else said, in quotation marks.
    Quote,
    Break,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub mark: Mark,
    /// As written, without the backticks.
    pub raw: String,
    /// Lower case, with straight apostrophes. Empty for code and quotes, so no word rule sees them.
    pub low: String,
    pub span: Range<usize>,
}

impl Token {
    fn new(mark: Mark, raw: &str, span: Range<usize>) -> Self {
        let low = match mark {
            Mark::Word | Mark::Break => raw.to_lowercase().replace('’', "'"),
            _ => String::new(),
        };
        Self { mark, raw: raw.to_owned(), low, span }
    }
}

pub fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(c) = text.get(at..).and_then(|rest| rest.chars().next()) {
        let next = at + c.len_utf8();
        if c.is_whitespace() {
            at = next;
            continue;
        }
        let close = match c {
            '`' => Some(('`', Mark::Code)),
            '"' => Some(('"', Mark::Quote)),
            '“' => Some(('”', Mark::Quote)),
            _ => None,
        };
        if let Some((close, mark)) = close
            && let Some(len) = text[next..].find(close)
        {
            let end = next + len;
            out.push(Token::new(mark, text[next..end].trim(), at..end + close.len_utf8()));
            at = end + close.len_utf8();
            continue;
        }
        let len = text[at..].find(|c: char| !wordy(c)).unwrap_or(text.len() - at);
        let word = text[at..at + len].trim_end_matches(['.', '\'']);
        if word.chars().any(char::is_alphanumeric) {
            let mut end = at + word.len();
            if text[end..].starts_with("()") {
                end += 2;
            }
            out.push(Token::new(Mark::Word, &text[at..end], at..end));
            at = end;
            continue;
        }
        let end = if len == 0 { next } else { at + len };
        if len == 0 || text[at..end].contains(['-', '→']) {
            out.push(Token::new(Mark::Break, &text[at..end], at..end));
        }
        at = end;
    }
    out
}

fn wordy(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '\\' | '\'' | '’' | '@' | '$' | '#' | '+' | '%')
}
