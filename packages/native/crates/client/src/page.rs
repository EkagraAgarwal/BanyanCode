//! A session as one HTML file that anyone can read in a browser, with no scripts and no network.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::model::*;
use crate::store::{RunState, Store};

mod markdown;
mod scrub;

pub use scrub::Owner;

/// What the reader gets besides the conversation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub cost: bool,
    /// What tools printed: file contents, command output, web pages.
    pub output: bool,
}

/// One agent of the session, copied out of the store so that the page can be written elsewhere.
#[derive(Clone, Debug)]
struct Agent {
    depth: usize,
    info: SessionInfo,
    run: RunState,
    messages: Vec<Message>,
    /// The app holds only the newest messages.
    cut: bool,
}

/// The open session and all its subagents, parents before their children.
#[derive(Clone, Debug)]
pub struct Record {
    agents: Vec<Agent>,
    /// The session is a script, so no model said any of this.
    pub demo: bool,
}

/// What a record holds, for telling the user before they save it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub agents: usize,
    pub messages: usize,
    pub steps: usize,
    pub files: usize,
    /// Agents with messages the app has not loaded.
    pub cut: usize,
}

pub struct Page {
    pub html: String,
    /// Things that looked like secrets or e-mail addresses and were masked.
    pub hidden: usize,
}

/// A tool call in a few words, such as "Edited login.tsx".
pub type Describe = fn(&ToolPart) -> String;

impl Record {
    pub fn gather(store: &Store, root: &str, demo: bool) -> Option<Self> {
        let mut agents: Vec<Agent> = Vec::new();
        let mut waiting = vec![(0, store.session(root)?)];
        while let Some((depth, session)) = waiting.pop() {
            if agents.iter().any(|agent| agent.info.id == session.info.id) {
                continue;
            }
            let transcript = store.transcript(&session.info.id);
            agents.push(Agent {
                depth,
                info: session.info.clone(),
                run: session.run,
                messages: transcript.map(|transcript| transcript.messages.clone()).unwrap_or_default(),
                cut: !demo && transcript.is_none_or(|transcript| !transcript.loaded || transcript.older.is_some()),
            });
            waiting.extend(store.children(&session.info.id).into_iter().rev().map(|child| (depth + 1, child)));
        }
        Some(Self { agents, demo })
    }

    pub fn title(&self) -> &str {
        self.agents.first().map_or("", |agent| title(&agent.info))
    }

    pub fn counts(&self) -> Counts {
        let mut counts = Counts { agents: self.agents.len(), files: self.files().len(), ..Counts::default() };
        for agent in &self.agents {
            counts.steps += agent.steps().count();
            counts.cut += usize::from(agent.cut);
            counts.messages += agent.messages.iter().filter(|message| is_said(message)).count();
        }
        counts
    }

    /// A file name for the page that every system accepts.
    pub fn file_name(&self) -> String {
        let mut name = String::new();
        for c in self.title().chars().flat_map(char::to_lowercase) {
            if c.is_alphanumeric() {
                name.push(c);
            } else if !name.is_empty() && !name.ends_with('-') {
                name.push('-');
            }
            if name.len() >= 60 {
                break;
            }
        }
        let name = name.trim_matches('-');
        // Windows keeps these names for devices, whatever comes after the dot.
        let device = ["con", "prn", "aux", "nul"].contains(&name)
            || (name.len() == 4 && (name.starts_with("com") || name.starts_with("lpt")));
        if name.is_empty() || device { "session.html".into() } else { format!("{name}.html") }
    }

    fn span(&self) -> Option<(Millis, Millis)> {
        let times = || {
            self.agents.iter().flat_map(|agent| &agent.messages).flat_map(|message| {
                [Some(message.time.created), message.time.completed].into_iter().flatten().filter(|time| *time > 0.0)
            })
        };
        let created = self.agents.first().map(|agent| agent.info.time.created).filter(|time| *time > 0.0);
        let start = times().chain(created).reduce(f64::min)?;
        Some((start, times().reduce(f64::max).unwrap_or(start)))
    }

