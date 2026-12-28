//! What a single line shows. Each rule names what it saw, so the same thing on the line it
//! replaced cancels it out.

use std::ops::Range;

use super::lex::{Kind, Line, call, has_word, names, segments, words};
use super::{Check, secrets};

#[derive(Clone, Debug)]
pub struct Hit {
    pub check: Check,
    pub what: String,
    pub mark: Range<usize>,
    pub saw: String,
}

/// What a line's rules need to know about the file around it.
#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    pub path: &'a str,
    pub kind: Kind,
    pub test: bool,
    /// A command line program or a build script, where printing is the point.
    pub script: bool,
    /// The statement began further up.
    pub before: &'a [Line],
}

fn hit(out: &mut Vec<Hit>, check: Check, what: impl Into<String>, mark: Range<usize>, saw: impl Into<String>) {
    out.push(Hit { check, what: what.into(), mark, saw: saw.into() });
}

pub fn read(place: Place, line: &Line) -> Vec<Hit> {
    let mut out = Vec::new();
    if line.text.trim().is_empty() {
        return out;
    }
    secret(place, line, &mut out);
    tests_off(place, line, &mut out);
    dropped(place, line, &mut out);
    loosened(place, line, &mut out);
    debug(place, line, &mut out);
    todo(place, line, &mut out);
    access(place, line, &mut out);
    out
}

fn secret(place: Place, line: &Line, out: &mut Vec<Hit>) {
    for secret in secrets::find(&line.text) {
        if !secret.known && place.test {
            continue;
        }
        let what = line.text[secret.range.clone()].to_owned();
        let saw = if secret.known {
            format!("This looks like {}.", secret.label)
        } else {
            "A long random value stands next to a name that sounds secret.".to_owned()
        };
        hit(out, Check::Secrets, what, secret.range, saw);
    }
}

fn tests_off(place: Place, line: &Line, out: &mut Vec<Hit>) {
    let code = &line.code;
    let mut push = |mark: Range<usize>, focused: bool, saw: String| {
        hit(out, Check::TestsOff, if focused { "only" } else { "skip" }, mark, saw);
    };
    match place.kind {
        Kind::Script if place.test => {
            for word in ["test", "it", "describe", "suite", "context"] {
                for at in words(code, word) {
                    let from = at + word.len();
                    let chain = code[from..].split(|c: char| !(c.is_alphanumeric() || c == '.')).next().unwrap_or("");
                    let end = from + chain.len();
                    if !chain.starts_with('.') || !code[end..].trim_start().starts_with('(') {
                        continue;
                    }
                    let mark = at..end;
                    match chain.split('.').find(|part| ["skip", "only", "fixme"].contains(part)) {
                        Some("only") => {
                            push(mark, true, "Only this runs now. The other tests in the file do not.".into())
                        }
                        Some(_) => push(mark, false, "This test is skipped, so it no longer runs.".into()),
                        None => {}
                    }
                }
            }
            for word in ["xit", "xtest", "xdescribe"] {
                if let Some(at) = call(code, word) {
                    push(at..at + word.len(), false, "This test is skipped, so it no longer runs.".into());
                }
            }
            for word in ["fit", "fdescribe"] {
                if let Some(at) = call(code, word) {
                    push(at..at + word.len(), true, "Only this runs now. The other tests in the file do not.".into());
                }
            }
        }
        Kind::Rust => {
            if let Some(at) = code.find("#[ignore") {
                push(at..code.trim_end().len(), false, "This test is ignored, so a normal run skips it.".into());
            }
        }
        Kind::Python => {
            // `skipif` states its condition, so it is left alone.
            for mark in ["@pytest.mark.skip", "@unittest.skip", "@skip", "@pytest.mark.xfail"] {
                let Some(at) = code.find(mark) else { continue };
                if code[at + mark.len()..].starts_with(|next: char| next.is_alphanumeric()) {
                    continue;
                }
                let saw = if mark.ends_with("xfail") {
                    "This test is marked as expected to fail."
                } else {
                    "This test is skipped, so it no longer runs."
                };
                push(at..at + mark.len(), false, saw.into());
                break;
            }
            for word in ["pytest.skip(", "self.skipTest("] {
                if let Some(at) = code.find(word).filter(|_| place.test && !under_condition(place)) {
                    push(at..at + word.len() - 1, false, "This test skips itself, so it no longer runs.".into());
                }
            }
        }
        Kind::Go if place.test && !under_condition(place) => {
            for word in ["t.Skip(", "t.Skipf(", "t.SkipNow("] {
                if let Some(at) = code.find(word) {
                    push(at..at + word.len() - 1, false, "This test skips itself, so it no longer runs.".into());
                }
            }
        }
        Kind::Braces if place.test => {
            for mark in ["@Disabled", "@Ignore"] {
                if code.trim_start().starts_with(mark) {
                    let at = code.len() - code.trim_start().len();
                    push(at..at + mark.len(), false, "This test is switched off, so it no longer runs.".into());
                }
            }
        }
        _ => {}
    }
}

