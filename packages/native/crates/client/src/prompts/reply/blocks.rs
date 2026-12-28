//! A small Markdown reader. It knows only what tells one point from the next.

/// Nesting past this is noise, and reading it would cost more than it tells.
const DEEPEST: usize = 6;
/// How far a closing mark is looked for.
const REACH: usize = 400;

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(String),
    Paragraph(String),
    List(Vec<Item>),
    Table { header: Vec<String>, rows: Vec<Vec<String>> },
    Code { language: String, text: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Its number, in a numbered list.
    pub mark: Option<String>,
    pub text: String,
    pub children: Vec<Block>,
}

pub fn parse(markdown: &str) -> Vec<Block> {
    let lines: Vec<String> = markdown.lines().map(widened).collect();
    read(&lines.iter().map(String::as_str).collect::<Vec<_>>(), 0)
}

/// A tab at the start of a line counts as four spaces.
fn widened(line: &str) -> String {
    let body = line.trim_start_matches([' ', '\t']);
    let lead = &line[..line.len() - body.len()];
    format!("{}{}", lead.replace('\t', "    "), body.trim_end())
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// The fence that opens a code block: its character, its length and the language.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let line = line.trim_start();
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = line.chars().take_while(|&c| c == mark).count();
    let rest = line[length..].trim();
    (length >= 3 && !rest.contains('`')).then_some((mark, length, rest))
}

fn closes(line: &str, (mark, length, _): (char, usize, &str)) -> bool {
    let line = line.trim();
    line.len() >= length && line.chars().all(|c| c == mark)
}

fn heading(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let level = line.chars().take_while(|&c| c == '#').count();
    let rest = line.get(level..)?;
    (1..=6).contains(&level).then_some(())?;
    rest.starts_with(' ').then(|| rest.trim().trim_end_matches('#').trim_end())
}

fn is_rule(line: &str) -> bool {
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    let Some(first) = marks.next().filter(|c| matches!(c, '-' | '*' | '_')) else { return false };
    marks.clone().count() >= 2 && marks.all(|c| c == first)
}

struct Marker<'a> {
    number: Option<&'a str>,
    /// Where the item's own text starts on its line.
    content: usize,
}

fn marker(line: &str) -> Option<Marker<'_>> {
    let start = indent(line);
    let rest = &line[start..];
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (number, width) = if digits > 0 && digits <= 4 && rest[digits..].starts_with(['.', ')']) {
        (Some(&rest[..digits]), digits + 1)
    } else if rest.starts_with(['-', '*', '+']) {
        (None, 1)
    } else if rest.starts_with("• ") {
        (None, "•".len())
    } else {
        return None;
    };
    let after = &rest[width..];
    if after.is_empty() {
        return Some(Marker { number, content: line.len() });
    }
    let gap = indent(after);
    (gap > 0 && !is_rule(line)).then_some(Marker { number, content: start + width + gap.min(4) })
}

fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let mut cells = vec![String::new()];
    let (mut code, mut escaped) = (false, false);
    for c in line.chars() {
        if c == '|' && !code && !escaped {
            cells.push(String::new());
            continue;
        }
        if c == '`' {
            code = !code;
        }
        if let Some(cell) = cells.last_mut() {
            if c == '|' && escaped {
                cell.pop();
            }
            cell.push(c);
        }
        escaped = c == '\\' && !escaped;
    }
    if cells.len() > 1 && cells.last().is_some_and(|cell| cell.trim().is_empty()) {
        cells.pop();
    }
    cells.iter().map(|cell| cell.trim().to_owned()).collect()
}

fn is_table(line: &str, next: Option<&&str>) -> bool {
    let Some(next) = next.filter(|next| line.contains('|') && next.contains('-')) else { return false };
    if !next.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
        return false;
    }
    let (header, rule) = (cells(line), cells(next));
    header.len() == rule.len() && rule.iter().all(|cell| cell.contains('-'))
}

fn starts_block(lines: &[&str], ix: usize) -> bool {
    let line = lines[ix];
    fence(line).is_some()
        || heading(line).is_some()
        || is_rule(line)
        || line.trim_start().starts_with('>')
        || is_table(line, lines.get(ix + 1))
        // A line that happens to begin with a year is still the same paragraph.
        || marker(line).is_some_and(|marker| marker.number.is_none_or(|number| number == "1"))
}

