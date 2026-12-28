//! Hides text that looks like a secret before it leaves the app.

pub const HIDDEN: &str = "[hidden]";

/// Starts of keys that well-known services hand out.
const PREFIXES: &[&str] = &[
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "rk_test_",
    "pk_live_",
    "whsec_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxs-",
    "xapp-",
    "AKIA",
    "ASIA",
    "AIza",
    "ya29.",
    "npm_",
    "hf_",
    "shpat_",
    "SG.",
    "dop_v1_",
    "eyJ",
];

/// Words in a name that say its value is a secret.
const NAMES: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "api_key",
    "apikey",
    "api-key",
    "access_key",
    "accesskey",
    "access-key",
    "private_key",
    "privatekey",
    "private-key",
    "credential",
    "auth_key",
    "encryption_key",
];

/// The text without its secrets, and how many were hidden.
pub fn mask(text: &str) -> (String, usize) {
    let mut hidden = 0;
    let text = key_blocks(text, &mut hidden);
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        out.push_str(&mask_line(line, &mut hidden));
    }
    (out, hidden)
}

fn key_blocks(text: &str, hidden: &mut usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("-----BEGIN ") {
        let (before, block) = rest.split_at(start);
        let header = block.lines().next().unwrap_or(block);
        out.push_str(before);
        if !header.contains("PRIVATE KEY") {
            let (kept, after) = block.split_at("-----BEGIN ".len());
            out.push_str(kept);
            rest = after;
            continue;
        }
        out.push_str(HIDDEN);
        *hidden += 1;
        // A block that was cut off has no end, so everything after its start stays hidden.
        rest = block
            .find("-----END ")
            .and_then(|end| block.get(end + "-----END ".len()..))
            .and_then(|tail| tail.find("-----").and_then(|close| tail.get(close + 5..)))
            .unwrap_or_default();
    }
    out + rest
}

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '+' | '=' | '~')
}

fn mask_line(line: &str, hidden: &mut usize) -> String {
    let mut spans = known_keys(line);
    spans.extend(headers(line));
    spans.extend(assignments(line));
    spans.extend(url_passwords(line));
    spans.sort_unstable();
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    for (from, to) in spans {
        if from < at {
            continue;
        }
        let (Some(before), Some(value)) = (line.get(at..from), line.get(from..to)) else { continue };
        if value == HIDDEN {
            continue;
        }
        out.push_str(before);
        out.push_str(HIDDEN);
        *hidden += 1;
        at = to;
    }
    out + line.get(at..).unwrap_or_default()
}

/// The length of the run of characters at the start of `text` that pass `test`.
fn run(text: &str, test: impl Fn(char) -> bool) -> usize {
    text.char_indices().find(|(_, c)| !test(*c)).map_or(text.len(), |(ix, _)| ix)
}

fn known_keys(line: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    for prefix in PREFIXES {
        for (from, _) in line.match_indices(prefix) {
            let inside = line[..from].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            let rest = &line[from + prefix.len()..];
            let length = run(rest, |c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
            let body = rest[..length].trim_end_matches('.');
            // Words such as "sk-learn-tools" also start like a key, but a key has digits in it.
            let digits = body.chars().filter(char::is_ascii_digit).count();
            // A shortened text may end in the middle of a key.
            let cut = rest[length..].starts_with('\u{2026}') && body.len() >= 4;
            if !inside && (cut || body.len() >= 12 && digits >= 2) {
                spans.push((from, from + prefix.len() + body.len()));
            }
        }
    }
    spans
}

/// The value after `Bearer`, `Basic` and in headers such as `X-Api-Key: value`.
fn headers(line: &str) -> Vec<(usize, usize)> {
    let lower = line.to_ascii_lowercase();
    let mut spans = Vec::new();
    for scheme in ["bearer ", "basic "] {
        for (found, _) in lower.match_indices(scheme) {
            let from = found + scheme.len();
            let length = run(&line[from..], is_key_char);
            let value = &line[from..from + length];
            let secret = value.chars().any(|c| c.is_ascii_digit() || matches!(c, '=' | '_' | '-' | '.'));
            if length >= 8 && secret {
                spans.push((from, from + length));
            }
        }
    }
    spans
}

fn assignments(line: &str) -> Vec<(usize, usize)> {
    let lower = line.to_ascii_lowercase();
    let mut spans = Vec::new();
    for name in NAMES {
        for (found, _) in lower.match_indices(name) {
            let after = found + name.len();
            // The rest of the name, such as `_V2` in STRIPE_SECRET_V2.
            let tail = run(&line[after..], |c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
            spans.extend(value_after(line, after + tail, found));
        }
    }
    spans
}

/// Where the value given to a name ending at `end` stands, when it is a literal.
fn value_after(line: &str, end: usize, start: usize) -> Option<(usize, usize)> {
    let mut rest = &line[end..];
    let skip = |text: &str, set: &[char]| run(text, |c| set.contains(&c));
    rest = &rest[skip(rest, &['"', '\'', '`', ']', '?'])..];
    let spaces = skip(rest, &[' ', '\t']);
    let sign = &rest[spaces..];
    let flag = line[..start].ends_with("--") || line[..start].rsplit(char::is_whitespace).next()?.starts_with("--");
    let operator = ["=>", ":=", "=", ":"].into_iter().find(|sign_text| sign.starts_with(sign_text));
    let (tight, value) = match operator {
        // `==` compares, it does not set.
        Some("=") if sign.starts_with("==") => return None,
        Some(operator) => (operator == "=" && spaces == 0, &sign[operator.len()..]),
        None if flag && spaces > 0 => (true, sign),
        None => return None,
    };
    let gap = skip(value, &[' ', '\t']);
    let tight = tight && gap == 0;
    let value = &value[gap..];
    let from = line.len() - value.len();
    let quote = value.chars().next()?;
    if matches!(quote, '"' | '\'' | '`') {
        let inner = &value[1..];
        let length = inner.find(quote).unwrap_or_else(|| inner.trim_end().len());
        return (length >= 3 && !inner[..length].contains("${")).then_some((from + 1, from + 1 + length));
    }
    let length = run(value, |c| !c.is_whitespace() && !matches!(c, '"' | '\'' | ';' | ',' | ')' | '}' | '&' | '|'));
    let word = &value[..length];
    if word.contains(['(', '$', '<', '{', '[']) {
        return None;
    }
    // A limit such as max_tokens=4096 is no secret.
    if line[start..end].to_ascii_lowercase().contains("tokens") && word.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mixed = word.chars().any(|c| c.is_ascii_digit()) && word.chars().any(|c| c.is_ascii_alphabetic());
    let looks_secret = if tight { length >= 4 } else { length >= 8 && mixed && !word.contains('.') };
    let code = ["process.", "env.", "import.", "self.", "this.", "true", "false", "null", "none", "undefined"];
    let plain = code.iter().any(|start| word.to_ascii_lowercase().starts_with(start));
    (looks_secret && !plain).then_some((from, from + length))
}

/// `password` in `scheme://user:password@host`.
fn url_passwords(line: &str) -> Vec<(usize, usize)> {
    line.match_indices("://")
        .filter_map(|(found, mark)| {
            let from = found + mark.len();
            let length = run(&line[from..], |c| !c.is_whitespace() && !matches!(c, '/' | '"' | '\'' | '`'));
            let login = &line[from..from + line[from..from + length].rfind('@')?];
            let colon = login.find(':')?;
            (colon + 1 < login.len()).then_some((from + colon + 1, from + login.len()))
        })
        .collect()
}
