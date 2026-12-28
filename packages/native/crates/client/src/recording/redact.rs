//! Takes private things out of text that is about to be shared: folders, names and secrets.
//! When in doubt it takes out more. It cannot know everything, so people still read the file.

use std::collections::BTreeMap;

use serde_json::Value;

pub const SECRET: &str = "[secret removed]";
const KEY_BLOCK: &str = "[private key removed]";

/// Words too common to be worth hiding when they happen to be someone's user name.
const COMMON: &[&str] = &[
    "admin",
    "administrator",
    "agent",
    "app",
    "assistant",
    "build",
    "code",
    "coder",
    "computer",
    "demo",
    "desktop",
    "dev",
    "developer",
    "docker",
    "file",
    "files",
    "git",
    "github",
    "guest",
    "home",
    "local",
    "localhost",
    "main",
    "node",
    "owner",
    "project",
    "public",
    "root",
    "runner",
    "server",
    "session",
    "shell",
    "system",
    "test",
    "text",
    "tool",
    "ubuntu",
    "user",
    "users",
    "windows",
    "work",
    "workspace",
];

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
    "xoxr-",
    "xoxs-",
    "xapp-",
    "AKIA",
    "ASIA",
    "AIza",
    "ya29.",
    "npm_",
    "pypi-",
    "hf_",
    "dop_v1_",
    "SG.",
    "shpat_",
    "shpss_",
    "lin_api_",
    "ntn_",
    "figd_",
    "gsk_",
    "r8_",
    "tvly-",
    "nvapi-",
    "xai-",
    "pplx-",
    "csk-",
    "dckr_pat_",
    "AGE-SECRET-KEY-",
    "eyJ",
    "oc_",
    "sbp_",
    "tskey-",
];

/// Words that make the name before `=` or `:` a secret on their own.
const STRONG: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "pwd",
    "secret",
    "secrets",
    "credential",
    "credentials",
    "apikey",
    "accesskey",
    "privatekey",
    "accesstoken",
    "authtoken",
    "authorization",
];
const STRONG_PAIRS: &[(&str, &str)] = &[
    ("api", "key"),
    ("access", "key"),
    ("private", "key"),
    ("signing", "key"),
    ("encryption", "key"),
    ("access", "token"),
    ("auth", "token"),
    ("refresh", "token"),
    ("bearer", "token"),
    ("api", "token"),
    ("id", "token"),
    ("bot", "token"),
];
/// Words that only say "secret" when the value also looks random.
const WEAK: &[&str] =
    &["key", "token", "auth", "cookie", "pass", "sid", "signature", "sig", "session", "nonce", "salt", "dsn"];
const TYPES: &[&str] = &[
    "string",
    "str",
    "boolean",
    "bool",
    "number",
    "int",
    "any",
    "null",
    "none",
    "undefined",
    "unknown",
    "true",
    "false",
    "text",
    "bytes",
    "required",
    "optional",
    "option",
    "varchar",
    "char",
    "never",
    "void",
];
const SCHEMES: &[&str] = &["bearer", "basic", "token", "digest"];

/// A folder whose real place should not show, and what to call it instead.
struct Place {
    segments: Vec<String>,
    neutral: Vec<String>,
    label: &'static str,
}

/// Whose computer the text comes from.
#[derive(Clone, Debug, Default)]
pub struct Owner {
    /// The home folder.
    pub home: Option<String>,
    pub user: Option<String>,
    pub computer: Option<String>,
}

impl Owner {
    /// The person running this app.
    pub fn current() -> Self {
        let read = |keys: &[&str]| keys.iter().find_map(|key| std::env::var(key).ok()).filter(|text| !text.is_empty());
        Self {
            home: dirs::home_dir().map(|home| home.display().to_string()),
            user: read(&["USERNAME", "USER", "LOGNAME"]),
            computer: read(&["COMPUTERNAME", "HOSTNAME", "HOST"]),
        }
    }
}

pub struct Redactor {
    places: Vec<Place>,
    names: Vec<(String, &'static str, &'static str)>,
    counts: BTreeMap<String, u32>,
}