fn read(lines: &[&str], depth: usize) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut ix = 0;
    while ix < lines.len() {
        let line = lines[ix];
        if line.trim().is_empty() {
            ix += 1;
        } else if let Some(open) = fence(line) {
            let margin = indent(line);
            let end = (ix + 1..lines.len()).find(|&end| closes(lines[end], open)).unwrap_or(lines.len());
            let text: Vec<&str> = lines[ix + 1..end].iter().map(|line| &line[indent(line).min(margin)..]).collect();
            let language = open.2.split_whitespace().next().unwrap_or_default().to_owned();
            blocks.push(Block::Code { language, text: text.join("\n") });
            ix = end + 1;
        } else if let Some(text) = heading(line) {
            blocks.push(Block::Heading(text.to_owned()));
            ix += 1;
        } else if is_rule(line) {
            ix += 1;
        } else if is_table(line, lines.get(ix + 1)) {
            let end = (ix + 2..lines.len()).find(|&end| !lines[end].contains('|')).unwrap_or(lines.len());
            let rows = lines[ix + 2..end].iter().map(|line| cells(line)).collect();
            blocks.push(Block::Table { header: cells(line), rows });
            ix = end;
        } else if marker(line).is_some() && depth < DEEPEST {
            let (items, end) = list(lines, ix, depth);
            blocks.push(Block::List(items));
            ix = end;
        } else if line.trim_start().starts_with('>') && depth < DEEPEST {
            let end = (ix..lines.len()).find(|&end| !lines[end].trim_start().starts_with('>')).unwrap_or(lines.len());
            let inner: Vec<&str> = lines[ix..end]
                .iter()
                .map(|line| line.trim_start().trim_start_matches('>'))
                .map(|line| line.strip_prefix(' ').unwrap_or(line))
                .collect();
            blocks.extend(read(&inner, depth + 1));
            ix = end;
        } else {
            let end = (ix + 1..lines.len())
                .find(|&end| lines[end].trim().is_empty() || underlines(lines[end]) || starts_block(lines, end))
                .unwrap_or(lines.len());
            let text = lines[ix..end].iter().map(|line| line.trim()).collect::<Vec<_>>().join(" ");
            let underlined = lines.get(end).is_some_and(|line| underlines(line));
            if underlined || is_title(&text) {
                blocks.push(Block::Heading(text));
            } else if !(text.starts_with("<!--") && text.ends_with("-->")) {
                blocks.push(Block::Paragraph(text));
            }
            ix = end + usize::from(underlined);
        }
    }
    blocks
}

/// A row of signs under a line makes that line a heading.
fn underlines(line: &str) -> bool {
    let line = line.trim();
    line.len() >= 3 && (line.chars().all(|c| c == '=') || line.chars().all(|c| c == '-'))
}

/// Agents often write a heading as one short bold line.
fn is_title(text: &str) -> bool {
    ["**", "__"].iter().any(|quote| {
        text.strip_prefix(quote)
            .and_then(|rest| rest.trim_end_matches(':').strip_suffix(quote))
            .is_some_and(|inner| !inner.is_empty() && !inner.contains(quote) && inner.chars().count() <= 80)
    })
}

/// Reads one list from a line on, and says where it ends.
fn list(lines: &[&str], from: usize, depth: usize) -> (Vec<Item>, usize) {
    let margin = indent(lines[from]);
    let numbered = marker(lines[from]).is_some_and(|marker| marker.number.is_some());
    let mut items = Vec::new();
    let mut ix = from;
    while ix < lines.len() {
        if lines[ix].trim().is_empty() {
            ix += 1;
            continue;
        }
        let Some(found) = marker(lines[ix]) else { break };
        if indent(lines[ix]) < margin || is_rule(lines[ix]) || found.number.is_some() != numbered {
            break;
        }
        // One space less than the text still belongs to it: people and models indent loosely.
        let inside = (indent(lines[ix]) + 2).min(found.content);
        let first = lines[ix].get(found.content..).unwrap_or_default();
        let mut own = vec![first];
        let mut open = fence(first);
        let mut end = ix + 1;
        while end < lines.len() {
            let line = lines[end];
            let within = &line[indent(line).min(found.content)..];
            if let Some(fenced) = open {
                if closes(line, fenced) {
                    open = None;
                }
            } else if line.trim().is_empty() {
                // Looked at once more when the next line shows whether the item goes on.
            } else if indent(line) >= inside {
                open = fence(line);
            } else if lines[end - 1].trim().is_empty() || starts_block(lines, end) || marker(line).is_some() {
                break;
            }
            own.push(within);
            end += 1;
        }
        items.push(item(found.number, &own, depth));
        ix = end;
    }
    (items, ix)
}

