//! Splits a draft into sentences and words, and tells the user's own words from pasted ones.

use std::ops::Range;

#[derive(Clone, Debug)]
pub struct Word {
    pub range: Range<usize>,
    /// Lower case, with a plain apostrophe.
    pub low: String,
    /// In quote marks or backticks, or shaped like a path or a name from code.
    pub code: bool,
    /// Between a comma, semicolon or colon and this word there is nothing else.
    pub after_break: bool,
}

#[derive(Clone, Debug)]
pub struct Sentence {
    pub range: Range<usize>,
    pub words: Range<usize>,
    pub question: bool,
    /// Ends in a colon, so what it speaks of follows.
    pub opens: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Reading {
    pub words: Vec<Word>,
    pub sentences: Vec<Sentence>,
    /// Fenced blocks, logs, code and quoted lines.
    pub pasted: Vec<Range<usize>>,
}

impl Reading {
    pub fn of(text: &str) -> Self {
        let mut reading = Self::default();
        let mut fence: Option<usize> = None;
        let mut before: Option<Range<usize>> = None;
        for range in lines(text) {
            let line = &text[range.clone()];
            let trimmed = line.trim();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                fence = match fence {
                    Some(start) => {
                        reading.pasted.push(start..range.end);
                        None
                    }
                    None => Some(range.start),
                };
                before = None;
                continue;
            }
            if fence.is_some() {
                continue;
            }
            if looks_pasted(line) {
                match reading.pasted.last_mut() {
                    Some(last) if text[last.end..range.start].trim().is_empty() => last.end = range.end,
                    _ => reading.pasted.push(range),
                }
                before = None;
                continue;
            }
            // A hard-wrapped paragraph goes on in the next line.
            let goes_on = before.as_ref().is_some_and(|before| {
                before.len() >= 40
                    && !text[before.clone()].trim_end().ends_with(['.', '!', '?', ':', ';'])
                    && trimmed.chars().next().is_some_and(char::is_lowercase)
            });
            reading.line(text, range.clone(), goes_on);
            before = (!trimmed.is_empty()).then_some(range);
        }
        if let Some(start) = fence {
            reading.pasted.push(start..text.len());
        }
        reading
    }

    pub fn of_sentence(&self, sentence: &Sentence) -> &[Word] {
        &self.words[sentence.words.clone()]
    }

    fn line(&mut self, text: &str, line: Range<usize>, goes_on: bool) {
        let start = line.start + bullet(&text[line.clone()]);
        let mut open = if goes_on { self.sentences.pop() } else { None };
        let mut quote: Option<char> = None;
        let mut after_break = false;
        for chunk in chunks(text, start..line.end) {
            let raw = &text[chunk.clone()];
            let first = self.words.len();
            let opened = quote.is_some();
            for c in raw.chars() {
                match quote {
                    Some(mark) if c == mark => quote = None,
                    None if c == '`' || c == '"' => quote = Some(c),
                    None if c == '“' => quote = Some('”'),
                    _ => {}
                }
            }
            let quoted = opened || raw.contains(['`', '"', '“', '”']);
            self.chunk(text, chunk.clone(), quoted, after_break);
            after_break = raw.trim_end_matches(['"', '\'', ')', '`']).ends_with([',', ';', ':']);
            let sentence = open.get_or_insert_with(|| Sentence {
                range: chunk.clone(),
                words: first..first,
                question: false,
                opens: false,
            });
            sentence.range.end = chunk.end;
            sentence.words.end = self.words.len();
            let bare = raw.trim_end_matches(['"', '\'', ')', '`', '*', '”']);
            sentence.opens = bare.ends_with(':');
            let low = bare.to_lowercase();
            let short = matches!(low.trim_start_matches('('), "e.g." | "i.e." | "vs." | "approx." | "incl.");
            if quote.is_none() && bare.ends_with(['.', '!', '?', ';']) && !short {
                sentence.question = bare.ends_with('?');
                self.sentences.extend(open.take());
                after_break = false;
            }
        }
        self.sentences.extend(open);
    }

