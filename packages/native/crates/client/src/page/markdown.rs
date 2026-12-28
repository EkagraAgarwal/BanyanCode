//! A small, safe subset of Markdown as HTML: every character of the source is escaped, and only
//! http and https links become links.

/// Deeper nesting than this is shown as plain text.
const DEPTH: usize = 8;

/// Escapes text for HTML, and drops characters that are invisible or reorder what the reader sees.
pub fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\n' | '\t' => out.push(c),
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
}

pub fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    escape(text, &mut out);
    out
}

pub fn render(text: &str, out: &mut String) {
    let lines: Vec<&str> = text.lines().collect();
    blocks(&lines, 0, false, out);
}

fn blocks(lines: &[&str], depth: usize, tight: bool, out: &mut String) {
    if depth > DEPTH {
        out.push_str("<p>");
        escape(&lines.join("\n"), out);
        out.push_str("</p>\n");
        return;
    }
    let mut ix = 0;
    while ix < lines.len() {
        let line = lines[ix];
        if line.trim().is_empty() {
            ix += 1;
        } else if let Some(fence) = fence(line) {
            let end = lines[ix + 1..]
                .iter()
                .position(|line| closes(line, fence))
                .map_or(lines.len(), |offset| ix + 1 + offset);
            out.push_str("<pre><code>");
            for code in &lines[ix + 1..end] {
                escape(code, out);
                out.push('\n');
            }
            out.push_str("</code></pre>\n");
            ix = end + 1;
        } else if let Some((level, title)) = heading(line) {
            let level = (level + 2).min(6);
            out.push_str(&format!("<h{level}>"));
            inline(title, 0, out);
            out.push_str(&format!("</h{level}>\n"));
            ix += 1;
        } else if is_rule(line) {
            out.push_str("<hr>\n");
            ix += 1;
        } else if quoted(line).is_some() {
            let end = until(lines, ix, |line| quoted(line).is_none());
            let inner: Vec<&str> = lines[ix..end].iter().filter_map(|line| quoted(line)).collect();
            out.push_str("<blockquote>\n");
            blocks(&inner, depth + 1, false, out);
            out.push_str("</blockquote>\n");
            ix = end;
        } else if marker(line).is_some() {
            ix = list(lines, ix, depth, out);
        } else if lines.get(ix + 1).is_some_and(|next| line.contains('|') && is_divider(next)) {
            ix = table(lines, ix, out);
        } else {
            let end = until(lines, ix + 1, |line| line.trim().is_empty() || starts_block(line));
            if !tight {
                out.push_str("<p>");
            }
            inline(&lines[ix..end].iter().map(|line| line.trim()).collect::<Vec<_>>().join("\n"), 0, out);
            out.push_str(if tight { "\n" } else { "</p>\n" });
            ix = end;
        }
    }
}

fn until(lines: &[&str], from: usize, stop: impl Fn(&str) -> bool) -> usize {
    lines[from..].iter().position(|line| stop(line)).map_or(lines.len(), |offset| from + offset)
}

fn starts_block(line: &str) -> bool {
    fence(line).is_some()
        || heading(line).is_some()
        || is_rule(line)
        || quoted(line).is_some()
        || marker(line).is_some()
}

fn fence(line: &str) -> Option<(char, usize)> {
    let line = line.trim_start();
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = line.chars().take_while(|c| *c == mark).count();
    // A line such as ```code``` is a code span, not the start of a block.
    let opens = length >= 3 && !(mark == '`' && line[length..].contains('`'));
    opens.then_some((mark, length))
}

fn closes(line: &str, (mark, length): (char, usize)) -> bool {
    let line = line.trim();
    line.chars().all(|c| c == mark) && line.chars().count() >= length
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let line = line.trim_start();
    let level = line.chars().take_while(|c| *c == '#').count();
    let title = line[level..].strip_prefix(' ')?;
    (1..=6).contains(&level).then(|| (level, title.trim().trim_end_matches('#').trim_end()))
}

fn is_rule(line: &str) -> bool {
    let line = line.trim();
    ['-', '*', '_'].iter().any(|mark| {
        line.chars().filter(|c| c == mark).count() >= 3 && line.chars().all(|c| c == *mark || c.is_whitespace())
    })
}