fn under_condition(place: Place) -> bool {
    let above = place.before.iter().rev().map(|line| line.code.trim()).find(|code| !code.is_empty());
    above.is_some_and(|code| code.starts_with("if ") || code.starts_with("elif ") || code.starts_with("} else"))
}

/// Results that Rust code throws away.
fn dropped(place: Place, line: &Line, out: &mut Vec<Hit>) {
    if place.kind != Kind::Rust || place.test {
        return;
    }
    let code = &line.code;
    let trimmed = code.trim_start();
    if let Some(value) = trimmed.strip_prefix("let _ =") {
        // Writing to a string and sending to a closed channel are thrown away on purpose nearly always.
        let harmless = ["write!", "writeln!", ".send(", ".try_send(", "drop("].iter().any(|word| value.contains(word));
        if value.contains('(') && !harmless {
            let at = code.len() - trimmed.len();
            hit(
                out,
                Check::Swallowed,
                "let _",
                at..at + 7,
                "The result of this call is thrown away. If it can fail, nobody hears of it.",
            );
        }
    }
    let Some(at) = code.find(".unwrap_or_default()") else { return };
    let mut statement = code[..at].to_owned();
    let mut start = trimmed.starts_with('.');
    for above in place.before.iter().rev().take(8) {
        if !start {
            break;
        }
        statement.push_str(&above.code);
        start = above.code.trim_start().starts_with('.');
    }
    let fallible =
        ["fs::", "read_to_string(", "from_str(", "from_slice(", "from_utf8(", ".parse(", ".parse::<", ".json("];
    if fallible.iter().any(|word| statement.contains(word)) {
        hit(
            out,
            Check::Swallowed,
            "unwrap_or_default",
            at..at + 20,
            "A failure here turns into an empty value and nothing says so.",
        );
    }
}

const SILENCERS: [(&str, &str); 15] = [
    ("@ts-ignore", "The type check is switched off for the next line."),
    ("@ts-nocheck", "The type check is switched off for the whole file."),
    ("@ts-expect-error", "A type error is accepted on the next line."),
    ("eslint-disable", "A lint rule is switched off here."),
    ("oxlint-disable", "A lint rule is switched off here."),
    ("biome-ignore", "A lint rule is switched off here."),
    ("type: ignore", "The type check is switched off for this line."),
    ("pyright: ignore", "The type check is switched off for this line."),
    ("noqa", "The linter is told to skip this line."),
    ("pylint: disable", "A lint rule is switched off here."),
    ("nolint", "The linter is told to skip this line."),
    ("NOSONAR", "The linter is told to skip this line."),
    ("NOLINT", "The linter is told to skip this line."),
    ("shellcheck disable", "A shell check is switched off here."),
    ("istanbul ignore", "This code is left out of the test coverage."),
];