impl Redactor {
    /// `folders` are project folders. The first becomes "project", the rest "project-2" and on.
    pub fn new(owner: &Owner, folders: &[String]) -> Self {
        let mut places: Vec<Place> = Vec::new();
        for folder in folders {
            let segments = segments(folder);
            // Hiding a drive or "/home" as a project would eat every path.
            if segments.len() < 2 || places.iter().any(|place| same(&place.segments, &segments)) {
                continue;
            }
            let name = if places.is_empty() { "project".to_owned() } else { format!("project-{}", places.len() + 1) };
            let mut neutral = vec!["demo".to_owned(), name];
            if is_drive(&segments[0]) {
                neutral.insert(0, "C:".to_owned());
            }
            places.push(Place { segments, neutral, label: "project folder" });
        }
        let home = owner.home.as_deref().map(segments).filter(|home| home.len() >= 2 || home == &["root"]);
        let mut names = Vec::new();
        if let Some(home) = home {
            if home.len() >= 2 {
                names.extend(home.last().cloned());
            }
            let neutral = match home.as_slice() {
                [drive, folder, ..] if is_drive(drive) => vec!["C:".to_owned(), folder.clone(), "user".to_owned()],
                [folder, _, ..] => vec![folder.clone(), "user".to_owned()],
                _ => vec!["home".to_owned(), "user".to_owned()],
            };
            places.push(Place { segments: home, neutral, label: "home folder" });
        }
        names.extend(owner.user.clone());
        // Tools that turn a path into a file name write "Ada Holt" as "Ada-Holt".
        let spaced: Vec<_> = names.iter().filter(|name| name.contains(' ')).cloned().collect();
        names.extend(spaced.iter().flat_map(|name| [name.replace(' ', "-"), name.replace(' ', "_")]));
        let mut names: Vec<_> = names.into_iter().map(|name| (name, "user", "user name")).collect();
        names.extend(owner.computer.clone().map(|name| (name, "computer", "computer name")));
        names.retain(|(name, ..)| name.chars().count() >= 3 && !COMMON.contains(&name.to_lowercase().as_str()));
        // A project inside the home folder has to be found before the home folder is.
        places.sort_by_key(|place| std::cmp::Reverse(place.segments.len()));
        Self { places, names, counts: BTreeMap::new() }
    }

    /// What was replaced so far, by kind.
    pub fn counts(&self) -> &BTreeMap<String, u32> {
        &self.counts
    }

    fn count(&mut self, label: &str) {
        *self.counts.entry(label.to_owned()).or_default() += 1;
    }

    pub fn text(&mut self, text: &str) -> String {
        let text = self.key_blocks(text);
        let text = self.links(&text);
        let text = self.tokens(&text);
        let text = self.assignments(&text);
        let text = self.paths(&text);
        let text = self.emails(&text);
        self.words(&text)
    }