fn quoted(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

struct Marker {
    indent: usize,
    /// Bytes before the item's own text.
    content: usize,
    number: Option<u32>,
}

fn marker(line: &str) -> Option<Marker> {
    let text = line.trim_start();
    let indent = line.len() - text.len();
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    let (number, width) = match digits {
        0 => (None, text.starts_with(['-', '*', '+']).then_some(1)?),
        1..=9 => (text[..digits].parse().ok(), text[digits..].starts_with(['.', ')']).then_some(digits + 1)?),
        _ => return None,
    };
    let rest = &text[width..];
    (rest.is_empty() || rest.starts_with(' ')).then(|| Marker {
        indent,
        content: indent + width + usize::from(!rest.is_empty()),
        number,
    })
}

fn list(lines: &[&str], from: usize, depth: usize, out: &mut String) -> usize {
    let Some(first) = marker(lines[from]) else { return from + 1 };
    let same = |line: &str| {
        marker(line).filter(|marker| marker.indent <= first.indent && marker.number.is_some() == first.number.is_some())
    };
    let tag = if first.number.is_some() { "ol" } else { "ul" };
    match first.number {
        Some(start) if start != 1 => out.push_str(&format!("<ol start=\"{start}\">\n")),
        _ => out.push_str(&format!("<{tag}>\n")),
    }
    let mut ix = from;
    while let Some(item) = lines.get(ix).and_then(|line| same(line)) {
        let mut body = vec![&lines[ix][item.content..]];
        ix += 1;
        while let Some(line) = lines.get(ix) {
            let indent = line.len() - line.trim_start().len();
            let blank = line.trim().is_empty();
            let inside = indent > item.indent
                || (blank && lines.get(ix + 1).is_some_and(|next| next.len() - next.trim_start().len() > item.indent))
                || (!blank && !starts_block(line) && !lines[ix - 1].trim().is_empty());
            if !inside {
                break;
            }
            body.push(line.get(indent.min(item.content)..).unwrap_or_default());
            ix += 1;
        }
        let tight = body.iter().all(|line| !line.trim().is_empty());
        out.push_str("<li>");
        blocks(&body, depth + 1, tight, out);
        out.push_str("</li>\n");
        // One blank line between items keeps them in the same list.
        if lines.get(ix).is_some_and(|line| line.trim().is_empty())
            && lines.get(ix + 1).is_some_and(|line| same(line).is_some())
        {
            ix += 1;
        }
    }
    out.push_str(&format!("</{tag}>\n"));
    ix
}

fn is_divider(line: &str) -> bool {
    line.contains('-') && line.contains('|') && line.chars().all(|c| matches!(c, '-' | '|' | ':' | ' ' | '\t'))
}

/// Cells of a table row. A bar inside a code span or after a backslash belongs to the cell.
fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let mut cells = vec![String::new()];
    let (mut code, mut last) = (false, ' ');
    for c in line.chars() {
        if c == '`' {
            code = !code;
        }
        match (c, cells.last_mut()) {
            ('|', Some(cell)) if last == '\\' => {
                cell.pop();
                cell.push('|');
            }
            ('|', _) if !code => cells.push(String::new()),
            (_, Some(cell)) => cell.push(c),
            _ => {}
        }
        last = c;
    }
    if cells.last().is_some_and(|cell| cell.trim().is_empty()) {
        cells.pop();
    }
    cells
}

fn table(lines: &[&str], from: usize, out: &mut String) -> usize {
    let end = until(lines, from + 2, |line| line.trim().is_empty() || !line.contains('|'));
    let head = cells(lines[from]);
    let row = |cells: &[String], tag: &str, out: &mut String| {
        out.push_str("<tr>");
        for ix in 0..head.len() {
            out.push_str(&format!("<{tag}>"));
            inline(cells.get(ix).map_or("", |cell| cell.trim()), 0, out);
            out.push_str(&format!("</{tag}>"));
        }
        out.push_str("</tr>\n");
    };
    out.push_str("<div class=\"wide\"><table>\n<thead>");
    row(&head, "th", out);
    out.push_str("</thead>\n<tbody>\n");
    for line in &lines[from + 2..end] {
        row(&cells(line), "td", out);
    }
    out.push_str("</tbody></table></div>\n");
    end
}

/// How far ahead a closing mark is looked for, so hostile text cannot make this slow.
const REACH: usize = 4000;

