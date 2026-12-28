//! Lines that look like they hold a key, a token or a password.

use std::ops::Range;

/// Stands in for a secret in the prompt.
pub const BLANK: &str = "[blanked]";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Secret {
    /// Counted from one, within the text that was searched.
    pub line: usize,
    /// "a password", "an API key".
    pub kind: &'static str,
    /// Bytes of the line to blank.
    pub range: Range<usize>,
}

/// Starts that only real keys have, the characters that follow at least, and what it is.
const PREFIXES: [(&str, usize, &str); 19] = [
    ("sk-", 16, "an API key"),
    ("sk_live_", 10, "a Stripe key"),
    ("rk_live_", 10, "a Stripe key"),
    ("whsec_", 10, "a webhook secret"),
    ("ghp_", 20, "a GitHub token"),
    ("gho_", 20, "a GitHub token"),
    ("ghu_", 20, "a GitHub token"),
    ("ghs_", 20, "a GitHub token"),
    ("github_pat_", 20, "a GitHub token"),
    ("glpat-", 16, "a GitLab token"),
    ("xoxb-", 10, "a Slack token"),
    ("xoxp-", 10, "a Slack token"),
    ("xapp-", 10, "a Slack token"),
    ("AKIA", 16, "an AWS key"),
    ("ASIA", 16, "an AWS key"),
    ("AIza", 30, "a Google API key"),
    ("npm_", 30, "an npm token"),
    ("hf_", 20, "a Hugging Face token"),
    ("eyJ", 40, "a signed token"),
];

const NAMES: [(&str, &str); 13] = [
    ("password", "a password"),
    ("passwd", "a password"),
    ("passphrase", "a password"),
    ("pwd", "a password"),
    ("secret", "a secret"),
    ("apikey", "an API key"),
    ("api_key", "an API key"),
    ("api-key", "an API key"),
    ("access_key", "an access key"),
    ("accesskey", "an access key"),
    ("private_key", "a private key"),
    ("privatekey", "a private key"),
    ("token", "a token"),
];

pub fn secrets(text: &str) -> Vec<Secret> {
    let mut found = Vec::new();
    let mut in_key = false;
    for (ix, line) in text.split('\n').enumerate() {
        let mut add = |range: Range<usize>, kind| found.push(Secret { line: ix + 1, kind, range });
        if in_key {
            if line.contains("-----END ") {
                in_key = false;
            } else if !line.trim().is_empty() {
                // A diff marks each line of the key with a plus or minus of its own.
                let start = line.find(|c: char| c.is_ascii_alphanumeric()).unwrap_or(0);
                add(start..line.len(), "a private key");
            }
            continue;
        }
        if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY") {
            in_key = !line.contains("-----END ");
            continue;
        }
        for (range, kind) in in_line(line) {
            add(range, kind);
        }
    }
    found
}

/// The text with every secret replaced and nothing else touched.
pub fn blank(text: &str) -> String {
    let found = secrets(text);
    let mut rest = found.iter().peekable();
    let mut out = String::with_capacity(text.len());
    for (ix, line) in text.split('\n').enumerate() {
        if ix > 0 {
            out.push('\n');
        }
        let mut at = 0;
        while let Some(secret) = rest.next_if(|secret| secret.line == ix + 1) {
            out.push_str(&line[at..secret.range.start]);
            out.push_str(BLANK);
            at = secret.range.end;
        }
        out.push_str(&line[at..]);
    }
    out
}

/// Secrets of one line in order, none overlapping.
fn in_line(line: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut found = Vec::new();
    if !line.contains(BLANK) {
        assigned(line, &mut found);
    }
    in_url(line, &mut found);
    known(line, &mut found);
    found.sort_by_key(|(range, _)| (range.start, usize::MAX - range.end));
    let mut end = 0;
    found.retain(|(range, _)| {
        let keep = range.start >= end;
        if keep {
            end = range.end;
        }
        keep
    });
    found
}

