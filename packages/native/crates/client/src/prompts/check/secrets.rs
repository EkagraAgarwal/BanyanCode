//! Finds pasted keys, tokens and passwords by their shape.

use std::ops::Range;

/// What a key starts with, and how many characters must follow for it to be one.
const STARTS: &[(&str, usize)] = &[
    ("sk-ant-", 20),
    ("sk-proj-", 20),
    ("sk-or-", 20),
    ("sk_live_", 12),
    ("sk_test_", 12),
    ("rk_live_", 12),
    ("whsec_", 16),
    ("sk-", 20),
    ("ghp_", 20),
    ("gho_", 20),
    ("ghu_", 20),
    ("ghs_", 20),
    ("ghr_", 20),
    ("github_pat_", 20),
    ("glpat-", 16),
    ("xoxb-", 16),
    ("xoxp-", 16),
    ("xoxa-", 16),
    ("xapp-", 16),
    ("AKIA", 16),
    ("ASIA", 16),
    ("AIza", 30),
    ("ya29.", 20),
    ("npm_", 24),
    ("pypi-", 24),
    ("hf_", 24),
    ("SG.", 24),
    ("dop_v1_", 24),
    ("tvly-", 16),
    ("gsk_", 24),
];

const NAMES: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "api_key",
    "apikey",
    "api-key",
    "private_key",
    "access_key",
    "auth_key",
];

/// Where secrets stand in the text, first to last, never overlapping.
pub fn secrets(text: &str) -> Vec<Range<usize>> {
    let mut found = keys(text);
    for start in STARTS {
        found.extend(prefixed(text, start.0, start.1));
    }
    found.extend(tokens(text));
    for line in super::read::lines(text) {
        found.extend(assigned(text, line));
    }
    found.extend(logins(text));
    found.sort_by_key(|range| (range.start, usize::MAX - range.end));
    let mut apart: Vec<Range<usize>> = Vec::new();
    for range in found {
        match apart.last_mut() {
            Some(last) if range.start < last.end => last.end = last.end.max(range.end),
            _ => apart.push(range),
        }
    }
    apart
}

/// Enough of a secret to know which one it is, and no more.
pub fn hint(secret: &str) -> String {
    if secret.starts_with("-----") {
        return "a private key block".to_owned();
    }
    let total = secret.chars().count();
    let shown: String = secret.chars().take((total / 4).min(6)).collect();
    format!("{shown}… ({total} characters)")
}

fn part(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '/' | '=')
}

/// The run of key characters that begins here.
fn run(text: &str, start: usize) -> usize {
    let rest = &text[start..];
    let end = start + rest.find(|c| !part(c)).unwrap_or(rest.len());
    end - (text[start..end].len() - text[start..end].trim_end_matches('.').len())
}

fn prefixed(text: &str, prefix: &str, more: usize) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for (start, _) in text.match_indices(prefix) {
        if text[..start].chars().next_back().is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | '_')) {
            continue;
        }
        let end = run(text, start);
        let rest = &text[start + prefix.len()..end];
        // Real keys mix digits in. "sk-learn-pipeline-with-scaler" does not.
        if rest.len() >= more && rest.bytes().any(|b| b.is_ascii_digit()) && !placeholder(rest) {
            found.push(start..end);
        }
    }
    found
}

/// JSON web tokens: three parts, of which the first two are encoded objects.
fn tokens(text: &str) -> Vec<Range<usize>> {
    text.match_indices("eyJ")
        .filter(|(start, _)| !text[..*start].ends_with(|c: char| c.is_alphanumeric() || c == '.'))
        .map(|(start, _)| start..run(text, start))
        .filter(|range| {
            let mut parts = text[range.clone()].split('.');
            parts.next().is_some_and(|part| part.len() > 10) && parts.next().is_some_and(|part| part.starts_with("eyJ"))
        })
        .collect()
}