fn find(text: &str, what: &str) -> Option<usize> {
    let mut end = text.len().min(REACH);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].find(what)
}

fn inline(text: &str, depth: usize, out: &mut String) {
    if depth > DEPTH {
        return escape(text, out);
    }
    let mut rest = text;
    let mut before = ' ';
    while let Some(c) = rest.chars().next() {
        if let Some(used) = span(rest, before, depth, out) {
            before = rest[..used].chars().next_back().unwrap_or(' ');
            rest = &rest[used..];
            continue;
        }
        escape(c.encode_utf8(&mut [0; 4]), out);
        before = c;
        rest = &rest[c.len_utf8()..];
    }
}

/// Writes the marked-up piece `rest` starts with and says how many bytes it took.
fn span(rest: &str, before: char, depth: usize, out: &mut String) -> Option<usize> {
    match rest.chars().next()? {
        '\\' => {
            let next = rest[1..].chars().next().filter(char::is_ascii_punctuation)?;
            escape(next.encode_utf8(&mut [0; 4]), out);
            Some(2)
        }
        '`' => {
            let length = rest.chars().take_while(|c| *c == '`').count();
            let mark = &rest[..length];
            let inner = &rest[length..];
            let end = find(inner, mark).filter(|end| !inner[end + length..].starts_with('`'))?;
            out.push_str("<code>");
            escape(inner[..end].trim(), out);
            out.push_str("</code>");
            Some(length + end + length)
        }
        '*' => {
            let (mark, tag) = if rest.starts_with("**") { ("**", "strong") } else { ("*", "em") };
            let inner = &rest[mark.len()..];
            let end = find(inner, mark).filter(|end| *end > 0)?;
            let body = &inner[..end];
            if body.starts_with(char::is_whitespace) || body.ends_with(char::is_whitespace) {
                return None;
            }
            out.push_str(&format!("<{tag}>"));
            inline(body, depth + 1, out);
            out.push_str(&format!("</{tag}>"));
            Some(mark.len() * 2 + end)
        }
        // A picture would load something from the network, so it becomes a link.
        '!' if rest[1..].starts_with('[') => link(&rest[1..], depth, out).map(|used| used + 1),
        '[' => link(rest, depth, out),
        'h' | 'H' if !before.is_alphanumeric() && is_web(rest) => {
            let end = rest.find(|c: char| c.is_whitespace() || "<>\"'`|".contains(c)).unwrap_or(rest.len());
            let mut url = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '*', ']']);
            if !url.contains('(') {
                url = url.trim_end_matches(')');
            }
            anchor(url, url, DEPTH, out);
            Some(url.len())
        }
        _ => None,
    }
}

fn link(rest: &str, depth: usize, out: &mut String) -> Option<usize> {
    let middle = find(rest, "](")?;
    let label = &rest[1..middle];
    let after = &rest[middle + 2..];
    let end = find(after, ")")?;
    let url = after[..end].split_whitespace().next().unwrap_or_default();
    if label.contains('\n') && label.contains("\n\n") {
        return None;
    }
    let label = if label.trim().is_empty() { url } else { label };
    if is_web(url) && !url.chars().any(char::is_control) {
        anchor(url, label, depth, out);
    } else {
        escape(label, out);
        if !url.is_empty() && url != label {
            out.push_str(" (");
            escape(url, out);
            out.push(')');
        }
    }
    Some(middle + 2 + end + 1)
}

fn is_web(url: &str) -> bool {
    ["http://", "https://"]
        .iter()
        .any(|scheme| url.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme)))
}

