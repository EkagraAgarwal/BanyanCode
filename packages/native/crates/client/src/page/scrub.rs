//! Takes out what should not leave this computer: home folders, the user's name and obvious secrets.
//!
//! This is a safety net made of simple patterns. It cannot recognise every secret.

use std::cell::Cell;

pub const HIDDEN: &str = "[hidden]";

/// Who the page must not name.
#[derive(Clone, Debug, Default)]
pub struct Owner {
    pub home: Option<String>,
    pub user: Option<String>,
}

pub struct Scrub {
    /// Folders and what stands in for them, longest first.
    folders: Vec<(String, String)>,
    user: Option<Vec<char>>,
    hidden: Cell<usize>,
}

/// Account names that say nothing about a person, or that are common words.
const NOBODY: &[&str] =
    &["user", "root", "admin", "administrator", "guest", "runner", "ubuntu", "test", "demo", "home", "dev", "default"];

/// Beginnings of well-known keys, and how much must follow before it looks like one.
const KEYS: &[(&str, usize)] = &[
    ("sk-", 16),
    ("sk_live_", 10),
    ("sk_test_", 10),
    ("rk_live_", 10),
    ("pk_live_", 10),
    ("whsec_", 16),
    ("ghp_", 20),
    ("gho_", 20),
    ("ghu_", 20),
    ("ghs_", 20),
    ("ghr_", 20),
    ("github_pat_", 20),
    ("glpat-", 16),
    ("xoxa-", 10),
    ("xoxb-", 10),
    ("xoxp-", 10),
    ("xoxr-", 10),
    ("xoxs-", 10),
    ("xapp-", 10),
    ("AKIA", 16),
    ("ASIA", 16),
    ("AIza", 30),
    ("npm_", 30),
    ("hf_", 20),
    ("pypi-", 30),
    ("dop_v1_", 30),
    ("SG.", 30),
    ("gsk_", 20),
    ("xai-", 20),
];

/// Parts of a name whose value is a secret.
const SECRET_NAMES: &[&str] = &[
    "secret", "password", "passwd", "passphrase", "api_key", "apikey", "api-key", "access_key", "accesskey",
    "access-key", "private_key", "privatekey", "private-key", "credential",
];

/// Values that name a secret instead of being one.
const REFERENCES: &[&str] =
    &["$", "<", "{", "[", "%", "process.env", "import.meta", "os.environ", "env.", "env(", "...", "***"];

impl Scrub {
    /// `folders` are the project folders and the short names that replace them.
    pub fn new(owner: &Owner, folders: impl IntoIterator<Item = (String, String)>) -> Self {
        let home = owner.home.as_deref().map(|home| home.trim_end_matches(['/', '\\'])).filter(|home| home.len() > 1);
        let mut folders: Vec<(String, String)> = folders
            .into_iter()
            .map(|(folder, name)| (folder.trim_end_matches(['/', '\\']).to_owned(), name))
            .filter(|(folder, _)| folder.len() > 3 && Some(folder.as_str()) != home)
            .chain(home.map(|home| (home.to_owned(), "~".to_owned())))
            .collect();
        folders.sort_by_key(|(folder, _)| std::cmp::Reverse(folder.len()));
        let user = owner
            .user
            .as_deref()
            .map(str::trim)
            .filter(|user| user.chars().count() >= 3 && !NOBODY.contains(&user.to_lowercase().as_str()))
            .map(|user| user.chars().collect());
        Self { folders, user, hidden: Cell::new(0) }
    }

    /// How many things that looked like a secret or an e-mail address were masked so far.
    pub fn hidden(&self) -> usize {
        self.hidden.get()
    }

    pub fn clean(&self, text: &str) -> String {
        let text = self.blocks(text);
        let text = self.paths(&text);
        let text = self.names(&text);
        self.secrets(&text)
    }

    fn mask(&self, out: &mut String) {
        self.hidden.set(self.hidden.get() + 1);
        out.push_str(HIDDEN);
    }