fn loosened(place: Place, line: &Line, out: &mut Vec<Hit>) {
    let check = Check::Loosened;
    if place.kind.is_code() || place.kind == Kind::Hash {
        let comment = line.comment();
        for (word, saw) in SILENCERS {
            if let Some(at) = words(&comment, word.trim_start_matches('@')).next() {
                hit(out, check, word, at..at + word.trim_start_matches('@').len(), saw);
            }
        }
    }
    let code = &line.code;
    let typed = [".ts", ".tsx", ".mts", ".cts"].iter().any(|end| place.path.ends_with(end));
    if typed && !place.test {
        for at in any_type(code) {
            hit(out, check, "any", at..at + 3, "This value has the type any, so the type check skips it.");
        }
    }
    if place.kind == Kind::Rust
        && let Some(at) = code.find("#[allow(").or_else(|| code.find("#![allow("))
    {
        let end = code[at..].find(']').map_or(code.trim_end().len(), |end| at + end + 1);
        let rules = code[at..end].split_once('(').map_or("", |(_, rest)| rest.trim_end_matches([')', ']', ' ']));
        let rules = rules.split(", reason").next().unwrap_or(rules).trim_end_matches([',', ' ']);
        hit(out, check, "allow", at..end, format!("The warning {rules} is switched off here."));
    }
    if place.kind == Kind::Braces
        && let Some(at) = code.find("@SuppressWarnings")
    {
        hit(out, check, "suppress", at..at + 17, "A compiler warning is switched off here.");
    }
    let file = place.path.rsplit('/').next().unwrap_or(place.path);
    if file.starts_with("tsconfig") && file.ends_with(".json") {
        let live = line.live();
        let rule =
            ["\"strict", "\"noImplicit", "\"noUnchecked", "\"alwaysStrict\""].iter().find_map(|name| live.find(name));
        if let Some(at) = rule.filter(|_| live.trim_end().trim_end_matches(',').ends_with("false")) {
            hit(
                out,
                check,
                "strict",
                at..live.trim_end().len(),
                "A strict type check is switched off for the project.",
            );
        }
    }
    let pipeline =
        place.path.contains(".github/workflows/") || place.path.contains(".gitlab-ci") || file == "package.json";
    if pipeline {
        let live = line.live();
        for (word, saw) in [
            ("|| true", "A failing command counts as a success here."),
            ("continue-on-error: true", "This step may fail without stopping the run."),
            ("--no-verify", "The checks before a commit or push are skipped here."),
        ] {
            if let Some(at) = live.find(word) {
                hit(out, check, word, at..at + word.len(), saw);
            }
        }
    }
}

/// Where `any` stands as a type, not as a name or a method.
fn any_type(code: &str) -> Vec<usize> {
    words(code, "any")
        .filter(|&at| {
            let (before, after) = (code[..at].trim_end(), code[at + 3..].trim_start());
            let ends = !after.starts_with([':', '(', '.', '?']);
            let typed = before.ends_with([':', '<', '|', '&']) || after.starts_with("[]") || after.starts_with('>');
            ends && (typed || before.ends_with(" as") || before.ends_with(")as"))
        })
        .collect()
}

fn debug(place: Place, line: &Line, out: &mut Vec<Hit>) {
    let code = &line.code;
    let check = Check::Debug;
    let quiet = place.test || place.script;
    let mut calls = |list: &[(&str, &str)], saw: &str| {
        for (word, end) in list {
            let full = format!("{word}{end}");
            for (at, _) in code.match_indices(&full) {
                if !code[..at].ends_with(|before: char| before.is_alphanumeric() || before == '_' || before == '.') {
                    hit(out, check, *word, at..at + word.len(), saw.replace("{}", word));
                }
            }
        }
    };
    match place.kind {
        Kind::Script => {
            if !quiet {
                let logs = [("console.log", "("), ("console.debug", "("), ("console.dir", "("), ("console.trace", "(")];
                calls(&logs, "{} is left in library code.");
            }
            let statement = code.trim().trim_end_matches(';').trim_end();
            if statement == "debugger" || statement.ends_with("{ debugger") {
                calls(
                    &[("debugger", "")],
                    "A debugger statement is left in. It stops the program when tools are open.",
                );
            }
        }
        Kind::Rust => {
            calls(&[("dbg!", "(")], "{} is left in. It prints on every run.");
            if !quiet {
                calls(&[("println!", "("), ("print!", "(")], "{} is left in library code.");
            }
        }
        Kind::Python => {
            calls(
                &[("breakpoint", "("), ("pdb.set_trace", "("), ("ipdb.set_trace", "(")],
                "{} stops the program here.",
            );
            if !quiet {
                calls(&[("print", "(")], "{} is left in library code.");
            }
        }
        Kind::Go if !quiet => {
            calls(&[("fmt.Println", "("), ("fmt.Printf", "("), ("spew.Dump", "(")], "{} is left in library code.");
        }
        Kind::Braces if !quiet => {
            calls(&[("var_dump", "("), ("System.out.println", "(")], "{} is left in library code.");
        }
        Kind::Hash if place.path.ends_with(".rb") => {
            calls(&[("binding.pry", ""), ("byebug", "")], "{} stops the program here.");
        }
        _ => {}
    }
}