fn anchor(url: &str, label: &str, depth: usize, out: &mut String) {
    out.push_str("<a rel=\"noopener noreferrer nofollow\" href=\"");
    escape(url, out);
    out.push_str("\">");
    if depth >= DEPTH {
        escape(label, out);
    } else {
        // Links do not nest, so a link inside a label stays text.
        let mut inner = String::new();
        inline(label, depth + 1, &mut inner);
        if inner.contains("<a ") { escape(label, out) } else { out.push_str(&inner) }
    }
    out.push_str("</a>");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(text: &str) -> String {
        let mut out = String::new();
        render(text, &mut out);
        out
    }

    #[test]
    fn renders_the_subset() {
        assert_eq!(html("One *two* **three** `a < b`"), "<p>One <em>two</em> <strong>three</strong> <code>a &lt; b</code></p>\n");
        assert_eq!(html("# Plan\ntext"), "<h3>Plan</h3>\n<p>text</p>\n");
        assert_eq!(html("---"), "<hr>\n");
        assert_eq!(html("> said\n> so"), "<blockquote>\n<p>said\nso</p>\n</blockquote>\n");
        assert_eq!(html("```ts\nlet a = \"<b>\";\n```\nafter"), "<pre><code>let a = &quot;&lt;b&gt;&quot;;\n</code></pre>\n<p>after</p>\n");
    }

    #[test]
    fn renders_lists_with_lists_inside() {
        assert_eq!(html("- a\n- b\n  - c\n- d"), "<ul>\n<li>a\n</li>\n<li>b\n<ul>\n<li>c\n</li>\n</ul>\n</li>\n<li>d\n</li>\n</ul>\n");
        assert_eq!(html("3. a\n4. b"), "<ol start=\"3\">\n<li>a\n</li>\n<li>b\n</li>\n</ol>\n");
        assert_eq!(html("1. a\n\n2. b\n\nafter").matches("<ol>").count(), 1);
        assert_eq!(html("- a\nstill a\n\nafter"), "<ul>\n<li>a\nstill a\n</li>\n</ul>\n<p>after</p>\n");
    }

    #[test]
    fn renders_tables_as_wide_as_their_head() {
        let table = html("| File | Change |\n| --- | :-: |\n| `a|b` | x \\| y | extra |\n| only |");
        assert!(table.contains("<th>File</th><th>Change</th>"));
        assert!(table.contains("<td><code>a|b</code></td><td>x | y</td></tr>"), "{table}");
        assert!(table.contains("<tr><td>only</td><td></td></tr>"));
    }

    #[test]
    fn only_web_addresses_become_links() {
        assert!(html("[docs](https://example.com/a?b=1&c=2)").contains("href=\"https://example.com/a?b=1&amp;c=2\">docs</a>"));
        assert!(html("see https://example.com/a.").contains("href=\"https://example.com/a\">https://example.com/a</a>."));
        for bad in ["javascript:alert(1)", "data:text/html,x", "file:///etc/passwd", "//example.com", "JaVaScRiPt:x"] {
            assert!(!html(&format!("[x]({bad})")).contains("<a "), "{bad}");
        }
        assert!(!html("![pic](https://example.com/a.png)").contains("<img"));
    }

    #[test]
    fn nothing_from_the_source_reaches_the_page_as_markup() {
        let hostile = [
            "<script>alert(1)</script>",
            "```\n</code></pre><script>x</script>\n```",
            "`</code><img src=x onerror=alert(1)>`",
            "[x](https://a.b/\"onmouseover=\"alert(1))",
            "[<svg onload=x>](https://a.b)",
            "| <b> |\n| --- |\n| <iframe src=x> |",
            "# <style>*{}</style>",
            "- <a href=x>\n> <b>",
            "https://a.b/<script>",
            "https://a.b/'onclick='x",
        ];
        for text in hostile {
            let out = html(text);
            let known = ["p", "h3", "pre", "code", "a", "div", "table", "thead", "tbody", "tr", "th", "td", "ul", "li", "blockquote"];
            for tag in out.split('<').skip(1) {
                let name: String = tag.trim_start_matches('/').chars().take_while(char::is_ascii_alphanumeric).collect();
                assert!(known.contains(&name.as_str()), "{text} gave {out}");
            }
            for link in out.split("<a ").skip(1) {
                let link = &link[..link.find('>').unwrap()];
                assert_eq!(link.matches('"').count(), 4, "{link}");
            }
        }
    }

    #[test]
    fn drops_characters_that_hide_or_reorder_text() {
        assert_eq!(escaped("a\u{202e}b\u{0}c\u{2066}d\u{1b}[31m\te"), "abcd[31m\te");
        assert_eq!(escaped("हिन्दी 👩‍💻 é"), "हिन्दी 👩‍💻 é");
    }

    #[test]
    fn hostile_nesting_ends() {
        html(&">".repeat(20_000));
        html(&"*".repeat(20_000));
        html(&"[".repeat(20_000));
        html(&"- ".repeat(5_000));
        html(&(0..400).map(|depth| format!("{}- x\n", " ".repeat(depth * 2))).collect::<String>());
    }
}