    /// Files any agent edited, with the lines each edit reported.
    fn files(&self) -> BTreeMap<String, Changed> {
        let mut files: BTreeMap<String, Changed> = BTreeMap::new();
        for agent in &self.agents {
            for (path, lines) in agent.steps().flat_map(edits) {
                let file = files.entry(relative(&path, &agent.info.location.directory)).or_default();
                file.edits += 1;
                if let Some((added, removed)) = lines {
                    file.counted = true;
                    file.added += added;
                    file.removed += removed;
                }
            }
        }
        files
    }
}

impl Agent {
    fn steps(&self) -> impl Iterator<Item = &ToolPart> {
        self.messages.iter().flat_map(|message| match &message.body {
            MessageBody::Assistant(assistant) => assistant.content.as_slice(),
            _ => &[],
        }).filter_map(|part| match part {
            Part::Tool(tool) => Some(tool),
            _ => None,
        })
    }

    fn name(&self) -> &str {
        self.info.agent.as_deref().filter(|name| !name.is_empty()).unwrap_or("agent")
    }

    fn state(&self) -> &'static str {
        match (self.run, self.info.outcome) {
            (run, _) if run.is_live() => "still working",
            (RunState::Failed, _) | (_, Some(Outcome::Failed)) => "failed",
            (RunState::Interrupted, _) | (_, Some(Outcome::Interrupted)) => "stopped",
            _ if self.messages.is_empty() => "not started",
            _ => "finished",
        }
    }
}

#[derive(Default)]
struct Changed {
    edits: usize,
    added: u64,
    removed: u64,
    counted: bool,
}

fn title(info: &SessionInfo) -> &str {
    info.title.as_deref().filter(|title| !title.trim().is_empty()).unwrap_or("Untitled session")
}

fn is_said(message: &Message) -> bool {
    match &message.body {
        MessageBody::User { .. } => true,
        MessageBody::Assistant(assistant) => {
            assistant.content.iter().any(|part| matches!(part, Part::Text { text } if !text.trim().is_empty()))
        }
        _ => false,
    }
}

/// The files one finished edit changed, with lines added and removed when the tool said so.
fn edits(tool: &ToolPart) -> Vec<(String, Option<(u64, u64)>)> {
    let ToolState::Completed { input, metadata, .. } = &tool.state else { return Vec::new() };
    if ToolKind::of(&tool.name) != ToolKind::Edit {
        return Vec::new();
    }
    let path = |value: &Value| {
        ["path", "filePath", "file_path", "file"].iter().find_map(|key| value.get(key)?.as_str()).map(str::to_owned)
    };
    let lines = |value: &Value| {
        let count = |key: &str| value.get(key).and_then(Value::as_u64);
        count("additions").map(|added| (added, count("deletions").unwrap_or_default()))
    };
    let several: Vec<_> = metadata
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|file| Some((path(file).or_else(|| file.as_str().map(str::to_owned))?, lines(file))))
        .collect();
    if !several.is_empty() {
        return several;
    }
    let single = metadata.get("filediff").and_then(lines).or_else(|| lines(metadata));
    path(input).or_else(|| path(metadata)).map(|path| (path, single)).into_iter().collect()
}

/// The path inside the project, with forward slashes.
fn relative(path: &str, directory: &str) -> String {
    let (path, directory) = (path.replace('\\', "/"), directory.replace('\\', "/"));
    let directory = directory.trim_end_matches('/');
    let inside = path
        .get(..directory.len())
        .filter(|start| !directory.is_empty() && start.eq_ignore_ascii_case(directory))
        .and_then(|_| path[directory.len()..].strip_prefix('/'));
    inside.unwrap_or(&path).to_owned()
}

fn folder_name(directory: &str) -> &str {
    directory.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or("project")
}

fn count(number: usize, one: &str, many: &str) -> String {
    if number == 1 { format!("1 {one}") } else { format!("{number} {many}") }
}

/// "45 seconds", "31 minutes", "2 hours 5 minutes".
fn spell_duration(ms: Millis) -> String {
    let seconds = (ms / 1000.0).max(0.0) as usize;
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    match (hours, minutes) {
        (0, 0) => count(seconds, "second", "seconds"),
        (0, minutes) => count(minutes, "minute", "minutes"),
        (hours, 0) => count(hours, "hour", "hours"),
        (hours, minutes) => format!("{} {}", count(hours, "hour", "hours"), count(minutes, "minute", "minutes")),
    }
}

