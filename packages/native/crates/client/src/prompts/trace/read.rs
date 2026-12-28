//! Reads the output of compilers, test runners and runtimes, one line at a time.

use super::place::{self, Place, is_library};
use super::{Frame, Problem, Report};

/// Enough for any real trace. A log of megabytes is read from its end.
const MOST_BYTES: usize = 400_000;
const MOST_PROBLEMS: usize = 200;
const MOST_FRAMES: usize = 60;
/// Lines of an expected and received block that stay with the message.
const MOST_DETAIL: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Open,
    /// Between `Traceback` and the line that names the error.
    Python,
    /// A Rust panic writes its message on the line after its place.
    PanicMessage,
    Go,
    /// A warning is on, and its lines belong to nobody.
    Skipping,
}

struct Reader<'a> {
    problems: Vec<Problem>,
    warnings: Vec<Problem>,
    mode: Mode,
    /// A function's name that came before its place, as Rust, Go and pytest write it.
    name: Option<String>,
    /// The last line that said something and matched nothing.
    before: Option<&'a str>,
    /// A place without an error yet, such as the line Node prints first.
    waiting: Option<Place>,
    /// eslint names the file once, above its findings.
    file: Option<&'a str>,
    test: Option<String>,
    command: Option<String>,
}

pub fn read(text: &str) -> Report {
    let clean = without_colours(tail(text));
    let mut reader = Reader {
        problems: Vec::new(),
        warnings: Vec::new(),
        mode: Mode::Open,
        name: None,
        before: None,
        waiting: None,
        file: None,
        test: None,
        command: None,
    };
    for line in clean.lines() {
        if reader.problems.len() >= MOST_PROBLEMS {
            break;
        }
        reader.line(line.trim_end());
    }
    reader.finish(text.len() > MOST_BYTES)
}

fn tail(text: &str) -> &str {
    if text.len() <= MOST_BYTES {
        return text;
    }
    let mut from = text.len() - MOST_BYTES;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    &text[from..]
}

fn without_colours(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            if c != '\r' {
                out.push(c);
            }
            continue;
        }
        if chars.next_if_eq(&'[').is_some() {
            while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
        }
    }
    out
}

/// `TypeError: x is not a function`, `java.lang.IllegalStateException: closed`, `KeyError`.
fn names_error(line: &str) -> bool {
    let line = line.trim_start_matches("Uncaught ").trim_start_matches("(in promise) ");
    let head = line.split_once(": ").map_or(line.trim_end_matches(':'), |(head, _)| head);
    let head = head.split(" [").next().unwrap_or(head);
    let kind = head.rsplit(['.', ' ']).next().unwrap_or(head);
    let named = kind.ends_with("Error") || kind.ends_with("Exception") || kind.ends_with("Interrupt");
    named
        && head.split(' ').count() <= 2
        && head.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '$' | ' '))
}

/// A line of code shown beside an error: `12 | code`, `> 12 | code`, `  ^^^`.
fn is_excerpt(line: &str) -> bool {
    let line = line.trim_start_matches(['>', ' ', '❯', '→']);
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let after = line[digits..].trim_start();
    if digits > 0 && after.starts_with(['|', '│', '┃']) {
        return true;
    }
    !line.is_empty() && line.chars().all(|c| matches!(c, '^' | '~' | '|' | '│' | '-' | '=' | '─' | '━' | ' ' | '⎯'))
}

fn frame(place: Place, name: Option<&str>) -> Frame {
    let name = name.map(str::trim).filter(|name| !name.is_empty() && *name != "<anonymous>").map(str::to_owned);
    let library = is_library(&place.path, name.as_deref());
    Frame { place, name, library }
}

/// The severity word that starts what follows a place, and the text after it.
fn severity(text: &str) -> Option<(&'static str, &str)> {
    let text = text.trim_start_matches([' ', '-', ':']);
    for (word, kind) in [
        ("fatal error", "error"),
        ("internal compiler error", "error"),
        ("error", "error"),
        ("Error", "error"),
        ("warning", "warning"),
        ("Warning", "warning"),
        ("note", "note"),
        ("info", "note"),
    ] {
        if let Some(rest) = text.strip_prefix(word)
            && rest.starts_with([':', ' ', '['])
        {
            return Some((kind, rest.trim_start_matches([':', ' '])));
        }
    }
    None
}

