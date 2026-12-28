//! Strings that look like keys. Whatever finds one also hides it: no caller gets a whole key back.

use std::ops::Range;

use super::lex::{names, segments};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Secret {
    pub range: Range<usize>,
    /// "an AWS access key"
    pub label: &'static str,
    /// Known by its shape, not only by its randomness and the name beside it.
    pub known: bool,
}

struct Shape {
    prefix: &'static str,
    /// How many letters follow the prefix at least.
    least: usize,
    exact: bool,
    label: &'static str,
}

const fn shape(prefix: &'static str, least: usize, exact: bool, label: &'static str) -> Shape {
    Shape { prefix, least, exact, label }
}

const SHAPES: [Shape; 23] = [
    shape("AKIA", 16, true, "an AWS access key"),
    shape("ASIA", 16, true, "an AWS access key"),
    shape("ghp_", 36, true, "a GitHub token"),
    shape("gho_", 36, true, "a GitHub token"),
    shape("ghu_", 36, true, "a GitHub token"),
    shape("ghs_", 36, true, "a GitHub token"),
    shape("ghr_", 36, true, "a GitHub token"),
    shape("github_pat_", 40, false, "a GitHub token"),
    shape("glpat-", 20, false, "a GitLab token"),
    shape("sk-ant-", 24, false, "an Anthropic key"),
    shape("sk-", 32, false, "an API key"),
    shape("sk_live_", 20, false, "a live Stripe key"),
    shape("rk_live_", 20, false, "a live Stripe key"),
    shape("whsec_", 24, false, "a webhook secret"),
    shape("xoxb-", 20, false, "a Slack token"),
    shape("xoxp-", 20, false, "a Slack token"),
    shape("xoxa-", 20, false, "a Slack token"),
    shape("xoxs-", 20, false, "a Slack token"),
    shape("AIza", 35, true, "a Google API key"),
    shape("npm_", 36, true, "an npm token"),
    shape("hf_", 34, false, "a Hugging Face token"),
    shape("SG.", 40, false, "a SendGrid key"),
    shape("dop_v1_", 64, true, "a DigitalOcean token"),
];

const PLACEHOLDERS: [&str; 12] = [
    "example",
    "placeholder",
    "changeme",
    "change-me",
    "change_me",
    "your",
    "xxxx",
    "dummy",
    "0000000",
    "1234567",
    "redacted",
    "abcdef",
];