    fn chunk(&mut self, text: &str, chunk: Range<usize>, quoted: bool, after_break: bool) {
        let raw = &text[chunk.clone()];
        let inner = trimmed(raw);
        let start = chunk.start + inner.start;
        let core = &raw[inner];
        if core.is_empty() {
            return;
        }
        let code = quoted || is_code(core);
        if code {
            self.words.push(Word { range: start..start + core.len(), low: core.to_lowercase(), code, after_break });
            return;
        }
        let mut from: Option<usize> = None;
        let mut after_break = after_break;
        for (ix, c) in core.char_indices().chain([(core.len(), ' ')]) {
            let inside = c.is_alphanumeric() || matches!(c, '\'' | '’' | '-' | '_' | '%');
            match from {
                None if inside => from = Some(ix),
                Some(at) if !inside => {
                    let low = core[at..ix].to_lowercase().replace('’', "'");
                    self.words.push(Word { range: start + at..start + ix, low, code: false, after_break });
                    after_break = matches!(c, ',' | ';' | ':');
                    from = None;
                }
                _ => {}
            }
        }
    }
}

/// Byte ranges of the lines, without their line ends.
pub fn lines(text: &str) -> impl Iterator<Item = Range<usize>> {
    let mut at = 0;
    text.split_inclusive('\n').map(move |line| {
        let start = at;
        at += line.len();
        start..start + line.trim_end_matches(['\n', '\r']).len()
    })
}

/// Byte ranges between the spaces.
pub fn chunks(text: &str, within: Range<usize>) -> impl Iterator<Item = Range<usize>> {
    let base = within.start;
    let part = &text[within];
    part.split_whitespace().map(move |chunk| {
        let start = base + (chunk.as_ptr() as usize - part.as_ptr() as usize);
        start..start + chunk.len()
    })
}

/// What is left of a chunk without the punctuation around it.
pub fn trimmed(raw: &str) -> Range<usize> {
    let edge = |c: char| {
        matches!(c, '`' | '"' | '\'' | '“' | '”' | '‘' | '’' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '*')
    };
    let end = raw.trim_end_matches(|c| edge(c) || matches!(c, '.' | ':' | '!' | '?')).len();
    let start = end - raw[..end].trim_start_matches(edge).len();
    start..end
}

/// How much of the line is a list mark such as "- " or "2. ".
pub fn bullet(line: &str) -> usize {
    let indent = line.len() - line.trim_start().len();
    let rest = &line[indent..];
    for mark in ["- [ ] ", "- [x] ", "- ", "* ", "• "] {
        if rest.starts_with(mark) {
            return indent + mark.len();
        }
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let marked = digits > 0 && digits < 3 && (rest[digits..].starts_with(". ") || rest[digits..].starts_with(") "));
    if marked { indent + digits + 2 } else { indent }
}

/// A path, a URL, or a name as code writes it.
pub fn is_code(core: &str) -> bool {
    if core.contains("://") || core.contains("::") || core.contains("()") || core.contains("->") {
        return true;
    }
    if core.contains(['/', '\\']) {
        // "hover/focus" and "and/or" are words.
        let words = core.split('/').all(|part| part.chars().all(char::is_alphabetic) && !part.is_empty());
        return !(words && core.matches('/').count() == 1);
    }
    if core.starts_with('@') || (core.contains('_') && core.len() > 2) {
        return true;
    }
    let mut chars = core.chars().peekable();
    let mut seen = ' ';
    while let Some(c) = chars.next() {
        let next = chars.peek().copied().unwrap_or(' ');
        if c == '.' && seen.is_alphabetic() && next.is_alphanumeric() {
            return true;
        }
        // camelCase: a small letter with a capital after it, and another small one after that.
        if c.is_lowercase() && next.is_uppercase() && !matches!(core, "GitHub" | "JavaScript" | "TypeScript") {
            return true;
        }
        seen = c;
    }
    false
}

fn looks_pasted(line: &str) -> bool {
    let rest = line.trim();
    if rest.is_empty() {
        return false;
    }
    if line.starts_with('\t') && bullet(line) == line.len() - line.trim_start().len() {
        return true;
    }
    if line.starts_with("    ") && bullet(line) == line.len() - line.trim_start().len() {
        return true;
    }
    let starts = [
        "> ",
        "$ ",
        "at ",
        "File \"",
        "Traceback (",
        "error[",
        "error: ",
        "Error: ",
        "warning: ",
        "thread '",
        "Caused by:",
        "diff --git",
        "@@ ",
        "+++ ",
        "--- a/",
        "npm ERR!",
        "fatal: ",
        "panic: ",
        "TypeError",
        "FAIL ",
    ];
    if starts.iter().any(|start| rest.starts_with(start)) {
        return !rest.starts_with("at ") || rest.contains('(') || rest.contains(':');
    }
    let stamped = rest.len() > 12
        && rest.as_bytes()[..4].iter().all(u8::is_ascii_digit)
        && rest.as_bytes()[4] == b'-'
        && rest.contains(':');
    stamped || (rest.ends_with([';', '{', '}']) && rest.contains(['(', '=', '{', '}']))
}