/// `path(12,5): error TS2305: message`, `path:12:5 - error TS2305: message`, `path:12:5: error: message`.
fn compiler_line(line: &str) -> Option<(Place, &'static str, &str)> {
    for mark in [
        ": error",
        " - error",
        ": fatal error",
        ": warning",
        " - warning",
        ": note",
        ": Error",
        ": internal compiler error",
    ] {
        let Some(at) = line.find(mark) else { continue };
        let Some(place) = place::whole(&line[..at]) else { continue };
        let Some((kind, message)) = severity(&line[at..]) else { continue };
        return Some((place, kind, message));
    }
    None
}

/// `./main.go:12:5: undefined: x`: a place first, then what is wrong with it.
fn place_first(line: &str) -> Option<(Place, &str)> {
    let start = line.trim_start();
    let at = start.match_indices(": ").map(|(at, _)| at).find(|&at| place::whole(&start[..at]).is_some())?;
    let found = place::whole(&start[..at]).filter(|found| place::is_code(&found.path))?;
    Some((found, start[at + 2..].trim()))
}

impl<'a> Reader<'a> {
    fn open(&mut self, message: impl Into<String>) {
        let message = message.into();
        let place = self.waiting.take();
        let test = self.test.take();
        let frames = place.map(|place| frame(place, None)).into_iter().collect();
        self.name = None;
        self.mode = Mode::Open;
        self.problems.push(Problem { message, detail: Vec::new(), test, frames, times: 1 });
    }

    fn add(&mut self, place: Place, name: Option<&str>) {
        if self.mode == Mode::Skipping {
            return;
        }
        if self.problems.last().is_none() {
            let message = self.before.take().unwrap_or_default().trim().to_owned();
            self.open(message);
        }
        let Some(problem) = self.problems.last_mut() else { return };
        let new = frame(place, name);
        if let Some(same) = problem.frames.iter_mut().find(|old| {
            old.place.line == new.place.line
                && (old.place.path == new.place.path || old.place.path.ends_with(&format!("/{}", new.place.path)))
        }) {
            same.name = same.name.take().or(new.name);
            same.place.column = same.place.column.or(new.place.column);
            return;
        }
        if problem.frames.len() < MOST_FRAMES {
            problem.frames.push(new);
        }
    }

    fn line(&mut self, line: &'a str) {
        let text = line.trim();
        if text.is_empty() {
            if self.mode == Mode::PanicMessage || self.mode == Mode::Skipping {
                self.mode = Mode::Open;
            }
            return;
        }
        if self.python(line, text) || self.command_line(line, text) || self.rust(text) || self.go(line, text) {
            return;
        }
        if self.stack_frame(text) || self.compiler(line, text) || self.eslint(line, text) || self.error(line, text) {
            return;
        }
        self.rest(line, text);
    }

    fn command_line(&mut self, line: &'a str, text: &'a str) -> bool {
        if let Some(command) = line.strip_prefix("$ ") {
            self.command = Some(command.trim().to_owned());
            return true;
        }
        if let Some((_, command)) = line.strip_prefix("PS ").and_then(|rest| rest.split_once("> ")) {
            self.command = Some(command.trim().to_owned());
            return true;
        }
        if let Some(command) = line.strip_prefix("> ") {
            // npm prints `> name@1.0.0 script` first, then the command itself.
            let title =
                command.split_whitespace().next().is_some_and(|word| word.contains('@') && !word.starts_with('@'));
            let words = command.starts_with(|c: char| c.is_ascii_lowercase() || c == '.') && !is_excerpt(line);
            if words && !title && self.problems.is_empty() {
                self.command = Some(command.trim().to_owned());
            }
            return words;
        }
        if let Some((script, _)) =
            text.strip_prefix("error: script \"").and_then(|rest| rest.split_once("\" exited with code"))
        {
            self.command.get_or_insert_with(|| format!("bun run {script}"));
            return true;
        }
        false
    }