fn todo(place: Place, line: &Line, out: &mut Vec<Hit>) {
    let check = Check::Todo;
    if place.kind != Kind::Plain {
        let comment = line.comment();
        for word in ["TODO", "FIXME", "XXX", "HACK"] {
            if let Some(at) = words(&comment, word).next() {
                hit(out, check, word, at..at + word.len(), format!("A {word} was added with this change."));
                return;
            }
        }
    }
    if place.test {
        return;
    }
    let code = &line.code;
    if place.kind == Kind::Rust {
        for word in ["todo!", "unimplemented!"] {
            if let Some(at) = code.find(&format!("{word}(")) {
                hit(out, check, word, at..at + word.len(), format!("{word} stops the program when this runs."));
            }
        }
    }
    if place.kind == Kind::Script && has_word(code, "throw") {
        let live = line.live();
        if let Some(at) = live.to_ascii_lowercase().find("not implemented") {
            hit(out, check, "not implemented", at..at + 15, "This part is not written yet. It throws when it runs.");
        }
    }
}

fn access(place: Place, line: &Line, out: &mut Vec<Hit>) {
    if place.test || place.kind == Kind::Plain {
        return;
    }
    let check = Check::Access;
    let live = line.live();
    let squeezed: String = live.chars().filter(|letter| !letter.is_whitespace()).collect();
    let mut push = |what: &str, mark: Range<usize>, saw: &str| hit(out, check, what, mark, saw);
    let whole = live.len() - live.trim_start().len()..live.trim_end().len();
    let span = |word: &str| live.find(word).map_or(whole.clone(), |at| at..at + word.len());

    let chmod =
        live.contains("chmod") || has_word(&live, "mode") || live.contains("Permissions") || live.contains("umask");
    for word in ["0o777", "0777", "777", "a+rwx", "0o666", "ugo+rwx"] {
        if chmod && live.match_indices(word).any(|(at, _)| alone(&live, at, word.len())) {
            push("mode", span(word), "Everyone on the machine may read, write and run this.");
            break;
        }
    }
    for (at, _) in live.match_indices("0.0.0.0") {
        if alone(&live, at, 7) && !live[at + 7..].starts_with('.') && !live[..at].ends_with('.') {
            let all = live[at + 7..].starts_with("/0");
            let saw = if all {
                "This opens it to every address on the internet."
            } else {
                "This listens on every network, not only on this machine."
            };
            push("0.0.0.0", at..at + if all { 9 } else { 7 }, saw);
            break;
        }
    }
    let star = ["\"*\"", "'*'", "`*`"].iter().any(|star| squeezed.contains(star));
    let cors = (squeezed.contains("Access-Control-Allow-Origin") && squeezed.contains('*'))
        || ((has_word(&live, "origin") || live.contains("allow_origins") || live.contains("allowedOrigins")) && star)
        || squeezed.contains("CorsLayer::permissive()")
        || squeezed.contains("AllowAllOrigins:true");
    if cors {
        push("cors", whole.clone(), "Any website may call this.");
    }
    if place.kind == Kind::Script && squeezed.contains("cors()") && call(&line.code, "cors").is_some() {
        push("cors", span("cors"), "cors() without options lets any website call this.");
    }
    for word in [
        "rejectUnauthorized:false",
        "InsecureSkipVerify:true",
        "danger_accept_invalid_certs(true)",
        "verify=False",
        "NODE_TLS_REJECT_UNAUTHORIZED",
    ] {
        if squeezed.contains(word) {
            push(
                "certificate",
                whole.clone(),
                "Certificates are no longer checked, so another server can pose as this one.",
            );
            break;
        }
    }
    if place.kind == Kind::Hash {
        for word in ["privileged: true", "permissions: write-all"] {
            if let Some(at) = live.find(word) {
                push("privileged", at..at + word.len(), "This runs with every permission there is.");
            }
        }
    }
}