    /// Private keys span lines, so they go first.
    fn blocks(&self, text: &str) -> String {
        const BEGIN: &str = "-----BEGIN ";
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find(BEGIN) {
            let block = &rest[start..];
            let label = block.lines().next().unwrap_or_default();
            out.push_str(&rest[..start]);
            if !label.contains("PRIVATE KEY") {
                out.push_str(BEGIN);
                rest = &block[BEGIN.len()..];
                continue;
            }
            self.mask(&mut out);
            let end = block.find("-----END ").and_then(|end| {
                let after = end + "-----END ".len();
                block[after..].find("-----").map(|close| after + close + 5)
            });
            rest = &block[end.unwrap_or(block.len())..];
        }
        out.push_str(rest);
        out
    }

    fn paths(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut ix = 0;
        while let Some(c) = text[ix..].chars().next() {
            let rest = &text[ix..];
            let known = self.folders.iter().find_map(|(folder, name)| Some((starts_with_path(rest, folder)?, name)));
            if let Some((used, name)) = known {
                out.push_str(name);
                ix += used;
                continue;
            }
            if let Some(used) = somebodys_home(rest, &out) {
                drop_drive(&mut out);
                out.push('~');
                ix += used;
                continue;
            }
            out.push(c);
            ix += c.len_utf8();
        }
        out
    }

    fn names(&self, text: &str) -> String {
        let Some(user) = &self.user else { return text.to_owned() };
        let mut out = String::with_capacity(text.len());
        let mut ix = 0;
        let mut before = ' ';
        while let Some(c) = text[ix..].chars().next() {
            if !before.is_alphanumeric()
                && let Some(used) = starts_with_name(&text[ix..], user)
            {
                out.push_str("user");
                before = 'r';
                ix += used;
                continue;
            }
            out.push(c);
            before = c;
            ix += c.len_utf8();
        }
        out
    }

    fn secrets(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut ix = 0;
        let mut before = ' ';
        while let Some(c) = text[ix..].chars().next() {
            let rest = &text[ix..];
            let found = if rest.starts_with("://") {
                login_in_url(rest)
            } else if before.is_alphanumeric() || before == '_' {
                None
            } else {
                key(rest).or_else(|| bearer(rest)).or_else(|| assignment(rest, before)).or_else(|| email(rest))
            };
            if let Some((keep, used)) = found {
                out.push_str(&rest[..keep]);
                self.mask(&mut out);
                ix += used;
                before = 'x';
                continue;
            }
            out.push(c);
            before = c;
            ix += c.len_utf8();
        }
        out
    }
}

fn is_separator(c: char) -> bool {
    matches!(c, '/' | '\\')
}

/// Bytes of `text` that spell this folder in any case, with either slash, or with the doubled
/// backslashes of a JSON string.
fn starts_with_path(text: &str, folder: &str) -> Option<usize> {
    let mut used = 0;
    for wanted in folder.chars() {
        let rest = &text[used..];
        let found = rest.chars().next()?;
        let same = found == wanted || found.eq_ignore_ascii_case(&wanted) || (is_separator(found) && is_separator(wanted));
        if !same {
            return None;
        }
        used += found.len_utf8();
        if found == '\\' && rest[1..].starts_with('\\') {
            used += 1;
        }
    }
    let next = text[used..].chars().next();
    next.is_none_or(|c| !(c.is_alphanumeric() || c == '-' || c == '_')).then_some(used)
}