    /// Every string inside `value`, keys of objects too.
    pub fn value(&mut self, value: Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.text(&text)),
            Value::Array(items) => Value::Array(items.into_iter().map(|item| self.value(item)).collect()),
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(key, value)| {
                        let value = match value {
                            Value::String(text) if is_secret(&key, &text, Given { quoted: true, env: false }) => {
                                self.count("secret");
                                Value::String(SECRET.to_owned())
                            }
                            value => self.value(value),
                        };
                        (self.text(&key), value)
                    })
                    .collect(),
            ),
            other => other,
        }
    }

    fn key_blocks(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("-----BEGIN ") {
            let head = &rest[start + 11..];
            let line = head.find("-----").map(|end| &head[..end]);
            if !line.is_some_and(|line| line.contains("PRIVATE KEY")) {
                out.push_str(&rest[..start + 11]);
                rest = head;
                continue;
            }
            out.push_str(&rest[..start]);
            out.push_str(KEY_BLOCK);
            self.count("private key");
            // A block cut short is taken out to the end of the text.
            rest = head.find("-----END ").map_or("", |end| {
                let tail = &head[end + 9..];
                tail.find("-----").map_or("", |close| &tail[close + 5..])
            });
        }
        out.push_str(rest);
        out
    }

    /// A user name and password inside a link.
    fn links(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("://") {
            let host = &rest[start + 3..];
            let end = host.find(|c: char| c.is_whitespace() || "/\"'`<>\\".contains(c)).unwrap_or(host.len());
            out.push_str(&rest[..start + 3]);
            rest = match host[..end].rfind('@') {
                Some(at) if host[..at].contains(':') => {
                    out.push_str(SECRET);
                    self.count("secret");
                    &host[at..]
                }
                _ => host,
            };
        }
        out.push_str(rest);
        out
    }

    /// Well-known key formats, and whatever follows "Bearer".
    fn tokens(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let before = text[..at].chars().next_back();
            let start = !before.is_some_and(|c| c.is_ascii_alphanumeric());
            let rest = &text[at..];
            if start && PREFIXES.iter().any(|prefix| rest.starts_with(prefix)) {
                let token = run(rest, |c| c.is_ascii_alphanumeric() || "_-.".contains(c)).trim_end_matches(['.', '-']);
                if looks_like_key(token) {
                    out.push_str(SECRET);
                    self.count("secret");
                    at += token.len();
                    continue;
                }
            }
            if start && starts_with_word(rest, "bearer") {
                let gap = run(&rest[6..], |c| c == ' ').len();
                let token = run(&rest[6 + gap..], |c| c.is_ascii_alphanumeric() || "-._~+/=".contains(c));
                if gap > 0 && token.len() >= 8 && (token.len() >= 24 || token.contains(|c: char| c.is_ascii_digit())) {
                    out.push_str(&rest[..6 + gap]);
                    out.push_str(SECRET);
                    self.count("secret");
                    at += 6 + gap + token.len();
                    continue;
                }
            }
            let Some(c) = rest.chars().next() else { break };
            out.push(c);
            at += c.len_utf8();
        }
        out
    }

    /// `NAME=value`, `name: "value"`, `--name value` and headers.
    fn assignments(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            let name = run(rest, |c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if name.is_empty() {
                let Some(c) = rest.chars().next() else { break };
                out.push(c);
                at += c.len_utf8();
                continue;
            }
            match secret_after(name, &rest[name.len()..]) {
                Some((from, to)) => {
                    out.push_str(&rest[..name.len() + from]);
                    out.push_str(SECRET);
                    self.count("secret");
                    at += name.len() + to;
                }
                None => {
                    out.push_str(name);
                    at += name.len();
                }
            }
        }
        out
    }

    fn paths(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let before = text[..at].chars().next_back();
            let start = !before.is_some_and(|c| c.is_alphanumeric() || "._-".contains(c));
            if start && let Some((end, neutral, label)) = self.place_at(text, at) {
                out.push_str(&neutral);
                self.count(label);
                at = end;
                continue;
            }
            let Some(c) = text[at..].chars().next() else { break };
            out.push(c);
            at += c.len_utf8();
        }
        out
    }

    fn place_at(&self, text: &str, at: usize) -> Option<(usize, String, &'static str)> {
        for place in &self.places {
            if let Some((end, lead, gap)) = match_path(text, at, &place.segments) {
                let lead = if is_drive(&place.neutral[0]) { "" } else { lead };
                return Some((end, format!("{lead}{}", place.neutral.join(gap)), place.label));
            }
        }
        someone_home(text, at)
    }

    fn emails(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut done = 0;
        for (at, _) in text.match_indices('@') {
            if at < done {
                continue;
            }
            let name = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
            let head = &text[done..at];
            let from = done
                + head.rfind(|c| !name(c)).map_or(0, |ix| ix + head[ix..].chars().next().map_or(1, char::len_utf8));
            let domain =
                run(&text[at + 1..], |c| c.is_ascii_alphanumeric() || ".-".contains(c)).trim_end_matches(['.', '-']);
            let end = domain.rsplit_once('.').map_or("", |(_, end)| end);
            let file = ["png", "jpg", "jpeg", "svg", "webp", "gif", "js", "ts", "css", "json"].contains(&end);
            let real = end.len() >= 2 && end.chars().all(|c| c.is_ascii_alphabetic()) && !file;
            if from == at || !real || &text[from..at] == "git" || domain == "example.com" {
                continue;
            }
            out.push_str(&text[done..from]);
            out.push_str("name@example.com");
            self.count("email address");
            done = at + 1 + domain.len();
        }
        out.push_str(&text[done..]);
        out
    }

    fn words(&mut self, text: &str) -> String {
        let mut text = text.to_owned();
        for ix in 0..self.names.len() {
            let (name, neutral, label) = self.names[ix].clone();
            let mut out = String::with_capacity(text.len());
            let mut at = 0;
            while at < text.len() {
                let before = text[..at].chars().next_back();
                if !before.is_some_and(char::is_alphanumeric)
                    && let Some(end) = eat(&text, at, &name)
                    && !text[end..].chars().next().is_some_and(char::is_alphanumeric)
                {
                    out.push_str(neutral);
                    self.count(label);
                    at = end;
                    continue;
                }
                let Some(c) = text[at..].chars().next() else { break };
                out.push(c);
                at += c.len_utf8();
            }
            text = out;
        }
        text
    }
}