/// "28 December 2026, 18:45 UTC".
fn spell_date(at: Millis) -> String {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
        "December",
    ];
    let seconds = (at / 1000.0) as i64;
    let (days, second) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Days to a calendar date, counting years from March so that leap days come last.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = (month + 2) % 12;
    let year = year_of_era + era * 400 + i64::from(month < 2);
    let name = MONTHS.get(month as usize).copied().unwrap_or_default();
    format!("{day} {name} {year}, {:02}:{:02} UTC", second / 3600, second / 60 % 60)
}

/// "read 3 files, ran 1 command".
fn tally<'a>(steps: impl Iterator<Item = &'a ToolPart>) -> String {
    let mut kinds: Vec<(ToolKind, usize)> = Vec::new();
    for step in steps {
        let kind = ToolKind::of(&step.name);
        match kinds.iter_mut().find(|(known, _)| *known == kind) {
            Some((_, times)) => *times += 1,
            None => kinds.push((kind, 1)),
        }
    }
    let words = kinds.into_iter().map(|(kind, times)| match kind {
        ToolKind::Read => format!("read {}", count(times, "file", "files")),
        ToolKind::Search => format!("searched {}", count(times, "time", "times")),
        ToolKind::Edit => format!("made {}", count(times, "edit", "edits")),
        ToolKind::Shell => format!("ran {}", count(times, "command", "commands")),
        ToolKind::Verify => format!("ran {}", count(times, "check", "checks")),
        ToolKind::Web => format!("opened {}", count(times, "web page", "web pages")),
        ToolKind::Agent => format!("handed out {}", count(times, "task", "tasks")),
        ToolKind::Other => format!("used {}", count(times, "other tool", "other tools")),
    });
    words.collect::<Vec<_>>().join(", ")
}

struct Writer {
    out: String,
    scrub: scrub::Scrub,
    options: Options,
    describe: Describe,
}

/// Writes the page. Slow for a long session, so call it away from the UI thread.
pub fn write(record: &Record, options: Options, owner: &Owner, describe: Describe) -> Page {
    let folders = record.agents.iter().map(|agent| {
        let directory = agent.info.location.directory.clone();
        let name = folder_name(&directory).to_owned();
        (directory, name)
    });
    let scrub = scrub::Scrub::new(owner, folders);
    let mut writer = Writer { out: String::new(), scrub, options, describe };
    writer.page(record);
    Page { hidden: writer.scrub.hidden(), html: writer.out }
}

impl Writer {
    /// Markup of our own. Never pass anything from a session here.
    fn raw(&mut self, html: &str) {
        self.out.push_str(html);
    }

    /// Text from the session.
    fn text(&mut self, text: &str) {
        let clean = self.scrub.clean(text);
        markdown::escape(&clean, &mut self.out);
    }

    fn markdown(&mut self, text: &str) {
        let clean = self.scrub.clean(text);
        markdown::render(&clean, &mut self.out);
    }

    fn page(&mut self, record: &Record) {
        self.raw(HEAD);
        self.raw("<title>");
        self.text(record.title());
        self.raw("</title>\n<style>");
        self.raw(STYLE);
        self.raw("</style>\n</head>\n<body>\n<main>\n");
        self.header(record);
        self.tree(record);
        if let Some(lead) = record.agents.first() {
            self.raw("<section>\n<h2>Conversation</h2>\n");
            self.conversation(lead);
            self.raw("</section>\n");
        }
        self.helpers(record);
        self.files(record);
        self.footer(record);
        self.raw("</main>\n</body>\n</html>\n");
    }