/// The home folder of anyone, on any system, since a session may come from another computer.
fn somebodys_home(rest: &str, before: &str) -> Option<usize> {
    let slash = if rest.starts_with("\\\\") { 2 } else { rest.starts_with(is_separator).then_some(1)? };
    let on_drive = has_drive(before);
    if !on_drive && before.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '/' | '~')) {
        return None;
    }
    let windows = rest.starts_with('\\');
    let after = &rest[slash..];
    let parent = ["Users", "home", "Documents and Settings"].into_iter().find(|parent| {
        let start = after.get(..parent.len());
        if windows || on_drive { start.is_some_and(|s| s.eq_ignore_ascii_case(parent)) } else { start == Some(*parent) }
    })?;
    let after = &after[parent.len()..];
    let gap = if after.starts_with("\\\\") { 2 } else { after.starts_with(is_separator).then_some(1)? };
    let name = &after[gap..];
    let ends = |c: char| is_separator(c) || c.is_whitespace() || "\"'`:;,|<>()[]{}*?$".contains(c);
    let mut length = name.find(ends).unwrap_or(name.len());
    // A Windows account name may hold spaces; it does when a backslash follows on the same path.
    if windows
        && name[length..].starts_with(' ')
        && let Some(end) = name.find('\\')
        && name[..end].chars().count() <= 40
        && name[..end].chars().all(|c| c.is_alphanumeric() || " .-_".contains(c))
    {
        length = end;
    }
    let shared = ["public", "shared", "default"].iter().any(|known| name[..length].eq_ignore_ascii_case(known));
    (length > 0 && !shared).then_some(slash + parent.len() + gap + length)
}

fn is_drive(text: &str) -> bool {
    let mut end = text.chars().rev();
    let (last, letter, before) = (end.next(), end.next(), end.next());
    let alone = before.is_none_or(|c| !c.is_alphanumeric());
    last == Some(':') && letter.is_some_and(|c| c.is_ascii_alphabetic()) && alone
}

/// `/c`, the way Git Bash and WSL write a drive.
fn is_mounted_drive(text: &str) -> bool {
    let mut end = text.chars().rev();
    end.next().is_some_and(|c| c.is_ascii_alphabetic()) && end.next() == Some('/')
}

fn has_drive(text: &str) -> bool {
    is_drive(text) || is_mounted_drive(text)
}

fn drop_drive(out: &mut String) {
    if has_drive(out) {
        out.truncate(out.len() - 2);
        if out.ends_with("/mnt") {
            out.truncate(out.len() - 4);
        }
    }
}

fn starts_with_name(text: &str, name: &[char]) -> Option<usize> {
    let mut chars = text.char_indices();
    for wanted in name {
        let (_, found) = chars.next()?;
        if found != *wanted && !found.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
    }
    match chars.next() {
        Some((_, next)) if next.is_alphanumeric() => None,
        Some((end, _)) => Some(end),
        None => Some(text.len()),
    }
}

fn run(text: &str, belongs: impl Fn(char) -> bool) -> usize {
    text.find(|c| !belongs(c)).unwrap_or(text.len())
}

/// What to keep in front of the mask, and how much of the text it all takes.
type Found = Option<(usize, usize)>;

fn key(rest: &str) -> Found {
    let token = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let known = KEYS.iter().find_map(|(start, least)| {
        let body = rest.strip_prefix(start)?;
        let length = run(body, token);
        let body = &body[..length];
        let random = body.bytes().any(|b| b.is_ascii_digit()) || body.bytes().any(|b| b.is_ascii_uppercase());
        (length >= *least && random).then_some(start.len() + length)
    });
    let signed = rest.starts_with("eyJ").then(|| run(rest, token)).filter(|length| {
        *length >= 30 && rest[..*length].matches('.').count() >= 2
    });
    let used = known.or(signed)?;
    let used = rest[..used].trim_end_matches('.').len();
    Some((0, used))
}

fn bearer(rest: &str) -> Found {
    let scheme = ["bearer ", "basic "]
        .iter()
        .find(|scheme| rest.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme)))?;
    let length = run(&rest[scheme.len()..], |c| c.is_ascii_alphanumeric() || "-_.+/=~".contains(c));
    let value = &rest[scheme.len()..scheme.len() + length];
    let random = value.bytes().any(|b| b.is_ascii_digit()) || value.ends_with('=');
    (length >= 12 && random).then_some((scheme.len(), scheme.len() + length))
}

fn login_in_url(rest: &str) -> Found {
    let start = "://".len();
    let length = run(&rest[start..], |c| !c.is_whitespace() && !"/\"'`<>@?#".contains(c));
    let login = &rest[start..start + length];
    (rest[start + length..].starts_with('@') && login.contains(':')).then_some((start, start + length))
}

fn is_secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    SECRET_NAMES.iter().any(|part| name.contains(part)) || name.ends_with("token") || name.ends_with("pwd")
}