fn run(text: &str, keep: impl Fn(char) -> bool) -> &str {
    &text[..text.find(|c| !keep(c)).unwrap_or(text.len())]
}

fn starts_with_word(text: &str, word: &str) -> bool {
    text.get(..word.len()).is_some_and(|head| head.eq_ignore_ascii_case(word))
}

fn segments(path: &str) -> Vec<String> {
    path.split(['/', '\\']).filter(|part| !part.is_empty() && *part != "?").map(str::to_owned).collect()
}

fn same(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.to_lowercase() == b.to_lowercase())
}

fn is_drive(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// The character at `at` and where the next one starts, reading `%5C` as the character it stands for.
fn letter(text: &str, at: usize) -> Option<(char, usize)> {
    let c = text[at..].chars().next()?;
    if c == '%'
        && let Some(code) = text.get(at + 1..at + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok())
        && code.is_ascii()
    {
        return Some((char::from(code), at + 3));
    }
    Some((c, at + c.len_utf8()))
}

/// Past `word` in any case, or None when something else stands there.
fn eat(text: &str, mut at: usize, word: &str) -> Option<usize> {
    for want in word.chars() {
        let (c, next) = letter(text, at)?;
        if c != want && !c.to_lowercase().eq(want.to_lowercase()) {
            return None;
        }
        at = next;
    }
    Some(at)
}

/// Past one or more slashes of either kind, as they appear in paths, escaped text and links.
fn slash(text: &str, at: usize) -> Option<usize> {
    let mut end = at;
    while let Some((c, next)) = letter(text, end).filter(|(c, _)| matches!(c, '/' | '\\')) {
        let _ = c;
        end = next;
    }
    (end > at).then_some(end)
}

/// Where a path that starts at `at` ends, with the slashes before it and between its parts.
fn match_path<'a>(text: &'a str, at: usize, segments: &[String]) -> Option<(usize, &'a str, &'a str)> {
    let (first, rest) = segments.split_first()?;
    let (mut lead, mut gap) = ("", "/");
    let mut end;
    if is_drive(first) {
        end = eat(text, at, first).or_else(|| {
            // Git Bash writes /c/ and Linux on Windows writes /mnt/c/.
            let start = slash(text, at)?;
            let start = eat(text, start, "mnt").and_then(|next| slash(text, next)).unwrap_or(start);
            eat(text, start, &first[..1]).filter(|&next| slash(text, next).is_some())
        })?;
    } else {
        let next = slash(text, at)?;
        lead = &text[at..next];
        end = eat(text, next, first)?;
    }
    for segment in rest {
        let next = slash(text, end)?;
        gap = &text[end..next];
        end = eat(text, next, segment)?;
    }
    // "/work/app" is not the start of "/work/app-two".
    let longer = text[end..].chars().next().is_some_and(|c| c.is_alphanumeric() || "_-".contains(c));
    (!longer).then_some((end, lead, gap))
}

/// Any other person's home folder, such as one from a log made elsewhere.
fn someone_home(text: &str, at: usize) -> Option<(usize, String, &'static str)> {
    let drive = text[at..].starts_with(|c: char| c.is_ascii_alphabetic()) && text[at + 1..].starts_with(':');
    let first = slash(text, if drive { at + 2 } else { at })?;
    let mount = ["mnt", "c"].iter().try_fold(first, |at, part| slash(text, eat(text, at, part)?));
    let from = mount.or_else(|| slash(text, eat(text, first, "c")?)).unwrap_or(first);
    let exact = |word: &str| text[from..].starts_with(word).then_some(from + word.len());
    let end = if drive || from != first { eat(text, from, "users") } else { exact("Users").or_else(|| exact("home")) }?;
    let name_at = slash(text, end)?;
    let name = run(&text[name_at..], |c| c.is_alphanumeric() || "._-~".contains(c)).trim_end_matches('.');
    if name.is_empty() || ["user", "public", "shared", "default"].contains(&name.to_lowercase().as_str()) {
        return None;
    }
    Some((name_at + name.len(), format!("{}user", &text[at..name_at]), "home folder"))
}