    fn header(&mut self, record: &Record) {
        self.raw("<header>\n<h1>");
        self.text(record.title());
        self.raw("</h1>\n<p class=\"facts\">");
        let mut facts = Vec::new();
        if let Some((start, end)) = record.span() {
            facts.push(spell_date(start));
            facts.push(format!("{} from the first message to the last", spell_duration(end - start)));
        }
        let counts = record.counts();
        facts.push(count(counts.agents, "agent", "agents"));
        facts.push(count(counts.steps, "step", "steps"));
        if self.options.cost {
            let cost: f64 = record.agents.iter().map(|agent| agent.info.cost).sum();
            let tokens: f64 = record.agents.iter().map(|agent| agent.info.tokens.total()).sum();
            facts.push(format!("${cost:.2}"));
            facts.push(format!("{} tokens", thousands(tokens)));
        }
        self.raw(&facts.iter().map(|fact| format!("<span>{fact}</span>")).collect::<Vec<_>>().join(" "));
        self.raw("</p>\n");
        if record.demo {
            self.raw("<p class=\"note\">This is a scripted demo session. No model ran and no file changed.</p>\n");
        }
        if record.agents.iter().any(|agent| agent.run.is_live()) {
            self.raw("<p class=\"note\">Agents were still working when this page was saved.</p>\n");
        }
        if counts.cut > 0 {
            self.raw("<p class=\"note\">Some earlier messages were not loaded in the app and are missing here.</p>\n");
        }
        self.raw("</header>\n");
    }

    fn tree(&mut self, record: &Record) {
        self.raw("<section>\n<h2>Agents</h2>\n<p class=\"facts\">The lead takes the request and can hand parts of it to other agents.</p>\n");
        let mut depth = None;
        for agent in &record.agents {
            match depth {
                Some(before) if agent.depth <= before => {
                    self.raw("</li>\n");
                    for _ in agent.depth..before {
                        self.raw("</ul></li>\n");
                    }
                }
                _ => self.raw("<ul class=\"tree\">\n"),
            }
            depth = Some(agent.depth);
            self.raw("<li><strong>");
            self.text(title(&agent.info));
            self.raw("</strong> <span class=\"facts\"><span>");
            self.text(agent.name());
            self.raw("</span> <span>");
            self.raw(agent.state());
            self.raw("</span>");
            if let Some(model) = agent.info.model.as_ref().filter(|_| !record.demo) {
                self.raw(" <span>");
                self.text(&model.id);
                self.raw("</span>");
            }
            if self.options.cost {
                self.raw(&format!(" <span>${:.2}</span>", agent.info.cost));
            }
            self.raw("</span>");
            let did = tally(agent.steps());
            if !did.is_empty() {
                self.raw(&format!("<br><span class=\"did\">{}</span>", capital(&did)));
            }
        }
        if let Some(depth) = depth {
            self.raw("</li>\n");
            for _ in 0..depth {
                self.raw("</ul></li>\n");
            }
            self.raw("</ul>\n");
        }
        self.raw("</section>\n");
    }

    fn helpers(&mut self, record: &Record) {
        let mut helpers = record.agents.iter().skip(1).filter(|agent| !agent.messages.is_empty()).peekable();
        if helpers.peek().is_none() {
            return;
        }
        self.raw("<section>\n<h2>What the other agents said</h2>\n");
        for agent in helpers {
            self.raw("<details class=\"agent\"><summary>");
            self.text(title(&agent.info));
            self.raw(" <span class=\"facts\"><span>");
            self.text(agent.name());
            self.raw("</span></span></summary>\n");
            self.conversation(agent);
            self.raw("</details>\n");
        }
        self.raw("</section>\n");
    }