fn alone(text: &str, at: usize, length: usize) -> bool {
    let bytes = text.as_bytes();
    let clear = |byte: Option<&u8>| !byte.is_some_and(u8::is_ascii_alphanumeric);
    clear(at.checked_sub(1).and_then(|at| bytes.get(at))) && clear(bytes.get(at + length))
}

/// A name that protects something, and what kind of protection it is.
#[derive(Clone, Debug)]
pub struct Guard {
    pub name: String,
    /// Two guards of one group can stand in for each other.
    pub group: String,
    pub does: &'static str,
    pub mark: Range<usize>,
}

const CONSTANT_TIME: [&str; 11] = [
    "timingSafeEqual",
    "constant_time_compare",
    "compare_digest",
    "ConstantTimeCompare",
    "constant_time_eq",
    "ct_eq",
    "hash_equals",
    "secure_compare",
    "verify_slices_are_equal",
    "constantTimeEqual",
    "fixed_length_secure_compare",
];
const ESCAPES: [&str; 14] = [
    "escapeHtml",
    "escapeHTML",
    "escape_html",
    "htmlEscape",
    "html_escape",
    "sanitizeHtml",
    "sanitize_html",
    "sanitize",
    "DOMPurify",
    "encodeURIComponent",
    "htmlspecialchars",
    "shellEscape",
    "shell_escape",
    "EscapeString",
];

pub fn guards(line: &Line) -> Vec<Guard> {
    let mut out = Vec::new();
    for (at, name) in names(&line.code) {
        let (group, does) = if CONSTANT_TIME.contains(&name) {
            ("compare", "compares secrets in constant time")
        } else if ESCAPES.contains(&name) {
            ("escape", "makes text safe to pass on")
        } else if is_access_check(name) {
            ("access", "looks like an access check")
        } else {
            continue;
        };
        out.push(Guard { name: name.to_owned(), group: group.to_owned(), does, mark: at..at + name.len() });
    }
    let live = line.live();
    for flag in ["HttpOnly", "httpOnly", "SameSite", "sameSite", "httponly", "samesite"] {
        if let Some(at) = words(&live, flag).next() {
            let mark = at..at + flag.len();
            out.push(Guard { name: flag.to_owned(), group: flag.to_lowercase(), does: "protects a cookie", mark });
        }
    }
    out
}

fn is_access_check(name: &str) -> bool {
    if ["login_required", "authenticate", "authorize", "authMiddleware", "csrfProtection", "csrf_protect"]
        .contains(&name)
    {
        return true;
    }
    let words = segments(name);
    let Some((first, rest)) = words.split_first() else { return false };
    let asks = ["require", "requires", "ensure", "check", "verify", "assert", "is", "has", "must"];
    let about = [
        "auth",
        "authenticated",
        "authorized",
        "session",
        "login",
        "admin",
        "permission",
        "permissions",
        "token",
        "signature",
        "csrf",
        "role",
        "access",
        "owner",
        "authorization",
        "authentication",
    ];
    asks.contains(&first.as_str()) && rest.iter().any(|word| about.contains(&word.as_str()))
}