/// `API_KEY=...`, `"password": "..."`, `--token ...`.
fn assignment(rest: &str, before: char) -> Found {
    let length = run(rest, |c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    let name = rest[..length].trim_start_matches('-');
    if name.is_empty() || !is_secret_name(name) {
        return None;
    }
    let flag = rest.starts_with("--") || before == '-';
    let mut at = length;
    if matches!(before, '"' | '\'') && rest[at..].starts_with(before) {
        at += 1;
    }
    let spaces = |at: usize| at + run(&rest[at..], |c| matches!(c, ' ' | '\t'));
    let sign = spaces(at);
    let equals = rest[sign..].starts_with('=') && !rest[sign..].starts_with("==");
    let gap = if equals || rest[sign..].starts_with(':') {
        let sign = sign + 1 + usize::from(rest[sign + 1..].starts_with(['=', '>']));
        spaces(sign)
    } else if flag && sign > at {
        sign
    } else {
        return None;
    };
    let quote = rest[gap..].chars().next().filter(|c| matches!(c, '"' | '\'' | '`'));
    let start = gap + quote.map_or(0, char::len_utf8);
    let size = match quote {
        Some(quote) => run(&rest[start..], |c| c != quote && c != '\n'),
        None => run(&rest[start..], |c| !c.is_whitespace() && !"\"'`,;)}&|<>".contains(c)),
    };
    let value = &rest[start..start + size];
    if value == HIDDEN || REFERENCES.iter().any(|reference| value.starts_with(reference)) || value.contains('(') {
        return None;
    }
    let digit = value.bytes().any(|b| b.is_ascii_digit());
    let environment = name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    let secret = match quote {
        Some(_) => size >= 8 || (size >= 4 && digit),
        None if (environment && equals) || flag => size >= 4,
        None => size >= 6 && digit,
    };
    secret.then_some((start, start + size))
}

fn email(rest: &str) -> Found {
    let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+');
    let name = rest.char_indices().take(65).find(|(_, c)| !part(*c)).map(|(ix, _)| ix)?;
    let host = rest[name..].strip_prefix('@')?;
    let length = run(host, |c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
    let host = host[..length].trim_end_matches(['.', '-']);
    let (_, ending) = host.rsplit_once('.')?;
    // git@github.com is an address for a program, not a person.
    let person = name > 0 && &rest[..name] != "git";
    (person && ending.len() >= 2 && ending.bytes().all(|b| b.is_ascii_alphabetic()))
        .then_some((0, name + 1 + host.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn windows() -> Scrub {
        let owner = Owner { home: Some(r"C:\Users\Ekta Rao".into()), user: Some("ektar".into()) };
        Scrub::new(&owner, [(r"C:\Users\Ekta Rao\code\harbor".to_owned(), "harbor".to_owned())])
    }

    fn unix() -> Scrub {
        Scrub::new(&Owner { home: Some("/home/ektar".into()), user: Some("ektar".into()) }, [])
    }

    #[test]
    fn replaces_the_project_and_the_home_folder() {
        let scrub = windows();
        assert_eq!(scrub.clean(r"C:\Users\Ekta Rao\code\harbor\src\a.ts"), r"harbor\src\a.ts");
        assert_eq!(scrub.clean(r#"{"path":"c:\\users\\ekta rao\\code\\harbor\\a.ts"}"#), r#"{"path":"harbor\\a.ts"}"#);
        assert_eq!(scrub.clean("C:/Users/Ekta Rao/notes.txt"), "~/notes.txt");
        assert_eq!(scrub.clean(r"cd C:\Users\Ekta Rao\code\harbor-old"), r"cd ~\code\harbor-old");
        assert_eq!(unix().clean("cd /home/ektar/code && ls /home/ektar"), "cd ~/code && ls ~");
    }

    #[test]
    fn replaces_the_home_of_anyone_else() {
        let scrub = Scrub::new(&Owner::default(), []);
        assert_eq!(scrub.clean(r"D:\Users\Someone Else\a.txt"), r"~\a.txt");
        assert_eq!(scrub.clean("open /Users/someone/a and /home/other/b"), "open ~/a and ~/b");
        assert_eq!(scrub.clean("/c/Users/someone/a, /mnt/c/Users/someone/b"), "~/a, ~/b");
        for same in ["src/home/page.tsx", "https://example.com/home/x", "GET /users/42/posts", "/Users/Shared/x", "C:\\work\\harbor"] {
            assert_eq!(scrub.clean(same), same);
        }
    }

    #[test]
    fn replaces_the_user_name_as_a_word_only() {
        let scrub = unix();
        assert_eq!(scrub.clean("Ektar pushed ektar/fix, not nektar or ektaria"), "user pushed user/fix, not nektar or ektaria");
        let common = Scrub::new(&Owner { home: None, user: Some("root".into()) }, []);
        assert_eq!(common.clean("the root cause"), "the root cause");
    }

    #[test]
    fn masks_known_keys() {
        let scrub = unix();
        // Put together here, so that nobody's scanner takes this file for a leak.
        let secrets = [
            format!("sk-{}", "a1B2".repeat(6)),
            format!("ghp_{}", "c3D4".repeat(9)),
            format!("AKIA{}", "E5F6".repeat(4)),
            format!("xoxb-{}", "1234-abcd".repeat(3)),
            ["eyJhbGciOiJIUzI1NiJ9", "eyJzdWIiOiIxMjM0In0", "SflKxwRJSMeKKF2QT4fwpM"].join("."),
        ];
        for secret in &secrets {
            assert_eq!(scrub.clean(&format!("use {secret}, then go")), format!("use {HIDDEN}, then go"));
        }
        assert_eq!(scrub.hidden(), secrets.len());
        let pem = "a\n-----BEGIN RSA PRIVATE KEY-----\nMIIE\nabc\n-----END RSA PRIVATE KEY-----\nb";
        assert_eq!(scrub.clean(pem), format!("a\n{HIDDEN}\nb"));
        assert_eq!(scrub.clean("-----BEGIN PRIVATE KEY-----\ncut off"), HIDDEN);
        assert!(scrub.clean("-----BEGIN CERTIFICATE-----\nx").contains("CERTIFICATE"));
    }

    #[test]
    fn masks_values_given_to_secret_names() {
        let scrub = unix();
        assert_eq!(scrub.clean("API_KEY=abcd npm run"), "API_KEY=[hidden] npm run");
        assert_eq!(scrub.clean(r#""password": "hunter2","a":1"#), r#""password": "[hidden]","a":1"#);
        assert_eq!(scrub.clean("curl --token abcdef -v"), "curl --token [hidden] -v");
        assert_eq!(scrub.clean("Authorization: Bearer abc123def456ghi"), "Authorization: Bearer [hidden]");
        assert_eq!(scrub.clean("postgres://app:pw@db:5432/x"), "postgres://[hidden]@db:5432/x");
        assert_eq!(scrub.clean("password: hunter22"), "password: [hidden]");
    }

    #[test]
    fn leaves_ordinary_text_about_secrets_alone() {
        let scrub = unix();
        for same in [
            "password: the field on the form",
            "const token = createToken(user.id)",
            "API_KEY=$API_KEY",
            "secret = process.env.SECRET",
            "max_tokens: 200000",
            "if (token == other) return",
            "the sk-learn package and task-runner-for-things",
            "https://example.com/a:b@c",
            "git@github.com:org/repo.git",
        ] {
            assert_eq!(scrub.clean(same), same);
        }
        assert_eq!(scrub.hidden(), 0);
    }

    #[test]
    fn masks_e_mail_addresses() {
        assert_eq!(unix().clean("Mail ada.l+x@example.co.uk."), "Mail [hidden].");
    }

    #[test]
    fn odd_text_does_not_break_it() {
        let scrub = windows();
        for text in ["", "://", "\\", "/", "C:", "é/Users/", "password=", "--token ", "@", "a@", "👩‍💻@x.yz", "Bearer "] {
            scrub.clean(text);
        }
        assert_eq!(scrub.clean("पासवर्ड 👩‍💻"), "पासवर्ड 👩‍💻");
    }
}