    fn conversation(&mut self, agent: &Agent) {
        let mut speaker = String::new();
        // A subagent is asked by its lead, not by the person.
        let person = if agent.depth == 0 { "You" } else { "Task" };
        for message in &agent.messages {
            match &message.body {
                MessageBody::User { text, files } => {
                    self.speaker(&mut speaker, person);
                    self.raw("<div class=\"said\">");
                    self.markdown(text);
                    for file in files {
                        self.raw("<p class=\"facts\"><span>Attached: ");
                        self.text(file.name.as_deref().unwrap_or("a file"));
                        self.raw("</span></p>\n");
                    }
                    self.raw("</div>\n");
                }
                MessageBody::Assistant(assistant) => {
                    let name = if assistant.agent.is_empty() { agent.name() } else { &assistant.agent };
                    self.assistant(assistant, name, &mut speaker);
                }
                MessageBody::Shell { command, output, .. } => {
                    self.speaker(&mut speaker, person);
                    self.raw("<pre><code>$ ");
                    self.text(command);
                    if let Some(output) = output.as_ref().filter(|_| self.options.output) {
                        self.raw("\n");
                        self.text(&output.output);
                    }
                    self.raw("</code></pre>\n");
                }
                MessageBody::Skill { name } => {
                    self.raw("<p class=\"note\">Loaded the skill ");
                    self.text(name);
                    self.raw(".</p>\n");
                }
                MessageBody::Compaction { .. } => {
                    self.raw("<p class=\"note\">The agent summarised the messages above to free up room.</p>\n");
                }
                MessageBody::Idle { outcome, error } => match (outcome, error) {
                    (_, Some(error)) => self.error(error),
                    (Some(Outcome::Interrupted), _) => self.raw("<p class=\"note\">Stopped.</p>\n"),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn assistant(&mut self, assistant: &Assistant, name: &str, speaker: &mut String) {
        let mut parts = assistant.content.as_slice();
        while let Some((part, rest)) = parts.split_first() {
            match part {
                Part::Text { text } if !text.trim().is_empty() => {
                    self.speaker(speaker, name);
                    self.raw("<div class=\"said\">");
                    self.markdown(text);
                    self.raw("</div>\n");
                }
                Part::Tool(_) => {
                    let mut steps = Vec::new();
                    // Thinking between two steps is left out, so it does not split them.
                    let end = parts
                        .iter()
                        .position(|part| matches!(part, Part::Text { text } if !text.trim().is_empty()))
                        .unwrap_or(parts.len());
                    steps.extend(parts[..end].iter().filter_map(|part| match part {
                        Part::Tool(tool) => Some(tool),
                        _ => None,
                    }));
                    self.speaker(speaker, name);
                    self.steps(&steps);
                    parts = &parts[end..];
                    continue;
                }
                _ => {}
            }
            parts = rest;
        }
        if let Some(error) = &assistant.error {
            self.speaker(speaker, name);
            self.error(error);
        }
    }

    fn speaker(&mut self, last: &mut String, now: &str) {
        if last == now {
            return;
        }
        now.clone_into(last);
        self.raw("<h3 class=\"who\">");
        self.text(&capital(now));
        self.raw("</h3>\n");
    }

    fn error(&mut self, error: &StructuredError) {
        self.raw("<p class=\"note failed\">Failed: ");
        self.text(&error.message);
        self.raw("</p>\n");
    }

    fn steps(&mut self, steps: &[&ToolPart]) {
        let summary = format!("{}: {}", count(steps.len(), "step", "steps"), tally(steps.iter().copied()));
        self.raw(&format!("<details><summary>{summary}</summary>\n<ol class=\"steps\">\n"));
        for step in steps {
            self.raw("<li>");
            self.text(&(self.describe)(step));
            if let ToolState::Error { error, .. } = &step.state {
                self.raw(" <span class=\"failed\">failed: ");
                self.text(error.message.lines().next().unwrap_or_default());
                self.raw("</span>");
            }
            let output = step.state.text();
            if self.options.output && !output.trim().is_empty() {
                self.raw("\n<pre><code>");
                self.text(&output);
                self.raw("</code></pre>");
            }
            self.raw("</li>\n");
        }
        self.raw("</ol></details>\n");
    }

    fn files(&mut self, record: &Record) {
        self.raw("<section>\n<h2>Changed files</h2>\n");
        let files = record.files();
        if files.is_empty() {
            self.raw("<p>No agent edited a file with its editing tools.</p>\n</section>\n");
            return;
        }
        self.raw("<div class=\"wide\"><table>\n<thead><tr><th>File</th><th>Edits</th><th>Lines</th></tr></thead>\n<tbody>\n");
        for (path, file) in &files {
            self.raw("<tr><td><code>");
            self.text(path);
            self.raw(&format!("</code></td><td>{}</td><td>", file.edits));
            if file.counted {
                self.raw(&format!(
                    "<span class=\"added\">+{}</span> <span class=\"removed\">&minus;{}</span>",
                    file.added, file.removed
                ));
            } else {
                self.raw("not counted");
            }
            self.raw("</td></tr>\n");
        }
        self.raw(
            "</tbody></table></div>\n<p class=\"facts\">Lines are added up over every edit, so a line changed twice \
             counts twice. Files changed by commands are not listed.</p>\n</section>\n",
        );
    }

    fn footer(&mut self, record: &Record) {
        self.raw("<footer>\n<p>Saved from BanyanCode Native. ");
        self.raw(if self.options.output {
            "The agents' thinking was left out. "
        } else {
            "The agents' thinking and what their tools printed were left out. "
        });
        self.raw(
            "The home folder and account name were replaced, and text that looked like a password, a key or an e-mail \
             address was masked.",
        );
        if record.demo {
            self.raw(" The people, files and numbers in this demo are made up.");
        }
        self.raw("</p>\n</footer>\n");
    }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// "1,234,567".
fn thousands(number: f64) -> String {
    let digits = format!("{:.0}", number.max(0.0));
    let mut out = String::new();
    for (ix, c) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The policy stops a browser from running or loading anything, whatever the page holds.
const HEAD: &str = "<!doctype html>
<html lang=\"en\">
<head>
<meta charset=\"utf-8\">
<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\">
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">
<meta name=\"referrer\" content=\"no-referrer\">
<meta name=\"color-scheme\" content=\"light dark\">
";

const STYLE: &str = "
:root { color-scheme: light dark; --bg: #ffffff; --panel: #f5f5f5; --line: #dddddd; --text: #1a1a1a; --muted: #5c5c5c; --link: #1f66d0; --added: #2c7a45; --removed: #b03a30; }
@media (prefers-color-scheme: dark) { :root { --bg: #181818; --panel: #222222; --line: #3a3a3a; --text: #ececec; --muted: #a6a6a6; --link: #7ab0ff; --added: #7cc38a; --removed: #ec8075; } }
* { box-sizing: border-box; }
body { margin: 0; background: var(--bg); color: var(--text); font: 16px/1.6 system-ui, -apple-system, 'Segoe UI', sans-serif; overflow-wrap: anywhere; }
main { max-width: 780px; margin: 0 auto; padding: 48px 24px 64px; }
h1 { font-size: 30px; line-height: 1.25; margin: 0 0 8px; }
h2 { font-size: 20px; line-height: 1.3; margin: 48px 0 12px; padding-top: 20px; border-top: 1px solid var(--line); }
h3, h4, h5, h6 { font-size: 16px; line-height: 1.4; margin: 20px 0 6px; }
.said h3 { font-size: 18px; }
.who { color: var(--muted); font-size: 14px; margin: 28px 0 4px; }
p { margin: 0 0 12px; }
a { color: var(--link); }
ul, ol { margin: 0 0 12px; padding-left: 24px; }
li { margin: 3px 0; }
.facts, .did { color: var(--muted); font-size: 14px; }
.facts > span:not(:last-child)::after { content: ' \\00b7'; }
.note { color: var(--muted); font-size: 14px; border-left: 3px solid var(--line); padding-left: 12px; }
.tree { list-style: none; padding-left: 0; }
.tree .tree { margin: 6px 0 0; padding-left: 20px; border-left: 1px solid var(--line); }
.tree li { margin: 8px 0; }
details { margin: 0 0 12px; border: 1px solid var(--line); border-radius: 6px; }
summary { padding: 8px 12px; cursor: pointer; font-size: 14px; color: var(--muted); }
summary:focus-visible, a:focus-visible { outline: 2px solid var(--link); outline-offset: 2px; }
.agent { padding: 0 16px; }
.agent > summary { margin: 0 -16px; padding: 10px 16px; font-size: 16px; color: var(--text); }
.agent[open] > summary { border-bottom: 1px solid var(--line); }
.agent .who { margin-top: 16px; }
.steps { margin: 0; padding: 0 12px 10px 38px; font-size: 14px; }
code, pre { font-family: ui-monospace, 'Cascadia Mono', Consolas, Menlo, monospace; }
code { font-size: 0.9em; background: var(--panel); padding: 1px 4px; border-radius: 4px; }
pre { margin: 0 0 12px; padding: 12px; background: var(--panel); border: 1px solid var(--line); border-radius: 6px; font-size: 14px; line-height: 1.5; overflow-x: auto; overflow-wrap: normal; }
pre code { padding: 0; background: none; font-size: 1em; }
.steps pre { margin: 6px 0; font-size: 13px; max-height: 420px; }
blockquote { margin: 0 0 12px; padding-left: 14px; border-left: 3px solid var(--line); color: var(--muted); }
hr { border: 0; border-top: 1px solid var(--line); margin: 20px 0; }
.wide { overflow-x: auto; margin: 0 0 12px; }
table { border-collapse: collapse; font-size: 14px; min-width: 50%; }
th, td { text-align: left; vertical-align: top; padding: 6px 14px 6px 0; border-bottom: 1px solid var(--line); }
th { color: var(--muted); font-weight: 600; }
.added { color: var(--added); }
.removed, .failed { color: var(--removed); }
footer { margin-top: 48px; padding-top: 16px; border-top: 1px solid var(--line); color: var(--muted); font-size: 14px; }
@media print {
  :root { --bg: #ffffff; --panel: #f5f5f5; --line: #cccccc; --text: #000000; --muted: #444444; --link: #000000; --added: #1e5c33; --removed: #8a2a22; }
  body { font-size: 11pt; }
  main { max-width: none; padding: 0; }
  pre, .steps pre { white-space: pre-wrap; max-height: none; }
  h1, h2, h3, summary { break-after: avoid; }
  tr, li { break-inside: avoid; }
  details::details-content { content-visibility: visible; block-size: auto; }
}
";

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn describe(tool: &ToolPart) -> String {
        format!("{} {}", tool.name, tool.state.input().and_then(|input| input.get("path")?.as_str()).unwrap_or_default())
    }

    fn demo() -> Record {
        let seed = crate::demo::seed(1_798_483_500_000.0);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (id, messages) in &seed.messages {
            store.set_messages(id, messages.clone(), None);
        }
        Record::gather(&store, &seed.active, true).unwrap()
    }

    fn session(title: &str, directory: &str, messages: Value) -> Record {
        let info: SessionInfo =
            serde_json::from_value(json!({"id": "ses_1", "title": title, "agent": title, "location": {"directory": directory}}))
                .unwrap();
        let messages: Vec<Message> = serde_json::from_value(messages).unwrap();
        let mut store = Store::default();
        store.set_sessions(vec![info]);
        store.set_messages(&"ses_1".into(), messages, None);
        Record::gather(&store, "ses_1", false).unwrap()
    }

    fn html(record: &Record, options: Options) -> String {
        write(record, options, &Owner::default(), describe).html
    }

    /// Every opened element is closed in the right order.
    fn assert_balanced(html: &str) {
        let mut open: Vec<&str> = Vec::new();
        for tag in html.split('<').skip(1).filter(|tag| !tag.starts_with('!')) {
            let name = tag.trim_start_matches('/').split([' ', '>', '\n']).next().unwrap();
            if ["meta", "br", "hr"].contains(&name) {
                continue;
            }
            if tag.starts_with('/') {
                assert_eq!(open.pop(), Some(name));
            } else {
                open.push(name);
            }
        }
        assert!(open.is_empty(), "left open: {open:?}");
    }

    #[test]
    fn writes_the_demo_session() {
        let record = demo();
        let page = html(&record, Options::default());
        assert_balanced(&page);
        for part in ["<h1>Add passkey sign-in</h1>", "Find every place that reads the session cookie", "scripted demo", "Changed files", "<details>"] {
            assert!(page.contains(part), "{part}");
        }
        assert_eq!(page.matches("<ul class=\"tree\">").count(), 2);
        assert_eq!(record.file_name(), "add-passkey-sign-in.html");
        assert_eq!(record.counts().agents, 5);
    }

    #[test]
    fn needs_nothing_but_the_file() {
        let page = html(&demo(), Options { cost: true, output: true });
        for bad in ["<script", "<link", "<img", "<iframe", "@import", "url(", " src=", "gradient", "shadow"] {
            assert!(!page.contains(bad), "{bad}");
        }
        assert!(page.contains("default-src 'none'"));
    }

    #[test]
    fn cost_and_output_are_only_there_when_asked_for() {
        let record = demo();
        let (plain, full) = (html(&record, Options::default()), html(&record, Options { cost: true, output: true }));
        assert!(!plain.contains("tokens</span>") && full.contains("tokens</span>"));
        assert!(!plain.contains("9 matches in 6 files") && full.contains("9 matches in 6 files"));
        assert_balanced(&full);
    }

    #[test]
    fn nothing_from_the_session_becomes_markup() {
        let bad = "</title></style><script>alert(1)</script>\" onload='x' \u{202e}";
        let tool = |state: Value| json!({"type": "tool", "id": "t", "name": "edit", "state": state});
        let record = session(
            bad,
            "/work/x",
            json!([
                {"id": "a", "type": "user", "text": bad, "files": [{"name": bad}]},
                {"id": "b", "type": "shell", "command": bad, "output": {"output": bad}},
                {"id": "c", "type": "skill", "name": bad},
                {"id": "d", "type": "assistant", "agent": bad, "error": {"message": bad}, "content": [
                    {"type": "text", "text": format!("# {bad}\n\n| {bad} |\n| --- |\n\n- {bad}\n\n[{bad}](https://a.b/{bad})")},
                    tool(json!({"status": "completed", "input": {"path": bad}, "content": [{"type": "text", "text": bad}]})),
                    tool(json!({"status": "error", "input": {"path": bad}, "error": {"message": bad}})),
                ]},
                {"id": "e", "type": "idle", "error": {"message": bad}},
            ]),
        );
        let page = html(&record, Options { cost: true, output: true });
        assert_balanced(&page);
        assert!(!page.contains("<script") && !page.contains('\u{202e}'));
        assert_eq!((page.matches("</style>").count(), page.matches("</title>").count()), (1, 1));
        let body = page.split_once("<body>").unwrap().1;
        assert!(!body.split('<').skip(1).any(|tag| tag.split('>').next().unwrap().contains("onload='")));
    }

    #[test]
    fn hides_the_home_folder_the_user_and_secrets() {
        let record = session(
            "Fix login for ekta",
            r"C:\Users\ekta\code\harbor",
            json!([
                {"id": "a", "type": "user", "text": r"See C:\Users\ekta\notes.txt, the key is API_KEY=abc123def456"},
                {"id": "b", "type": "assistant", "content": [
                    {"type": "tool", "id": "t", "name": "edit", "state": {"status": "completed",
                        "input": {"path": r"C:\Users\ekta\code\harbor\src\login.ts"}, "metadata": {"additions": 3, "deletions": 1}}},
                ]},
            ]),
        );
        let owner = Owner { home: Some(r"C:\Users\ekta".into()), user: Some("ekta".into()) };
        let page = write(&record, Options::default(), &owner, describe);
        assert!(!page.html.contains("ekta") && !page.html.contains("abc123def456"));
        assert!(page.html.contains("<code>src/login.ts</code>") && page.html.contains("+3"));
        assert_eq!(page.hidden, 1);
    }

    #[test]
    fn file_names_work_on_windows() {
        let name = |title: &str| session(title, "", json!([])).file_name();
        assert_eq!(name("Fix: a/b\\c? <x>"), "fix-a-b-c-x.html");
        assert_eq!(name("CON"), "session.html");
        assert_eq!(name("LPT1"), "session.html");
        assert_eq!(name("///"), "session.html");
        assert_eq!(name(""), "untitled-session.html");
        assert!(name(&"é".repeat(500)).len() < 80);
    }

    #[test]
    fn spells_dates_and_durations() {
        assert_eq!(spell_date(0.0), "1 January 1970, 00:00 UTC");
        assert_eq!(spell_date(951_782_400_000.0), "29 February 2000, 00:00 UTC");
        assert_eq!(spell_date(1_798_483_500_000.0), "28 December 2026, 18:45 UTC");
        assert_eq!(spell_duration(1_000.0), "1 second");
        assert_eq!(spell_duration(31.5 * 60_000.0), "31 minutes");
        assert_eq!(spell_duration(125.0 * 60_000.0), "2 hours 5 minutes");
        assert_eq!(thousands(1_234_567.0), "1,234,567");
    }

    #[test]
    fn says_so_when_messages_are_missing() {
        let mut record = session("x", "", json!([]));
        record.agents[0].cut = true;
        assert!(html(&record, Options::default()).contains("missing here"));
    }
}