fn item(number: Option<&str>, own: &[&str], depth: usize) -> Item {
    let mut blocks = read(own, depth + 1);
    let text = match blocks.first() {
        Some(Block::Paragraph(text) | Block::Heading(text)) => text.clone(),
        _ => String::new(),
    };
    if !text.is_empty() {
        blocks.remove(0);
    }
    let text = ["[ ] ", "[x] ", "[X] "].iter().find_map(|mark| text.strip_prefix(mark)).unwrap_or(&text).to_owned();
    Item { mark: number.map(str::to_owned), text, children: blocks }
}

/// A text without its emphasis and links. Code keeps its marks, so names stay readable.
pub fn plain(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut skipped = Vec::new();
    let mut ix = 0;
    while ix < chars.len() {
        let c = chars[ix];
        match c {
            '\\' if chars.get(ix + 1).is_some_and(char::is_ascii_punctuation) => {
                out.push(chars[ix + 1]);
                ix += 2;
            }
            '`' => {
                let run = same(&chars, ix);
                let close = find_run(&chars, ix + run, '`', run);
                let end = close.map_or(ix + run, |at| at + run);
                out.extend(&chars[ix..end]);
                ix = end;
            }
            '[' | '!' => {
                let open = if c == '!' { ix + 1 } else { ix };
                if let Some((label, end)) = link(&chars, open) {
                    out.push_str(&plain(&label));
                    ix = end;
                } else {
                    out.push(c);
                    ix += 1;
                }
            }
            '*' | '_' | '~' => {
                let run = same(&chars, ix);
                if skipped.last() == Some(&ix) {
                    skipped.pop();
                } else if let Some(close) = emphasis(&chars, ix, run) {
                    skipped.push(close);
                } else {
                    out.extend(std::iter::repeat_n(c, run));
                }
                ix += run;
            }
            _ => {
                out.push(c);
                ix += 1;
            }
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn same(chars: &[char], ix: usize) -> usize {
    chars[ix..].iter().take_while(|&&c| c == chars[ix]).count()
}

fn find_run(chars: &[char], from: usize, mark: char, run: usize) -> Option<usize> {
    let end = chars.len().min(from + REACH);
    let mut ix = from;
    while ix < end {
        if chars[ix] != mark {
            ix += 1;
            continue;
        }
        let found = same(chars, ix);
        if found == run {
            return Some(ix);
        }
        ix += found;
    }
    None
}

fn emphasis(chars: &[char], ix: usize, run: usize) -> Option<usize> {
    let mark = chars[ix];
    let opens = chars.get(ix + run).is_some_and(|next| !next.is_whitespace());
    let alone = ix == 0 || !chars[ix - 1].is_alphanumeric();
    // `src/*.rs` names files.
    let glob = mark == '*' && chars.get(ix + 1).is_some_and(|next| matches!(next, '.' | '/' | ','));
    if !opens || glob || run > 3 || (mark == '_' && !alone) || (mark == '~' && run != 2) {
        return None;
    }
    let mut from = ix + run;
    for _ in 0..8 {
        let close = find_run(chars, from, mark, run)?;
        let inside = !chars[close - 1].is_whitespace();
        let mut after = chars[close + run..].iter();
        let ends = match after.next() {
            // `__init__.py` is a name.
            Some('.' | '/' | '-') if mark == '_' => after.next().is_none_or(|next| !next.is_alphanumeric()),
            next => next.is_none_or(|next| !next.is_alphanumeric()),
        };
        if inside && ends {
            return Some(close);
        }
        from = close + run;
    }
    None
}

/// The label of `[label](address)` and where it ends.
fn link(chars: &[char], open: usize) -> Option<(String, usize)> {
    if chars.get(open) != Some(&'[') {
        return None;
    }
    let near = &chars[..chars.len().min(open + REACH)];
    let label = (open + 1..near.len()).find(|&ix| near[ix] == ']' || near[ix] == '[')?;
    if near[label] == '[' || near.get(label + 1) != Some(&'(') {
        return None;
    }
    let close = (label + 2..near.len()).find(|&ix| near[ix] == ')')?;
    Some((near[open + 1..label].iter().collect(), close + 1))
}