fn looks_like_key(token: &str) -> bool {
    if token.starts_with("eyJ") {
        return token.len() >= 20 && token.contains('.');
    }
    let random = token.contains(|c: char| c.is_ascii_digit()) || token[2..].contains(|c: char| c.is_ascii_uppercase());
    let long = token.split(['-', '_', '.']).any(|part| part.len() >= 16);
    token.len() >= 16 && (random || long)
}

/// How the value was written.
#[derive(Clone, Copy)]
struct Given {
    quoted: bool,
    /// As in an environment file: capitals, and no space around the equals sign.
    env: bool,
}

/// Where the secret after `name` starts and ends, counted from the end of the name.
fn secret_after(name: &str, rest: &str) -> Option<(usize, usize)> {
    let flag = name.starts_with("--");
    let bare = name.trim_matches('-');
    let escaped = |at: usize| at + run(&rest[at..], |c| c == '\\').len();
    if (flag || name == "-u") && rest.starts_with(' ') {
        let value = run(&rest[1..], |c| !c.is_whitespace());
        let login = (name == "-u" || bare == "user") && value.contains(':');
        let named =
            !value.starts_with(['-', '$']) && value.len() >= 3 && matches!(rank(bare), Some(Rank::Strong | Rank::Weak));
        let plain = value != SECRET.split(' ').next().unwrap_or_default();
        return (plain && (login || named)).then_some((1, 1 + value.len()));
    }
    let mut at = 0;
    let quote = escaped(at);
    if rest[quote..].starts_with(['"', '\'']) {
        at = quote + 1;
    }
    let spaces = run(&rest[at..], |c| c == ' ').len();
    at += spaces;
    let after = &rest[at..];
    let colon = after.starts_with(':') && !after.starts_with("::");
    let equals = after.starts_with('=') && !after.starts_with("==");
    if !(colon || equals) || spaces > 3 {
        return None;
    }
    at += if after.starts_with(":=") || after.starts_with("=>") { 2 } else { 1 };
    let gap = run(&rest[at..], |c| c == ' ' || c == '\t').len();
    at += gap;
    let mut open = escaped(at);
    let mark = rest[open..].chars().next().filter(|c| "\"'`".contains(*c));
    let quoted = mark.is_some();
    match mark {
        Some(_) => open += 1,
        None => open = at,
    }
    // "Authorization: Basic abc" keeps the word Basic.
    let word = run(&rest[open..], |c| c.is_ascii_alphabetic());
    if SCHEMES.contains(&word.to_lowercase().as_str()) && rest[open + word.len()..].starts_with(' ') {
        open += word.len() + 1;
    }
    let value = &rest[open..];
    let header = colon && ["cookie", "set-cookie", "authorization"].contains(&bare.to_lowercase().as_str());
    let end = match mark {
        Some(mark) => value.find([mark, '\n', '\r']).map_or(value.len(), |end| {
            // The backslash belongs to the quote after it.
            value[..end].trim_end_matches('\\').len()
        }),
        None if header => value.find(['"', '\'', '\n', '\r', '\\']).unwrap_or(value.len()),
        None => value.find(|c: char| c.is_whitespace() || "\"'`,;)}]&<>\\".contains(c)).unwrap_or(value.len()),
    };
    let value = &value[..end];
    let capitals = bare.len() >= 3 && !bare.contains(|c: char| c.is_ascii_lowercase() || c == '-');
    let env = capitals && !quoted && (colon || (spaces == 0 && gap == 0));
    let env = env || capitals && quoted && spaces == 0 && gap == 0;
    if header && value.contains('=') && !value.starts_with('[') {
        return Some((open, open + end));
    }
    is_secret(bare, value, Given { quoted, env }).then_some((open, open + end))
}

#[derive(Clone, Copy, PartialEq)]
enum Rank {
    Strong,
    Weak,
}

fn rank(name: &str) -> Option<Rank> {
    let mut words: Vec<String> = vec![String::new()];
    let mut lower = false;
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() || (c.is_ascii_uppercase() && lower) {
            words.push(String::new());
        }
        lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        if c.is_ascii_alphanumeric()
            && let Some(word) = words.last_mut()
        {
            word.push(c.to_ascii_lowercase());
        }
    }
    words.retain(|word| !word.is_empty());
    let pair = |pair: &[String]| STRONG_PAIRS.contains(&(pair[0].as_str(), pair[1].as_str()));
    if words.iter().any(|word| STRONG.contains(&word.as_str())) || words.windows(2).any(pair) {
        return Some(Rank::Strong);
    }
    words.last().is_some_and(|word| WEAK.contains(&word.as_str())).then_some(Rank::Weak)
}