fn keys(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for (start, _) in text.match_indices("-----BEGIN ") {
        if found.last().is_some_and(|last: &Range<usize>| start < last.end) {
            continue;
        }
        let head = text[start..].lines().next().unwrap_or_default();
        if !head.contains("PRIVATE KEY") {
            continue;
        }
        let end = text[start..].find("-----END ").map_or(text.len(), |at| {
            let from = start + at;
            from + text[from..].lines().next().map_or(0, str::len)
        });
        found.push(start..end);
    }
    found
}

/// `password = "…"`, `API_KEY=…` and the like.
fn assigned(text: &str, line: Range<usize>) -> Option<Range<usize>> {
    let part = &text[line.clone()];
    // Byte positions must stay those of the text, so only ASCII is lowered.
    let low = part.to_ascii_lowercase();
    let mut at = 0;
    while let Some((name, found)) =
        NAMES.iter().filter_map(|name| Some((name, at + low[at..].find(name)?))).min_by_key(|(_, found)| *found)
    {
        at = found + name.len();
        // The rest of a longer name, such as TOKEN_PROD.
        let rest = &part[at..];
        let tail =
            rest.find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '"' | '\'')).unwrap_or(rest.len());
        let gap = &rest[tail..];
        let sign = gap.trim_start().starts_with(['=', ':']) && !gap.trim_start().starts_with("==");
        let is = !sign && gap.trim_start().starts_with("is ");
        if !sign && !is {
            continue;
        }
        let after = gap.trim_start();
        let value = after[if is { 3 } else { 1 }..].trim_start();
        let quoted = value.starts_with(['"', '\'', '`']);
        let value = value.trim_start_matches(['"', '\'', '`']);
        let end =
            value.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ',' | ';')).unwrap_or(value.len());
        let value = &value[..end];
        if secret(value, quoted, is) {
            let start = line.start + (value.as_ptr() as usize - part.as_ptr() as usize);
            return Some(start..start + value.trim_end_matches('.').len());
        }
    }
    None
}

fn secret(value: &str, quoted: bool, spoken: bool) -> bool {
    let digits = value.bytes().filter(u8::is_ascii_digit).count();
    let letters = value.bytes().filter(u8::is_ascii_alphabetic).count();
    let low = value.to_ascii_lowercase();
    // Types and algorithms have digits too.
    let name = ["array", "utf", "base64", "sha", "buffer", "string", "bearer", "int32", "int64", "oauth", "jwt", "v1"];
    let long = if quoted { 8 } else { 6 };
    value.len() >= long
        && digits > 0
        && letters > 0
        && !(spoken && digits < 2)
        && !value.contains(['(', ')', '{', '}', '<', '>', '[', ']', '|', '\\'])
        && !value.starts_with(['$', '@', '/', '.', '%'])
        && !low.contains("env.")
        && !name.iter().any(|name| low.contains(name))
        && !placeholder(value)
}

fn placeholder(value: &str) -> bool {
    let low = value.to_ascii_lowercase();
    ["xxxx", "your", "example", "placeholder", "changeme", "redacted", "****", "....", "dummy", "fake", "removed"]
        .iter()
        .any(|word| low.contains(word))
        || low.chars().all(|c| matches!(c, 'x' | '*' | '.' | '-' | '0'))
}

/// `postgres://name:password@host`: the password only.
fn logins(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices("://") {
        let start = at + 3;
        let rest = &text[start..];
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '/' | '"' | '\'' | '`')).unwrap_or(rest.len());
        let Some((login, _)) = rest[..end].rsplit_once('@') else { continue };
        let Some((user, password)) = login.split_once(':') else { continue };
        let common = matches!(password, "" | "password" | "postgres" | "pass" | "root" | "user" | "guest" | "secret");
        if common || password.starts_with(['$', '<', '{', '[']) || placeholder(password) {
            continue;
        }
        let from = start + user.len() + 1;
        found.push(from..from + password.len());
    }
    found
}
