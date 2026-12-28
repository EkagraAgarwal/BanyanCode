//! Finds text that looks like a password or key, so it can be reported and hidden.

use std::ops::Range;

/// Start of the value, how long it is at least, and what to call it.
const KNOWN: &[(&str, usize, &str)] = &[
    ("sk-ant-", 24, "an Anthropic key"),
    ("sk_live_", 20, "a Stripe key"),
    ("rk_live_", 20, "a Stripe key"),
    ("sk-", 24, "an API key"),
    ("ghp_", 30, "a GitHub token"),
    ("gho_", 30, "a GitHub token"),
    ("ghs_", 30, "a GitHub token"),
    ("github_pat_", 30, "a GitHub token"),
    ("glpat-", 20, "a GitLab token"),
    ("AKIA", 20, "an AWS key"),
    ("ASIA", 20, "an AWS key"),
    ("AIza", 35, "a Google key"),
    ("xoxb-", 20, "a Slack token"),
    ("xoxp-", 20, "a Slack token"),
    ("npm_", 30, "an npm token"),
    ("hf_", 30, "a Hugging Face token"),
    ("eyJ", 60, "a signed token"),
];
const NAMES: [&str; 8] = ["key", "secret", "token", "password", "passwd", "credential", "auth", "private"];
const HIDDEN: &str = "[hidden]";
const RANDOM: f64 = 3.5;

/// Bits of surprise per letter. Words score low, random keys high.
fn entropy(text: &str) -> f64 {
    let mut counts = [0_u32; 256];
    text.bytes().for_each(|byte| counts[byte as usize] += 1);
    let all = text.len() as f64;
    counts.iter().filter(|count| **count > 0).map(|count| f64::from(*count) / all).map(|p| -p * p.log2()).sum()
}

fn judge(before: &str, value: &str) -> Option<&'static str> {
    let lower = value.to_ascii_lowercase();
    if ["example", "xxxx", "your", "placeholder", "changeme"].iter().any(|fake| lower.contains(fake)) {
        return None;
    }
    if let Some((_, _, name)) =
        KNOWN.iter().find(|(start, length, _)| value.starts_with(start) && value.len() >= *length)
    {
        return (entropy(value) > 2.5).then_some(*name);
    }
    let digits =
        value.bytes().any(|byte| byte.is_ascii_digit()) && value.bytes().any(|byte| byte.is_ascii_alphabetic());
    if value.len() < 20 || value.contains('.') || !digits || entropy(value) < RANDOM {
        return None;
    }
    let before = before.trim_end_matches(['"', '\'', '`', ' ']);
    let name = before.strip_suffix([':', '='])?.trim_end_matches(['"', '\'', ' ']).to_ascii_lowercase();
    let name =
        name.rsplit(|letter: char| !(letter.is_ascii_alphanumeric() || letter == '_' || letter == '-')).next()?;
    NAMES.iter().any(|known| name.contains(known)).then_some("a password or key")
}

pub fn find(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(start) = text[from..].find("-----BEGIN ").map(|at| from + at) {
        let end = text[start..].find("-----END").map_or(text.len(), |at| start + at);
        if text[start..end].lines().next().is_some_and(|line| line.contains("PRIVATE KEY")) {
            found.push((start..end, "a private key"));
        }
        from = end.max(start + 11).min(text.len());
    }
    let mut line = 0;
    let mut word: Option<usize> = None;
    for (at, letter) in text.char_indices().chain([(text.len(), '\n')]) {
        if letter.is_ascii_alphanumeric() || matches!(letter, '_' | '-' | '+' | '/' | '.') {
            word.get_or_insert(at);
            continue;
        }
        if let Some(start) = word.take()
            && at - start >= 16
            && !found.iter().any(|(range, _)| range.contains(&start))
            && let Some(kind) = judge(&text[line..start], &text[start..at])
        {
            found.push((start..at, kind));
        }
        if letter == '\n' {
            line = (at + 1).min(text.len());
        }
    }
    found.sort_by_key(|(range, _)| range.start);
    found
}

/// The text with everything that looks like a secret taken out.
pub fn redact(text: &str) -> String {
    let (mut safe, mut at) = (String::with_capacity(text.len()), 0);
    for (range, _) in find(text) {
        safe.push_str(&text[at..range.start]);
        safe.push_str(HIDDEN);
        at = range.end;
    }
    safe.push_str(&text[at..]);
    safe
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(start: &str) -> String {
        format!("{start}{}", "aZ3kP9qLm2Xv7Tb4Rw8Yc1Nd6Hf5Gj0s")
    }

    #[test]
    fn known_starts_and_named_values_are_found() {
        let token = fake("ghp_");
        assert_eq!(find(&format!("const t = \"{token}\";"))[0].1, "a GitHub token");
        assert_eq!(find(&format!("DB_PASSWORD={}", fake("")))[0].1, "a password or key");
        assert_eq!(find(&format!("  \"apiKey\": \"{}\",", fake("")))[0].1, "a password or key");
        let pem = "-----BEGIN RSA PRIVATE KEY-----\nMIIabc\n-----END RSA PRIVATE KEY-----";
        assert_eq!(find(pem)[0].1, "a private key");
    }

    #[test]
    fn ordinary_code_is_left_alone() {
        for text in [
            "const token = await issueRefreshToken(user.id);",
            "import { env } from \"@/lib/env/production-settings-2\";",
            "key: \"src/components/sign-in-sheet.tsx\"",
            "API_KEY=your-key-goes-right-here-1234",
            "integrity sha512-aZ3kP9qLm2Xv7Tb4Rw8Yc1Nd6Hf5Gj0s",
            "-----BEGIN CERTIFICATE-----\nabc\n-----END CERTIFICATE-----",
            "",
        ] {
            assert!(find(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn hidden_text_keeps_nothing_of_the_value() {
        let (a, b) = (fake("sk-"), fake(""));
        let safe = redact(&format!("é export KEY={a}\nsecret: '{b}' ok"));
        assert_eq!(safe, "é export KEY=[hidden]\nsecret: '[hidden]' ok");
    }
}
