//! Splits a rule file into its headings and single rules.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Section {
    /// Empty for what stands before the first heading.
    pub title: String,
    pub depth: usize,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub text: String,
    /// Counted from 1.
    pub line: usize,
    /// A fenced block or a table: shown as it is, and never compared.
    pub code: bool,
}

pub fn outline(text: &str) -> Vec<Section> {
    let mut sections = vec![Section::default()];
    let mut fence: Option<(&str, Rule)> = None;
    let mut open = false;
    let front = text.starts_with("---\n");
    let mut front = front.then_some(false);
    for (ix, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        // The settings some tools put between two lines of dashes at the top.
        if let Some(inside) = front {
            front = (!(inside && trimmed == "---")).then_some(true);
            continue;
        }
        let Some(section) = sections.last_mut() else { break };
        if let Some((mark, rule)) = &mut fence {
            if trimmed.starts_with(*mark) {
                section.rules.extend(fence.take().map(|(_, rule)| rule));
            } else {
                if !rule.text.is_empty() {
                    rule.text.push('\n');
                }
                rule.text.push_str(line);
            }
            continue;
        }
        if let Some(mark) = ["```", "~~~"].into_iter().find(|mark| trimmed.starts_with(mark)) {
            fence = Some((mark, Rule { text: String::new(), line: ix + 1, code: true }));
            open = false;
            continue;
        }
        let depth = trimmed.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&depth) && trimmed[depth..].starts_with(' ') {
            let title = trimmed[depth..].trim().trim_end_matches('#').trim().to_owned();
            sections.push(Section { title, depth, rules: Vec::new() });
            open = false;
            continue;
        }
        if trimmed.is_empty() || trimmed.bytes().all(|b| matches!(b, b'-' | b'=' | b'*')) {
            open = false;
            continue;
        }
        if trimmed.starts_with('|') {
            match section.rules.last_mut() {
                Some(rule) if open && rule.code => {
                    rule.text.push('\n');
                    rule.text.push_str(trimmed);
                }
                _ => section.rules.push(Rule { text: trimmed.to_owned(), line: ix + 1, code: true }),
            }
            open = true;
            continue;
        }
        let item = item(trimmed);
        match section.rules.last_mut() {
            Some(rule) if open && item.is_none() && !rule.code => {
                rule.text.push(' ');
                rule.text.push_str(trimmed);
            }
            _ => {
                let text = item.unwrap_or(trimmed).to_owned();
                section.rules.push(Rule { text, line: ix + 1, code: false });
            }
        }
        open = true;
    }
    if let (Some((_, rule)), Some(section)) = (fence, sections.last_mut()) {
        section.rules.push(rule);
    }
    // A heading with nothing under it stays: it may be the parent of the ones below.
    sections.retain(|section| !section.title.is_empty() || !section.rules.is_empty());
    sections
}

/// The words of a list item without its mark.
fn item(line: &str) -> Option<&str> {
    for mark in ["- [ ] ", "- [x] ", "- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(mark) {
            return Some(rest.trim());
        }
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &line[digits..];
    (digits > 0 && digits < 4).then(|| rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))).flatten()
}