fn is_key_letter(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn placeholder(text: &str) -> bool {
    let text = text.to_lowercase();
    PLACEHOLDERS.iter().any(|word| text.contains(word))
}

/// Bits of surprise per letter.
fn entropy(text: &str) -> f32 {
    let mut counts = [0u32; 256];
    text.bytes().for_each(|byte| counts[usize::from(byte)] += 1);
    let total = text.len() as f32;
    counts
        .iter()
        .filter(|&&count| count > 0)
        .map(|&count| {
            let share = count as f32 / total;
            -share * share.log2()
        })
        .sum()
}

/// A value nobody types by hand: long, mixed and without order.
fn random(text: &str) -> bool {
    let letters = text.bytes().filter(u8::is_ascii_alphabetic).count();
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    let allowed = text.bytes().all(|byte| is_key_letter(byte) || matches!(byte, b'+' | b'/' | b'=' | b'.'));
    let uuid = text.len() == 36 && text.bytes().filter(|&byte| byte == b'-').count() == 4;
    let path = text.starts_with(['.', '/']) || text.matches('/').count() > 3;
    text.len() >= 20 && letters >= 4 && digits >= 3 && allowed && !uuid && !path && entropy(text) >= 3.4
}

/// Whether a name says its value is meant to stay private.
fn private_name(name: &str) -> bool {
    let words = segments(name);
    let has = |list: &[&str]| words.iter().any(|word| list.contains(&word.as_str()));
    if has(&["public", "hash", "checksum", "integrity", "digest"]) {
        return false;
    }
    if has(&["secret", "secrets", "token", "password", "passwd", "pwd", "passphrase", "credential", "credentials"])
        || has(&["apikey"])
    {
        return true;
    }
    let Some(at) = words.iter().position(|word| word == "key") else { return false };
    let kind = at.checked_sub(1).and_then(|at| words.get(at)).map_or("", String::as_str);
    !matches!(kind, "primary" | "foreign" | "cache" | "sort" | "query" | "partition" | "storage" | "object" | "i18n")
}

fn known(text: &str, out: &mut Vec<Secret>) {
    let bytes = text.as_bytes();
    for shape in &SHAPES {
        for (at, _) in text.match_indices(shape.prefix) {
            if at.checked_sub(1).is_some_and(|before| is_key_letter(bytes[before])) {
                continue;
            }
            let from = at + shape.prefix.len();
            let dots = shape.prefix == "SG.";
            let length =
                bytes[from..].iter().take_while(|&&byte| is_key_letter(byte) || (dots && byte == b'.')).count();
            let fits = if shape.exact { length == shape.least } else { length >= shape.least };
            let body = &text[from..from + length];
            // `sk-` also begins class names; a key has digits and no order.
            let plain = !body.bytes().any(|byte| byte.is_ascii_digit()) || entropy(body) < 2.8;
            if !fits || plain || placeholder(body) {
                continue;
            }
            out.push(Secret { range: at..from + length, label: shape.label, known: true });
        }
    }
    if let Some(at) = text.find("-----BEGIN ")
        && text[at..].contains("PRIVATE KEY")
    {
        out.push(Secret { range: at..text.len(), label: "a private key", known: true });
    }
    for (at, _) in text.match_indices("eyJ") {
        if at.checked_sub(1).is_some_and(|before| is_key_letter(bytes[before])) {
            continue;
        }
        let length = bytes[at..].iter().take_while(|&&byte| is_key_letter(byte) || byte == b'.').count();
        let token = &text[at..at + length];
        let parts: Vec<&str> = token.split('.').collect();
        if parts.len() == 3 && parts.iter().all(|part| part.len() >= 10) {
            out.push(Secret { range: at..at + length, label: "a signed token", known: true });
        }
    }
    in_address(text, out);
}

/// `scheme://name:password@host`
fn in_address(text: &str, out: &mut Vec<Secret>) {
    for (at, _) in text.match_indices("://") {
        let from = at + 3;
        let end = text[from..].find(['/', ' ', '"', '\'', '`', ')', '?']).map_or(text.len(), |end| from + end);
        let Some((login, host)) = text[from..end].rsplit_once('@') else { continue };
        let Some((name, password)) = login.split_once(':') else { continue };
        let usual = [name, "password", "postgres", "pass", "secret", "root", "admin", "test", "user", "pw"];
        let local = ["localhost", "127.0.0.1", "example", "db", "postgres"].iter().any(|near| host.starts_with(near));
        if password.len() < 6 || local || usual.contains(&password) || placeholder(password) {
            continue;
        }
        if password.contains(['$', '{', '<', '*', '%', '[']) {
            continue;
        }
        let start = from + name.len() + 1;
        out.push(Secret { range: start..start + password.len(), label: "a password in an address", known: true });
    }
}

/// `name = "value"`, `"name": "value"` and `NAME=value`.
fn beside_a_name(text: &str, out: &mut Vec<Secret>) {
    for (at, name) in names(text) {
        if !private_name(name) {
            continue;
        }
        let mut rest = text[at + name.len()..].trim_start_matches(['"', '\'', ']', ')']).trim_start();
        // A type may stand between the name and the value.
        if let Some(typed) = rest.strip_prefix(':')
            && let Some((kind, value)) = typed.split_once('=')
            && kind.bytes().all(|byte| byte.is_ascii_alphanumeric() || b" &'_".contains(&byte))
        {
            rest = value;
        }
        let value = rest.trim_start_matches([':', '=', '>', ' ']);
        if value.len() == rest.len() && !rest.starts_with(['"', '\'']) {
            continue;
        }
        let quoted = value.strip_prefix(['"', '\'', '`']);
        let value = quoted.unwrap_or(value);
        let end = value.find(['"', '\'', '`', ' ', ',', ';']).unwrap_or(value.len());
        // Without quotes only a file of settings holds a value; in code it would be a call or a name.
        if quoted.is_none() && end != value.trim_end().len() {
            continue;
        }
        let value = &value[..end];
        if random(value) && !placeholder(value) {
            let start = value.as_ptr() as usize - text.as_ptr() as usize;
            out.push(Secret { range: start..start + value.len(), label: "a secret", known: false });
        }
    }
}

/// The secrets in a line, first to last, without overlaps.
pub fn find(text: &str) -> Vec<Secret> {
    let mut out = Vec::new();
    known(text, &mut out);
    beside_a_name(text, &mut out);
    out.sort_by_key(|secret| (secret.range.start, !secret.known, std::cmp::Reverse(secret.range.end)));
    let mut end = 0;
    out.retain(|secret| {
        let clear = secret.range.start >= end;
        if clear {
            end = secret.range.end;
        }
        clear
    });
    out
}

/// The line with every secret cut down to its first letters.
pub fn mask(text: &str) -> String {
    // The lines of a key file have no name beside them.
    let body = text.trim();
    let key_letters = body.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='));
    if body.len() >= 40 && key_letters && entropy(body) >= 3.4 {
        return format!("{}{}", &body[..3], DOTS);
    }
    let mut out = String::with_capacity(text.len());
    let mut end = 0;
    for secret in find(text) {
        out.push_str(&text[end..secret.range.start]);
        end = secret.range.end;
        let whole = &text[secret.range];
        if whole.starts_with("-----BEGIN") {
            out.push_str("-----BEGIN PRIVATE KEY-----");
            continue;
        }
        let shown = if secret.known && !secret.label.contains("password") { 4 } else { 2 };
        out.extend(whole.chars().take(shown));
        out.push_str(DOTS);
    }
    out.push_str(&text[end..]);
    out
}

const DOTS: &str = "••••••••";

#[cfg(test)]
mod tests {
    use super::*;

    fn token(prefix: &str, length: usize) -> String {
        // Built here so that no scanner takes the tests for a leak.
        let body = "Q7r2Zk9Wm4Xv8Lp3Tn6Yb1Hc5Jd0Fg7Sa2Ke9Uw4Mi8Ro3Pt6Vq1Bx5Nz0Cl7Dy2Gh9";
        format!("{prefix}{}", &body[..length])
    }

    #[test]
    fn known_shapes_are_found_and_hidden() {
        let keys = [
            ["AKIA", "Z7HARBOR", "DEMO2345"].concat(),
            token("ghp_", 36),
            token("sk-ant-", 40),
            token("xoxb-", 30),
            token("AIza", 35),
        ];
        for key in keys {
            let line = format!("const a = \"{key}\";");
            assert_eq!(find(&line).len(), 1, "{line}");
            let masked = mask(&line);
            assert!(!masked.contains(&key[6..]), "{masked}");
            assert!(masked.starts_with(&format!("const a = \"{}", &key[..4])));
        }
        let pem = ["-----BEGIN RSA ", "PRIVATE KEY-----MIIEabc"].concat();
        assert_eq!(find(&pem)[0].label, "a private key");
        assert!(!mask(&pem).contains("MIIE"));
    }

    #[test]
    fn random_values_need_a_telling_name() {
        let value = token("", 32);
        for line in [
            format!("apiKey: \"{value}\","),
            format!("\"client_secret\": \"{value}\""),
            format!("SESSION_TOKEN={value}"),
            format!("const signingKey: string = '{value}';"),
        ] {
            assert_eq!(find(&line).len(), 1, "{line}");
            assert!(!mask(&line).contains(&value[3..]), "{line}");
        }
        for line in [
            format!("const asset = \"{value}\";"),
            format!("publicKey: \"{value}\""),
            format!("cacheKey: \"{value}\""),
            format!("const keyboard = \"{value}\""),
        ] {
            assert!(find(&line).is_empty(), "{line}");
        }
    }

    #[test]
    fn ordinary_lines_hold_no_secret() {
        for line in [
            "const SECRET = process.env.SESSION_SECRET ?? \"\";",
            "accessKeyId: \"<key>\",",
            "token: \"your-token-goes-here-123456\"",
            "const SESSION_TOKEN_NAME = \"harbor-session-token-name\";",
            "aws_key = \"AKIAIOSFODNN7EXAMPLE\"",
            "url = \"postgres://user:password@localhost:5432/app\"",
            "url = \"https://${user}:${password}@host.net/\"",
            "tokenId: \"123e4567-e89b-12d3-a456-426614174000\"",
            "class=\"sk-loading-indicator-with-a-rather-long-name\"",
            "readLegacyToken(legacyToken(\"user-1\"))",
            "import { token } from \"../../src/auth/v2/legacy-token-2024.ts\"",
        ] {
            assert!(find(line).is_empty(), "{line}");
            assert_eq!(mask(line), line);
        }
        assert_eq!(find("db = \"postgres://app:Hx92kfLq@db7.harbor.net/app\"").len(), 1);
    }
}
