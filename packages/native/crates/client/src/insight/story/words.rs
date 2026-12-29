//! Small pieces of English for the story.

use std::ops::Range;

/// One paragraph with the parts that are set differently.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub text: String,
    pub marks: Vec<(Range<usize>, Mark)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// A command, path or name from the code.
    Code,
    /// Words somebody else wrote.
    Quote,
}

impl Line {
    pub fn new(text: impl AsRef<str>) -> Self {
        Self::default().say(text)
    }

    /// Adds text. Parts between backticks become code.
    pub fn say(mut self, text: impl AsRef<str>) -> Self {
        for (ix, piece) in text.as_ref().split('`').enumerate() {
            if ix % 2 == 1 {
                self = self.code(piece);
                continue;
            }
            self.text.push_str(piece);
        }
        self
    }

    pub fn code(self, text: &str) -> Self {
        self.marked(text, Mark::Code)
    }

    pub fn quote(self, text: &str) -> Self {
        self.marked(&format!("\u{201c}{}\u{201d}", text.trim().replace(['\u{201c}', '\u{201d}'], "\"")), Mark::Quote)
    }

    fn marked(mut self, text: &str, mark: Mark) -> Self {
        let from = self.text.len();
        self.text.push_str(text);
        self.marks.push((from..self.text.len(), mark));
        self
    }

    /// Joins another line behind this one with a space between them.
    pub fn join(mut self, next: Line) -> Self {
        if next.text.is_empty() {
            return self;
        }
        if !self.text.is_empty() {
            self.text.push(' ');
        }
        let by = self.text.len();
        self.text.push_str(&next.text);
        self.marks.extend(next.marks.into_iter().map(|(range, mark)| (range.start + by..range.end + by, mark)));
        self
    }
}

pub fn number(count: usize) -> String {
    const WORDS: [&str; 13] =
        ["no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
    WORDS.get(count).map_or_else(|| count.to_string(), |word| (*word).to_owned())
}

pub fn times(count: usize) -> String {
    match count {
        1 => "once".into(),
        2 => "twice".into(),
        count => format!("{} times", number(count)),
    }
}

/// "one file", "three files".
pub fn many(count: usize, one: &str) -> String {
    format!("{} {}", number(count), plural(count, one))
}

pub fn plural(count: usize, one: &str) -> String {
    if count == 1 {
        return one.to_owned();
    }
    for (end, more) in [("ch", "ches"), ("sh", "shes"), ("s", "ses"), ("y", "ies")] {
        if let Some(stem) = one.strip_suffix(end) {
            return format!("{stem}{more}");
        }
    }
    format!("{one}s")
}

pub fn list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [start @ .., last] => format!("{} and {last}", start.join(", ")),
    }
}

pub fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().collect::<String>() + chars.as_str())
}

pub fn article(noun: &str) -> &'static str {
    if noun.starts_with(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O', 'U']) { "an" } else { "a" }
}

/// "28 seconds", "3 minutes", "2 hours".
pub fn span(ms: f64) -> String {
    let count = |per: f64, one: &str| {
        let count = (ms / per).round().max(1.0) as usize;
        if count == 1 { format!("{} {one}", article_for_unit(one)) } else { format!("{} {one}s", number(count)) }
    };
    match ms / 1000.0 {
        s if s < 1.5 => "a second".into(),
        s if s < 55.0 => count(1_000.0, "second"),
        s if s < 90.0 * 60.0 => count(60_000.0, "minute"),
        s if s < 48.0 * 3600.0 => count(3_600_000.0, "hour"),
        _ => count(86_400_000.0, "day"),
    }
}

fn article_for_unit(unit: &str) -> &'static str {
    if unit == "hour" { "an" } else { "a" }
}

pub fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    let end = cut.rfind(char::is_whitespace).filter(|end| *end > cut.len() / 2).unwrap_or(cut.len());
    format!("{}\u{2026}", cut[..end].trim_end_matches([',', ';', ':', ' ', '.']))
}

/// The prose of a Markdown text: no headings, lists, tables or code blocks.
pub fn paragraphs(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let (mut fenced, mut joined) = (false, false);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            (fenced, joined) = (!fenced, false);
            continue;
        }
        let numbered = line.split_once(['.', ')']).is_some_and(|(start, rest)| {
            !start.is_empty() && start.chars().all(|c| c.is_ascii_digit()) && rest.starts_with(' ')
        });
        let other = line.is_empty() || numbered || line.starts_with(['#', '|', '>', '-', '*', '<', '+']);
        // Bold words may open a sentence, a bullet has a space behind its star.
        let other = other && !(line.starts_with("**") && line.trim_end_matches('*').len() == line.len());
        if fenced || other {
            joined = false;
            continue;
        }
        match found.last_mut().filter(|_| joined) {
            Some(last) => {
                last.push(' ');
                last.push_str(line);
            }
            None => found.push(line.to_owned()),
        }
        joined = true;
    }
    found.into_iter().map(|text| text.replace("**", "")).collect()
}

pub fn sentences(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let (mut start, mut code) = (0, false);
    let mut chars = text.char_indices().peekable();
    while let Some((ix, c)) = chars.next() {
        if c == '`' {
            code = !code;
        }
        if code || !matches!(c, '.' | '?' | '!') {
            continue;
        }
        let ends = chars.peek().is_none_or(|(_, next)| next.is_whitespace());
        let word = text[start..ix].rsplit(char::is_whitespace).next().unwrap_or_default();
        let short = matches!(word, "e.g" | "i.e" | "etc" | "vs" | "cf" | "approx" | "No");
        if ends && !short {
            found.push(text[start..=ix].trim());
            start = ix + 1;
        }
    }
    found.push(text[start..].trim());
    found.retain(|sentence| !sentence.is_empty());
    found
}

/// The opening of a text in the writer's own words: whole sentences, up to `max` characters.
pub fn opening(text: &str, max: usize) -> Option<String> {
    let paragraph =
        paragraphs(text).into_iter().find(|text| text.split_whitespace().count() >= 3 && !text.ends_with(':'))?;
    let mut out = String::new();
    for sentence in sentences(&paragraph) {
        if out.is_empty() {
            out = clip(sentence, max);
            continue;
        }
        if out.chars().count() + sentence.chars().count() + 1 > max {
            break;
        }
        out = format!("{out} {sentence}");
    }
    Some(out).filter(|out| !out.is_empty())
}
