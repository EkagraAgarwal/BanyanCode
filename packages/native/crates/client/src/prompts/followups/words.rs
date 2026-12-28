//! Picking sentences and lines out of what was said and printed.

/// Terminal colours would only confuse the prompt.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.extend((c != '\r').then_some(c));
            continue;
        }
        if chars.next_if_eq(&'[').is_some() {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        }
    }
    out
}

/// The lines of an output that say what went wrong, or its end when none does.
pub fn telling(output: &str, command: &str) -> Vec<String> {
    const SIGNS: &[&str] = &[
        "error",
        "fail",
        "panic",
        "exception",
        "expected",
        "received",
        "assert",
        "cannot",
        "can't",
        "could not",
        "not found",
        "undefined",
        "denied",
        "refused",
        "timed out",
        "exceeded",
        "\u{2717}",
        "\u{2718}",
    ];
    const FINE: &[&str] = &["0 fail", "0 error", "no error", "0 warnings and 0 errors"];
    const MOST: usize = 8;
    let output = plain(output);
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty() && line.trim_start_matches(['$', '>', ' ']) != command)
        .collect();
    let mut told: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| {
            let low = line.to_lowercase();
            SIGNS.iter().any(|sign| low.contains(sign)) && !FINE.iter().any(|fine| low.trim().starts_with(fine))
        })
        .take(MOST)
        .collect();
    if told.is_empty() {
        told = lines[lines.len().saturating_sub(5)..].to_vec();
    }
    told.into_iter().map(|line| short(line, 240)).collect()
}

/// The first so many characters, cut at a space where there is one.
pub fn short(text: &str, most: usize) -> String {
    let text = text.trim();
    let Some((end, _)) = text.char_indices().nth(most) else { return text.to_owned() };
    let cut = &text[..end];
    let cut = cut.rfind(' ').filter(|at| *at > end / 2).map_or(cut, |at| &cut[..at]);
    format!("{}...", cut.trim_end())
}

pub fn one_line(text: &str, most: usize) -> String {
    short(&text.split_whitespace().collect::<Vec<_>>().join(" "), most)
}

pub fn quoted(text: &str) -> String {
    text.lines().map(|line| format!("> {line}").trim_end().to_owned()).collect::<Vec<_>>().join("\n")
}

/// "a, b and 4 more".
pub fn and(items: &[&str], most: usize) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        _ if items.len() > most => format!("{} and {} more", items[..most].join(", "), items.len() - most),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The sentences of a message without its code and its marks, paragraph by paragraph.
fn sentences(text: &str) -> Vec<Vec<String>> {
    let mut paragraphs = vec![Vec::new()];
    let mut code = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            code = !code;
            continue;
        }
        if code {
            continue;
        }
        if line.is_empty() {
            paragraphs.push(Vec::new());
            continue;
        }
        let line = line.trim_start_matches(['#', '>', '-', '*', '+', ' ']).replace("**", "").replace("__", "");
        let mut from = 0;
        let mut found = Vec::new();
        for (at, c) in line.char_indices() {
            let next = at + c.len_utf8();
            if matches!(c, '.' | '?' | '!') && line[next..].starts_with(' ') || next == line.len() {
                found.extend(Some(line[from..next].trim()).filter(|text| !text.is_empty()).map(str::to_owned));
                from = next;
            }
        }
        if let Some(last) = paragraphs.last_mut() {
            last.extend(found);
        }
    }
    paragraphs.retain(|paragraph| !paragraph.is_empty());
    paragraphs
}

/// The questions the message ends with. One in the middle was answered on the way.
pub fn questions(said: &str) -> Vec<String> {
    const POLITE: &[&str] = &["anything else", "something else", "make sense", "sound good"];
    let paragraphs = sentences(said);
    let asks = |sentence: &String| {
        let low = sentence.to_lowercase();
        sentence.ends_with('?') && sentence.split(' ').count() > 2 && !POLITE.iter().any(|polite| low.contains(polite))
    };
    let Some(ix) = paragraphs.iter().rposition(|paragraph| paragraph.iter().any(asks)) else { return Vec::new() };
    let last = paragraphs[ix].iter().rposition(asks).unwrap_or_default();
    let mut after = paragraphs[ix][last + 1..].iter().chain(paragraphs[ix + 1..].iter().flatten());
    // A line such as "Tell me and I go on." may close it. Anything more means that it went on by itself.
    let closes = |sentence: &String| {
        let low = format!(" {} ", sentence.to_lowercase());
        [" me ", " i ", " i'll ", " you ", " your "].iter().any(|word| low.contains(word))
    };
    if after.next().is_some_and(|sentence| !closes(sentence)) || after.next().is_some() {
        return Vec::new();
    }
    paragraphs[ix].iter().filter(|sentence| asks(sentence)).take(4).map(|sentence| short(sentence, 300)).collect()
}

/// Sentences in which the agent says that something is not done.
pub fn left_open(said: &str) -> Vec<String> {
    const LEFT: &[&str] = &[
        "todo",
        "not implemented",
        "unimplemented",
        "i did not",
        "i didn't",
        "i have not",
        "i haven't",
        "you may want to",
        "you might want to",
        "you will need to",
        "you'll need to",
        "you still need",
        "still needs",
        "still need to",
        "still missing",
        "is missing",
        "left out",
        "left as",
        "out of scope",
        "not yet",
        "i could not",
        "i couldn't",
        "was not able to",
        "wasn't able to",
        "unable to",
        "remains to be",
        "suggestion to",
        "i would suggest",
        "i'd suggest",
        "follow-up",
        "skipped",
        "placeholder",
        "stubbed",
        "not covered",
        "untested",
        "not tested",
    ];
    // "I did not change the API" is a promise, not a gap.
    const KEPT: &[&str] = &[
        "not change",
        "n't change",
        "not touch",
        "n't touch",
        "not modify",
        "n't modify",
        "not alter",
        "not find any",
        "n't find any",
        "not see any",
        "n't see any",
        "not break",
        "n't break",
        "not need to",
        "n't need to",
        "not commit",
        "n't commit",
        "0 skipped",
        "no longer missing",
    ];
    let mut found: Vec<String> = Vec::new();
    for sentence in sentences(said).into_iter().flatten().filter(|sentence| !sentence.ends_with('?')) {
        let low = sentence.to_lowercase().replace('\u{2019}', "'");
        if LEFT.iter().any(|sign| low.contains(sign)) && !KEPT.iter().any(|kept| low.contains(kept)) {
            found.push(short(&sentence, 300));
        }
    }
    found.truncate(4);
    found
}