    fn python(&mut self, line: &str, text: &str) -> bool {
        if text.starts_with("Traceback (most recent call last)") {
            self.open("");
            self.mode = Mode::Python;
            return true;
        }
        if let Some(rest) = text.strip_prefix("File \"")
            && let Some((path, rest)) = rest.split_once('"')
        {
            let mut parts = rest.trim_start_matches(", ").split(", ");
            let number =
                parts.next().and_then(|part| part.strip_prefix("line ")).and_then(|line| line.trim().parse().ok());
            let name = parts.next().and_then(|part| part.strip_prefix("in "));
            if self.mode != Mode::Python {
                self.open("");
                self.mode = Mode::Python;
            }
            let place = Place { path: path.to_owned(), line: number, column: None };
            let library = is_library(path, None) || path.starts_with('<');
            if let Some(problem) = self.problems.last_mut().filter(|problem| problem.frames.len() < MOST_FRAMES) {
                let name = name.filter(|name| *name != "<module>").map(|name| name.trim().to_owned());
                // Python names the innermost call last.
                problem.frames.insert(0, Frame { place, name, library });
            }
            return true;
        }
        if self.mode != Mode::Python {
            return false;
        }
        if !line.starts_with([' ', '\t']) {
            self.mode = Mode::Open;
            if let Some(problem) = self.problems.last_mut() {
                problem.message = text.to_owned();
            }
        }
        true
    }

    fn rust(&mut self, text: &str) -> bool {
        if self.mode == Mode::PanicMessage {
            self.mode = Mode::Open;
            if let Some(problem) = self.problems.last_mut() {
                problem.message = format!("panicked: {text}");
            }
            return true;
        }
        if let Some((_, rest)) = text.strip_prefix("thread '").and_then(|rest| rest.split_once(" panicked at ")) {
            let old = rest.strip_prefix('\'').and_then(|rest| rest.rsplit_once("', "));
            let (message, at) = old.map_or((None, rest), |(message, at)| (Some(message), at));
            self.open(message.map(|message| format!("panicked: {message}")).unwrap_or_default());
            if let Some(place) = place::whole(at) {
                self.add(place, None);
            }
            if message.is_none() {
                self.mode = Mode::PanicMessage;
            }
            return true;
        }
        if let Some(at) = text.strip_prefix("--> ").or_else(|| text.strip_prefix("::: ")) {
            if let Some(place) = place::whole(at) {
                self.add(place, None);
            }
            return true;
        }
        // `12: name` in a backtrace, with its place on the next line.
        if let Some((number, name)) = text.split_once(": ")
            && number.len() <= 3
            && number.bytes().all(|b| b.is_ascii_digit())
            && !number.is_empty()
            && place::within(text).is_none()
        {
            self.name =
                Some(name.trim_start_matches(|c: char| c == '0' || c == 'x').trim_start_matches(" - ").to_owned());
            return true;
        }
        false
    }

    fn go(&mut self, line: &'a str, text: &'a str) -> bool {
        if let Some(message) =
            text.strip_prefix("panic: ").or_else(|| text.strip_prefix("fatal error: ").filter(|_| !line.contains(':')))
        {
            self.open(format!("panic: {message}"));
            self.mode = Mode::Go;
            return true;
        }
        if text.starts_with("goroutine ") && text.ends_with(':') {
            self.mode = Mode::Go;
            return true;
        }
        if let Some(test) = text.strip_prefix("--- FAIL: ") {
            self.test = Some(test.split(" (").next().unwrap_or(test).to_owned());
            return true;
        }
        if self.mode != Mode::Go {
            return false;
        }
        if line.starts_with(['\t', ' '])
            && let Some(place) = place::whole(text.split(" +0x").next().unwrap_or(text))
        {
            let name = self.name.take();
            self.add(place, name.as_deref());
            return true;
        }
        if text.ends_with(')') || text.starts_with("created by ") {
            let name = text.strip_prefix("created by ").unwrap_or(text);
            let name = name.split(" in goroutine").next().unwrap_or(name);
            let end = if name.ends_with(')') { name.rfind('(').unwrap_or(name.len()) } else { name.len() };
            self.name = Some(name[..end].rsplit('/').next().unwrap_or(name).to_owned());
            return true;
        }
        text.starts_with("[signal ") || text.starts_with("exit status")
    }