fn is_key(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

fn known(line: &str, found: &mut Vec<(Range<usize>, &'static str)>) {
    let mut at = 0;
    while let Some(start) = line[at..].find(is_key).map(|ix| at + ix) {
        let end = line[start..].find(|c| !is_key(c)).map_or(line.len(), |ix| start + ix);
        let word = &line[start..end];
        let hit = PREFIXES.iter().find(|(prefix, least, _)| {
            word.strip_prefix(prefix).is_some_and(|rest| {
                rest.len() >= *least
                    && rest.contains(|c: char| c.is_ascii_digit())
                    && (*prefix != "eyJ" || rest.contains('.'))
                    && (!prefix.ends_with("IA") || rest.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
            })
        });
        if let Some((_, _, kind)) = hit {
            found.push((start..end, kind));
        }
        at = end;
    }
    if let Some(start) = line.to_ascii_lowercase().find("bearer ").map(|ix| ix + 7) {
        let end = line[start..].find(|c: char| !is_key(c) && !"+/=~".contains(c)).map_or(line.len(), |ix| start + ix);
        if end - start >= 16 && line[start..end].contains(|c: char| c.is_ascii_digit()) {
            found.push((start..end, "a token"));
        }
    }
}

/// `postgres://user:password@host`.
fn in_url(line: &str, found: &mut Vec<(Range<usize>, &'static str)>) {
    let mut at = 0;
    while let Some(start) = line[at..].find("://").map(|ix| at + ix + 3) {
        let end = line[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '"' | '\'' | '`' | '<' | '>'))
            .map_or(line.len(), |ix| start + ix);
        at = end;
        let Some(login) = line[start..end].rfind('@') else { continue };
        let Some(colon) = line[start..start + login].find(':') else { continue };
        let value = start + colon + 1..start + login;
        if !value.is_empty() && !is_reference(&line[value.clone()]) {
            found.push((value, "a password"));
        }
    }
}

/// `name = "value"`, `NAME=value` and `name: value`.
fn assigned(line: &str, found: &mut Vec<(Range<usize>, &'static str)>) {
    for (at, _) in line.match_indices(['=', ':']) {
        let before = line[..at].trim_end_matches(['"', '\'', ' ', '\t', ':', '?']);
        let start = before
            .rfind(|c: char| !is_key(c))
            .map_or(0, |ix| ix + before[ix..].chars().next().map_or(1, char::len_utf8));
        let key = before[start..].trim_start_matches(['-', '+']);
        let lower = key.to_ascii_lowercase();
        let Some((_, kind)) = NAMES.iter().find(|(name, _)| lower.ends_with(name)) else { continue };
        let after = &line[at + 1..];
        let value = after.trim_start_matches([' ', '\t', '=', ':', '>']);
        let from = line.len() - value.len();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'));
        let (range, quoted) = match quote {
            Some(quote) => match value[1..].find(quote) {
                Some(end) => (from + 1..from + 1 + end, true),
                None => continue,
            },
            None => {
                let end = value.find(|c: char| c.is_whitespace() || matches!(c, ',' | ';')).unwrap_or(value.len());
                (from..from + end, false)
            }
        };
        let text = &line[range.clone()];
        let shouting = key.len() > 3 && !key.contains(|c: char| c.is_ascii_lowercase());
        if looks_real(text, quoted, *kind == "a password", shouting) {
            found.push((range, kind));
            return;
        }
    }
}

/// Code is full of names like these that hold no secret at all: types, calls, labels.
fn looks_real(value: &str, quoted: bool, password: bool, shouting: bool) -> bool {
    if value.len() < 6 || value.contains(char::is_whitespace) || is_reference(value) {
        return false;
    }
    let digit = value.contains(|c: char| c.is_ascii_digit());
    if quoted {
        let mixed =
            value.contains(|c: char| c.is_ascii_lowercase()) && value.contains(|c: char| c.is_ascii_uppercase());
        return password || digit || (mixed && value.len() >= 12);
    }
    let code = value.contains(['(', ')', '[', ']', '|', '&']) || (value.contains('.') && !digit);
    !code && (digit || shouting)
}

/// Points at a secret kept elsewhere instead of holding it.
fn is_reference(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    value.starts_with(['$', '{', '<', '%', '@'])
        || value.starts_with(BLANK)
        || value.contains("${")
        || ["process.env", "env.", "import.meta", "os.environ", "std::env", "your", "example", "changeme", "xxx", "***"]
            .iter()
            .any(|start| lower.starts_with(start))
}