fn is_secret(name: &str, value: &str, given: Given) -> bool {
    let Some(rank) = rank(name) else { return false };
    let refers = ["$", "process.env", "import.meta", "os.environ", "os.getenv", "env.", "env::", "[secret", "***", "<"];
    if value.len() < 3 || refers.iter().any(|start| value.starts_with(start)) {
        return false;
    }
    if given.env && !value.ends_with('(') && !TYPES.contains(&value.to_lowercase().as_str()) {
        return true;
    }
    if rank == Rank::Weak {
        let digits = value.contains(|c: char| c.is_ascii_digit());
        let letters = value.contains(|c: char| c.is_ascii_alphabetic());
        let plain = value.chars().all(|c| c.is_ascii_alphanumeric() || "+/=_-.%".contains(c));
        let long = value.split(['-', '_', '.']).any(|part| part.len() >= 12);
        return value.len() >= 16 && plain && letters && digits && long;
    }
    if given.quoted {
        return true;
    }
    let code = value.contains(['.', '(', '[', '{', '|']) && !value.contains(|c: char| c.is_ascii_digit());
    !code && !TYPES.contains(&value.trim_end_matches(['?', '!']).to_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn windows() -> Redactor {
        let owner = Owner {
            home: Some(r"C:\Users\Maren Holt".into()),
            user: Some("mholt".into()),
            computer: Some("HOLT-DESK".into()),
        };
        Redactor::new(&owner, &[r"C:\Users\Maren Holt\code\harbor".into(), r"D:\trees\harbor-race".into()])
    }

    fn linux() -> Redactor {
        let owner = Owner { home: Some("/home/maren".into()), user: Some("maren".into()), computer: None };
        Redactor::new(&owner, &["/home/maren/harbor".into()])
    }

    #[test]
    fn project_folders_in_every_spelling() {
        let cases = [
            (r"C:\Users\Maren Holt\code\harbor\src\a.ts", r"C:\demo\project\src\a.ts"),
            (r"c:\users\maren holt\code\HARBOR", r"C:\demo\project"),
            ("C:/Users/Maren Holt/code/harbor/src", "C:/demo/project/src"),
            (r#"{"path":"C:\\Users\\Maren Holt\\code\\harbor\\a"}"#, r#"{"path":"C:\\demo\\project\\a"}"#),
            ("/c/Users/Maren Holt/code/harbor/a", "C:/demo/project/a"),
            ("/mnt/c/Users/Maren Holt/code/harbor/a", "C:/demo/project/a"),
            ("file:///C:/Users/Maren%20Holt/code/harbor/a", "file:///C:/demo/project/a"),
            ("C%3A%5CUsers%5CMaren%20Holt%5Ccode%5Charbor", "C:%5Cdemo%5Cproject"),
            (r"D:\trees\harbor-race\x", r"C:\demo\project-2\x"),
        ];
        for (text, wanted) in cases {
            assert_eq!(windows().text(text), wanted, "{text}");
        }
        assert_eq!(linux().text("cd /home/maren/harbor && ls"), "cd /demo/project && ls");
        assert_eq!(linux().text("in /home/maren/harbor."), "in /demo/project.");
        assert_eq!(linux().text("file:///home/maren/harbor/a"), "file:///demo/project/a");
    }

    #[test]
    fn a_longer_folder_name_is_not_the_project_but_still_hides_its_owner() {
        assert_eq!(linux().text("/home/maren/harbor-two/a"), "/home/user/harbor-two/a");
        assert_eq!(windows().text(r"C:\Users\Maren Holt\code\harbor2"), r"C:\Users\user\code\harbor2");
    }

    #[test]
    fn home_folders_of_anyone() {
        assert_eq!(windows().text(r"C:\Users\Maren Holt\.ssh\config"), r"C:\Users\user\.ssh\config");
        assert_eq!(windows().text(r"C:\Users\jonas\x"), r"C:\Users\user\x");
        assert_eq!(windows().text("/Users/jonas/x and /home/ada/y"), "/Users/user/x and /home/user/y");
        assert_eq!(windows().text(r"C:\Users\MAREN~1\AppData"), r"C:\Users\user\AppData");
        assert_eq!(windows().text("/mnt/c/Users/jonas/x"), "/mnt/c/Users/user/x");
        assert_eq!(linux().text("src/pages/home/index.tsx"), "src/pages/home/index.tsx");
        assert_eq!(linux().text("GET https://x.dev/users/42"), "GET https://x.dev/users/42");
        assert_eq!(windows().text(r"C:\Users\Public\x"), r"C:\Users\Public\x");
    }

    #[test]
    fn names_go_only_as_whole_words() {
        assert_eq!(windows().text("by mholt on holt-desk, not mholtz"), "by user on computer, not mholtz");
        assert_eq!(windows().text("Maren Holt wrote it"), "user wrote it");
        assert_eq!(windows().text("C--Users-Maren-Holt-code"), "C--Users-user-code");
        assert_eq!(linux().text("-home-maren-harbor marena"), "-home-user-harbor marena");
        let owner = Owner { home: Some("/home/test".into()), user: Some("test".into()), computer: Some("pc".into()) };
        let mut common = Redactor::new(&owner, &[]);
        assert_eq!(common.text("bun test on pc in /home/test/x"), "bun test on pc in /home/user/x");
    }

    #[test]
    fn known_key_formats() {
        let keys = [
            "sk-ant-api03-AbCdEf0123456789-xyz",
            "sk-abcdefghijklmnopqrstuvwxyz",
            "sk-proj-9aZ8bY7cX6dW5eV4",
            "sk_live_51H8abcdEFGH1234",
            "ghp_16C7e42F292c6912E7710c838347Ae178B4a",
            "github_pat_11ABCDEFG0abcdefghij_KLMNOP",
            "gho_16C7e42F292c6912E7710c838347Ae178B4a",
            "xoxb-123456789012-abcdefABCDEF",
            "AKIAIOSFODNN7EXAMPLE",
            "AIzaSyA1234567890abcdefghijklmnopqrstu",
            "npm_abcdefghij0123456789ABCDEFGHIJ012345",
            "hf_abcdefghijKLMNOPQRST",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.dBjftJeZ4CVP",
        ];
        for key in keys {
            for text in [
                key.to_owned(),
                format!("use {key}."),
                format!("\"{key}\""),
                format!("x={key}&y=1"),
                format!("({key})"),
            ] {
                let done = linux().text(&text);
                assert!(!done.contains(key) && !done.contains(&key[6..]), "{text} became {done}");
                assert!(done.contains(SECRET), "{text} became {done}");
            }
        }
        for text in
            ["sk-learn", "task-force-one", "a sk-loading-circle", "npm_config", "disk-utility-2024-report-final"]
        {
            assert_eq!(linux().text(text), text);
        }
    }

    #[test]
    fn bearer_tokens_and_headers() {
        let hidden = [
            "Authorization: Bearer abc123def456",
            "authorization: bearer 0123456789abcdef",
            "-H 'Authorization: Basic dXNlcjpwYXNzd29yZA=='",
            "Authorization: token abc123def456",
            "Cookie: sid=abc123def456; theme=dark",
            "Set-Cookie: harbor=abc123def456; Path=/",
        ];
        for text in hidden {
            let done = linux().text(text);
            assert!(done.contains(SECRET), "{text} became {done}");
            assert!(
                !done.contains("abc123def456") && !done.contains("dXNlcj") && !done.contains("0123456789"),
                "{done}"
            );
        }
        assert_eq!(linux().text("Bearer tokens are sent in a header"), "Bearer tokens are sent in a header");
    }

    #[test]
    fn environment_files_and_settings() {
        let hidden = [
            "DB_PASSWORD=hunter2",
            "export OPENAI_KEY=whatever",
            "STRIPE_SECRET=\"two words\"",
            "GITHUB_TOKEN: plainvalue",
            "AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCY",
            "$env:API_KEY=\"abcdef\"",
            "password: \"hunter2\"",
            "password = 'hunter2'",
            "{\"apiKey\":\"abcdef\"}",
            "{\\\"client_secret\\\":\\\"abcdef\\\"}",
            "clientSecret: 'abcdef'",
            "https://x.dev/cb?access_token=abcdef&ok=1",
            "curl -u maren:hunter2 https://x.dev",
            "tool --password hunter2 run",
            "postgres://maren:hunter2@db.internal/harbor",
            "key=9f86d081884c7d659a2feaa0c55ad015",
            "token=\"dGhpcyBpcyBhIHNlY3JldCB2YWx1ZTE\"",
        ];
        for text in hidden {
            let done = linux().text(text);
            assert!(done.contains(SECRET), "{text} became {done}");
            for value in ["hunter2", "whatever", "two words", "plainvalue", "wJalr", "abcdef", "9f86d0", "dGhpc"] {
                assert!(!done.contains(value), "{text} became {done}");
            }
        }
        assert_eq!(linux().text("A_TOKEN=abc\nB=2"), format!("A_TOKEN={SECRET}\nB=2"));
        assert_eq!(
            linux().text("https://x.dev/cb?access_token=abcdef&ok=1"),
            format!("https://x.dev/cb?access_token={SECRET}&ok=1")
        );
        assert_eq!(
            linux().text("{\\\"client_secret\\\":\\\"abcdef\\\"}"),
            format!("{{\\\"client_secret\\\":\\\"{SECRET}\\\"}}")
        );
    }

    #[test]
    fn ordinary_code_stays() {
        let kept = [
            "password: string",
            "function login(email: string, password: string): Promise<User>",
            "const token = readToken(req)",
            "if (password == other) return",
            "key: \"fallback\"",
            "MAX_TOKENS=4096",
            "API_KEY=$API_KEY",
            "apiKey: process.env.API_KEY",
            "export const SESSION_COOKIE = \"harbor-session\";",
            "for (const key of keys) {}",
            "commit 9f86d081884c7d659a2feaa0c55ad015",
            "the public key is stored: see below",
            "std::string token",
            "git@github.com:harbor/web.git",
            "import x from \"@scope/pkg\"; logo@2x.png",
        ];
        for text in kept {
            assert_eq!(linux().text(text), text);
        }
    }

    #[test]
    fn private_key_blocks_even_when_cut_short() {
        let block = "a\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNz\nabc\n-----END OPENSSH PRIVATE KEY-----\nz";
        assert_eq!(linux().text(block), format!("a\n{KEY_BLOCK}\nz"));
        assert_eq!(linux().text("-----BEGIN PRIVATE KEY-----\nMIIE"), KEY_BLOCK);
        let public = "-----BEGIN PUBLIC KEY-----\nabc\n-----END PUBLIC KEY-----";
        assert_eq!(linux().text(public), public);
    }

    #[test]
    fn email_addresses() {
        assert_eq!(linux().text("mail Ada.L+x@mail.harbor.dev."), "mail name@example.com.");
        assert_eq!(linux().text("å@b.de é maren@harbor.dev"), "å@b.de é name@example.com");
        assert_eq!(linux().text("me@example.com"), "me@example.com");
    }

    #[test]
    fn json_is_cleaned_all_the_way_down() {
        let mut redactor = linux();
        let done = redactor.value(json!({
            "/home/maren/harbor/a.ts": {"password": "hunter2", "list": ["ghp_16C7e42F292c6912E7710c838347Ae178B4a", 4]},
            "accessToken": "short",
            "key": "fallback",
        }));
        assert_eq!(
            done,
            json!({
                "/demo/project/a.ts": {"password": SECRET, "list": [SECRET, 4]},
                "accessToken": SECRET,
                "key": "fallback",
            })
        );
        assert_eq!(redactor.counts()["secret"], 3);
        assert_eq!(redactor.counts()["project folder"], 1);
    }

    #[test]
    fn cleaning_twice_changes_nothing_more() {
        let text = "DB_PASSWORD=hunter2 at /home/maren/harbor by maren@harbor.dev, Authorization: Bearer abc123def456 --token abcd -u a:b https://a:b@c.d";
        let once = linux().text(text);
        let mut again = linux();
        assert_eq!(again.text(&once), once);
    }

    #[test]
    fn odd_text_does_not_break_it() {
        for text in [
            "",
            "=",
            "password=",
            "password:\"",
            "%",
            "%5",
            "@",
            "é=ü",
            "C:",
            "/",
            "\\\\",
            "sk-",
            "Bearer ",
            "-u ",
            "--",
            "://",
            "-----BEGIN ",
            "Users/",
            "/home/",
            "ß://ü:ö@",
            "token=é",
            "日本語 password: 日本語",
        ] {
            linux().text(text);
            windows().text(text);
        }
    }
}