    /// `at name (place)`, `at place`, ` ❯ name place`.
    fn stack_frame(&mut self, text: &str) -> bool {
        if let Some(rest) = text.strip_prefix("❯ ") {
            let (name, at) = rest.rsplit_once(' ').map_or((None, rest), |(name, at)| (Some(name), at));
            let Some(place) = place::whole(at).or_else(|| place::whole(rest)) else { return false };
            self.add(place, name);
            return true;
        }
        let Some(rest) = text.strip_prefix("at ") else {
            // Firefox and Safari: `name@http://host/file.js:1:2`.
            let Some((name, at)) = text.split_once('@').filter(|(_, at)| at.contains("://")) else { return false };
            let Some(place) = place::whole(at) else { return false };
            self.add(place, Some(name));
            return true;
        };
        if let Some(name) = self.name.take()
            && let Some(place) = place::whole(rest)
        {
            self.add(place, Some(&name));
            return true;
        }
        if let Some((name, at)) = rest.split_once(" in ")
            && let Some(place) = place::whole(at)
        {
            self.add(place, Some(name));
            return true;
        }
        if let Some((name, at)) = rest.strip_suffix(')').and_then(|rest| rest.split_once(" (")) {
            // `eval at f (file.js:1:2), <anonymous>:3:4` hides its place in the middle.
            if let Some(place) = place::whole(at).or_else(|| place::within(at)) {
                self.add(place, Some(name));
            }
            return true;
        }
        if let Some((name, at)) = rest.strip_suffix(')').and_then(|rest| rest.split_once('(')) {
            if let Some(mut place) = place::whole(at) {
                let packages: Vec<&str> = name.rsplit('/').next().unwrap_or(name).split('.').collect();
                let folders = packages.len().saturating_sub(2);
                if folders > 0 && !place.path.contains('/') {
                    place.path = format!("{}/{}", packages[..folders].join("/"), place.path);
                }
                self.add(place, Some(name));
            }
            return true;
        }
        let Some(place) = place::whole(rest) else { return rest.starts_with("async ") || rest.contains("<anonymous>") };
        self.add(place, None);
        true
    }

    fn compiler(&mut self, line: &'a str, text: &'a str) -> bool {
        if let Some((place, kind, message)) = compiler_line(text) {
            match kind {
                "error" => {
                    self.waiting = None;
                    self.open(message);
                    self.add(place, None);
                }
                "note" => self.add(place, None),
                _ => {
                    self.warn(message, Some(place));
                }
            }
            return true;
        }
        if line.starts_with("warning") && severity(line).is_some() {
            self.warn(text, None);
            return true;
        }
        if text.starts_with("undefined reference to ") || text.contains(": undefined reference to ") {
            let message = text.find("undefined reference").map_or(text, |at| &text[at..]);
            let place = place::within(text);
            self.open(message);
            if let Some(place) = place {
                self.add(place, None);
            }
            return true;
        }
        false
    }

    fn warn(&mut self, message: &str, place: Option<Place>) {
        self.mode = Mode::Skipping;
        self.waiting = None;
        if self.warnings.len() < MOST_PROBLEMS {
            let frames = place.map(|place| frame(place, None)).into_iter().collect();
            self.warnings.push(Problem { message: message.to_owned(), frames, times: 1, ..Problem::default() });
        }
    }

    fn eslint(&mut self, line: &'a str, text: &'a str) -> bool {
        if !line.starts_with(' ') {
            let alone = !text.contains(' ') && place::is_code(text) && text.contains(['/', '\\']);
            self.file = alone.then_some(text);
            return alone;
        }
        let Some(file) = self.file else { return false };
        let Some((numbers, rest)) = text.split_once(' ') else { return false };
        let Some(place) = place::whole(&format!("{file}:{numbers}")).filter(|_| numbers.contains(':')) else {
            return false;
        };
        match severity(rest) {
            Some(("error", message)) => {
                self.open(message.split_whitespace().collect::<Vec<_>>().join(" "));
                self.add(place, None);
            }
            Some((_, message)) => self.warn(message, Some(place)),
            None => return false,
        }
        true
    }

    fn error(&mut self, line: &'a str, text: &'a str) -> bool {
        if let Some(rest) = text.strip_prefix("Caused by: ") {
            self.open(rest);
            return true;
        }
        if let Some((_, rest)) = text.strip_prefix("Exception in thread \"").and_then(|rest| rest.split_once("\" ")) {
            self.open(rest);
            return true;
        }
        if let Some(rest) = text.strip_prefix("E   ") {
            let rest = rest.trim();
            if names_error(rest) || rest.starts_with("assert ") {
                match self.problems.last_mut().filter(|last| last.frames.is_empty() && last.test == self.test) {
                    Some(last) => last.detail.push(rest.to_owned()),
                    None => self.open(rest),
                }
            } else {
                self.detail(rest);
            }
            return true;
        }
        if let Some(test) = text.strip_prefix("FAIL ").filter(|rest| rest.contains(" > ")) {
            self.test = Some(test.trim().to_owned());
            return true;
        }
        if let Some(rest) = line.strip_prefix("error") {
            if ["could not compile", "aborting due to", "test failed", "Recipe"].iter().any(|last| rest.contains(last))
            {
                self.mode = Mode::Skipping;
                return true;
            }
            if rest.starts_with([':', '[']) {
                self.open(rest.strip_prefix(':').map_or(text, str::trim));
                return true;
            }
        }
        if names_error(text) || text.starts_with("Uncaught ") {
            // A second line such as `AssertionError: …` under a place that already has one is the same error told twice.
            let again = self.problems.last().is_some_and(|last| last.message == text && last.frames.is_empty());
            if !again {
                self.open(text);
            }
            return true;
        }
        false
    }

    fn detail(&mut self, text: &str) {
        if let Some(problem) = self.problems.last_mut()
            && problem.detail.len() < MOST_DETAIL
        {
            problem.detail.push(text.to_owned());
        }
    }

    fn rest(&mut self, line: &'a str, text: &'a str) {
        if self.mode == Mode::Skipping {
            return;
        }
        if is_excerpt(text) {
            return;
        }
        if let Some((place, message)) = place_first(line) {
            let named = names_error(message) || message == "in";
            // pytest ends its report with the place and only the error's name.
            if named && !message.contains(": ") && self.problems.last().is_some_and(|last| last.frames.is_empty()) {
                return self.add(place, None);
            }
            self.waiting = None;
            self.open(message);
            return self.add(place, None);
        }
        let rooted = text.starts_with('/') || text.get(1..3).is_some_and(|start| start == ":\\" || start == ":/");
        let alone = rooted || !text.contains(' ');
        if let Some(place) = place::whole(text).filter(|place| alone && place::is_code(&place.path)) {
            self.waiting = Some(place);
            return;
        }
        let compared =
            ["Expected", "Received", "expected", "received", "actual", "got:", "want", "left:", "right:", "- ", "+ "];
        let last_is_bare = self.problems.last().is_some_and(|last| last.frames.is_empty() || line.starts_with(' '));
        if last_is_bare && compared.iter().any(|word| text.starts_with(word)) {
            return self.detail(text);
        }
        // tsc and assertion messages go on, indented, below their first line.
        let goes_on = line.starts_with("  ")
            && !line.starts_with("     ")
            && self.problems.last().is_some_and(|last| !last.message.is_empty() && last.frames.len() == 1)
            && text.starts_with(|c: char| c.is_uppercase());
        if goes_on {
            return self.detail(text);
        }
        if let Some(place) = place::within(text) {
            if self.problems.is_empty() || !is_noise(text) {
                let message = text.to_owned();
                self.open(message);
                self.add(place, None);
            }
            return;
        }
        self.before = Some(text);
    }

    fn finish(mut self, cut: bool) -> Report {
        if self.problems.is_empty()
            && let Some(place) = self.waiting.take()
        {
            self.add(place, None);
        }
        let errors = !self.problems.is_empty();
        let mut found = if errors { self.problems } else { self.warnings };
        for problem in &mut found {
            if problem.message.is_empty() {
                problem.message = problem.frames.first().map_or_else(
                    || "An error without a message".to_owned(),
                    |frame| format!("Something at {}", frame.place.label()),
                );
            }
        }
        let warnings_only = !errors && !found.is_empty();
        Report { problems: super::grouped(found), command: self.command, cut, warnings_only }
    }
}

fn is_noise(text: &str) -> bool {
    text.starts_with(['✓', '✔', '#', '='])
        || text.starts_with("Compiling")
        || text.starts_with("Checking")
        || text.starts_with("(pass)")
}
