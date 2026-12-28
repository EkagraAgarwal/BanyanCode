//! Looks at what BanyanCode needs on this computer and says what is wrong in plain words.
//!
//! [`gather`] collects facts, [`judge`] turns them into checks and [`report`] into text to share.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use reqwest::Url;

use crate::api::Api;
use crate::discovery::{self, Endpoint, Registration};
use crate::runtime;

pub const INSTALL: &str = "npm install -g banyancode";
pub const START: &str = "banyancode service start";
pub const RESTART: &str = "banyancode service restart";
pub const LOGIN: &str = "banyancode auth login";
pub const GIT_INIT: &str = "git init";
const FIRST_COMMIT: &str = "git commit --allow-empty -m \"First commit\"";

const TOOL_TIMEOUT: Duration = Duration::from_secs(15);
const SERVER_TIMEOUT: Duration = Duration::from_secs(3);
/// The first question about a folder waits until the service has loaded its plugins.
const CATALOG_TIMEOUT: Duration = Duration::from_secs(20);

/// A command line program this app or its agents call.
#[derive(Clone, Debug, PartialEq)]
pub enum Tool {
    Missing,
    /// It is there, and `--version` failed or took too long.
    Silent,
    Found {
        version: Option<String>,
    },
}

impl Tool {
    pub fn there(&self) -> bool {
        *self != Self::Missing
    }

    pub fn version(&self) -> Option<&str> {
        match self {
            Self::Found { version } => version.as_deref(),
            _ => None,
        }
    }
}

/// The file in which the service leaves its address.
#[derive(Clone, Debug, PartialEq)]
pub enum Record {
    Missing,
    Unreadable(PathBuf),
    Found(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Server {
    /// Nothing says where a server would be.
    Unknown,
    /// The address is not one this app can use.
    BadAddress(String),
    Silent(String),
    WrongPassword(String),
    Answered {
        url: String,
        version: String,
        port: Option<u16>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Catalog {
    pub providers: usize,
    pub models: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Folder {
    Missing,
    /// A folder without version control.
    Plain,
    /// A repository without a commit.
    Unborn,
    #[default]
    Ready,
    /// Git refuses it because another account owns it.
    Refused,
    /// The folder is there, and git is not installed to say more.
    Unsure,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Service {
    /// The scripted demo talks to no service.
    Demo,
    Real {
        /// BANYANCODE_SERVER_URL without any user name or password in it.
        address: Option<String>,
        record: Record,
        server: Server,
        catalog: Option<Catalog>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    pub command: Tool,
    pub git: Tool,
    pub service: Service,
    /// The open project, or None in the demo, whose project is made up.
    pub project: Option<(String, Folder)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Good,
    Attention,
    Problem,
    Unknown,
}

impl Mark {
    pub fn word(self) -> &'static str {
        match self {
            Self::Good => "Good",
            Self::Attention => "Look at this",
            Self::Problem => "Problem",
            Self::Unknown => "Not known",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Command,
    Service,
    Models,
    Project,
}

impl Group {
    pub const ALL: [Self; 4] = [Self::Command, Self::Service, Self::Models, Self::Project];

    pub fn title(self) -> &'static str {
        match self {
            Self::Command => "Tools",
            Self::Service => "Background service",
            Self::Models => "Models",
            Self::Project => "Project folder",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fix {
    pub text: String,
    /// Something to paste into a terminal.
    pub command: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    /// Stays the same between runs, whatever the finding is.
    pub id: &'static str,
    pub group: Group,
    pub title: &'static str,
    pub mark: Mark,
    pub finding: String,
    pub fix: Option<Fix>,
}

/// Collects every fact. In the demo only the tools are looked at.
pub async fn gather(directory: String, demo: bool) -> Facts {
    runtime::spawn(async move {
        let project = async {
            if demo {
                return None;
            }
            let folder = look_at(Path::new(&directory)).await;
            Some((directory.clone(), folder))
        };
        let service = async {
            if demo {
                return Service::Demo;
            }
            ask_service(&directory).await
        };
        let (command, git, service, project) = tokio::join!(command(), version("git"), service, project);
        Facts { command, git, service, project }
    })
    .await
}

/// Whether the `banyancode` command is installed.
pub async fn installed() -> Tool {
    runtime::spawn(command()).await
}

/// Whether a program answers to `--version`.
pub async fn tool(program: &'static str) -> Tool {
    runtime::spawn(version(program)).await
}

pub async fn folder(directory: String) -> Folder {
    runtime::spawn(async move { look_at(Path::new(&directory)).await }).await
}

async fn command() -> Tool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    match discovery::executable(std::env::split_paths(&path)) {
        Some(program) => version(program).await,
        None => Tool::Missing,
    }
}

async fn version(program: impl AsRef<OsStr>) -> Tool {
    match run(program, &["--version"], None).await {
        Ran::Missing => Tool::Missing,
        Ran::Done { good: true, out, .. } => Tool::Found { version: version_in(&out) },
        Ran::Done { .. } | Ran::Failed => Tool::Silent,
    }
}

enum Ran {
    Missing,
    /// It could not run or did not finish in time.
    Failed,
    Done {
        good: bool,
        out: String,
        error: String,
    },
}

async fn run(program: impl AsRef<OsStr>, args: &[&str], dir: Option<&Path>) -> Ran {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        // Git's own words are read below, so they must not be translated.
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    match tokio::time::timeout(TOOL_TIMEOUT, command.output()).await {
        Ok(Ok(output)) => Ran::Done {
            good: output.status.success(),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            error: String::from_utf8_lossy(&output.stderr).into_owned(),
        },
        Ok(Err(error)) if error.kind() == ErrorKind::NotFound => Ran::Missing,
        Ok(Err(_)) | Err(_) => Ran::Failed,
    }
}

async fn look_at(dir: &Path) -> Folder {
    if !tokio::fs::metadata(dir).await.is_ok_and(|entry| entry.is_dir()) {
        return Folder::Missing;
    }
    match run("git", &["rev-parse", "--is-inside-work-tree"], Some(dir)).await {
        Ran::Missing | Ran::Failed => Folder::Unsure,
        Ran::Done { good: true, out, .. } if out.trim() == "true" => {
            match run("git", &["rev-parse", "--quiet", "--verify", "HEAD"], Some(dir)).await {
                Ran::Done { good: false, .. } => Folder::Unborn,
                _ => Folder::Ready,
            }
        }
        Ran::Done { error, .. } if error.contains("dubious ownership") => Folder::Refused,
        Ran::Done { .. } => Folder::Plain,
    }
}

async fn ask_service(directory: &str) -> Service {
    let address = discovery::env("BANYANCODE_SERVER_URL");
    let (record, found) = match discovery::registration_path() {
        Some(path) => read_record(path).await,
        None => (Record::Missing, None),
    };
    let target = match &address {
        Some(url) => Some((url.clone(), discovery::env("BANYANCODE_SERVER_PASSWORD"))),
        None => found.map(|found| (found.url, found.password)),
    };
    let (server, api) = match target {
        Some((url, password)) => ask_server(url, password).await,
        None => (Server::Unknown, None),
    };
    let catalog = match api {
        Some(api) => catalog(&api, directory).await,
        None => None,
    };
    Service::Real { address: address.map(|url| bare(&url)), record, server, catalog }
}

async fn read_record(path: PathBuf) -> (Record, Option<Registration>) {
    match tokio::fs::read(&path).await {
        Err(error) if error.kind() == ErrorKind::NotFound => (Record::Missing, None),
        Err(_) => (Record::Unreadable(path), None),
        Ok(bytes) => match serde_json::from_slice::<Registration>(&bytes) {
            Ok(found) => (Record::Found(path), Some(found)),
            Err(_) => (Record::Unreadable(path), None),
        },
    }
}

async fn ask_server(url: String, password: Option<String>) -> (Server, Option<Api>) {
    let shown = bare(&url);
    let Ok(api) = Api::new(Endpoint { url, username: "opencode".into(), password, version: None }) else {
        return (Server::BadAddress(shown), None);
    };
    match api.probe(SERVER_TIMEOUT).await {
        Ok(info) => {
            let port = Url::parse(&shown).ok().and_then(|url| url.port_or_known_default());
            (Server::Answered { url: shown, version: info.version, port }, Some(api))
        }
        Err(error) if error.status == Some(401) => (Server::WrongPassword(shown), None),
        Err(_) => (Server::Silent(shown), None),
    }
}

async fn catalog(api: &Api, directory: &str) -> Option<Catalog> {
    let both = async { tokio::try_join!(api.providers(directory), api.models(directory)) };
    let (providers, models) = tokio::time::timeout(CATALOG_TIMEOUT, both).await.ok()?.ok()?;
    let models = models.iter().filter(|model| model.enabled).count();
    Some(Catalog { providers: providers.len(), models })
}

/// The first word that looks like a version, without a leading `v`.
fn version_in(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|word| word.strip_prefix('v').unwrap_or(word))
        .find(|word| *word == "local" || word.starts_with(|first: char| first.is_ascii_digit()))
        .map(str::to_owned)
}

/// An address without a user name, a password or a query, any of which can hold a secret.
fn bare(url: &str) -> String {
    let Ok(mut parsed) = Url::parse(url) else { return "an address that cannot be read".into() };
    if parsed.set_username("").is_err() || parsed.set_password(None).is_err() {
        return format!("a {} address without a host", parsed.scheme());
    }
    parsed.set_query(None);
    parsed.set_fragment(None);
    parsed.as_str().trim_end_matches('/').to_owned()
}

fn check(id: &'static str, group: Group, title: &'static str, mark: Mark, finding: impl Into<String>) -> Check {
    Check { id, group, title, mark, finding: finding.into(), fix: None }
}

impl Check {
    fn fix(mut self, text: impl Into<String>, command: Option<&str>) -> Self {
        self.fix = Some(Fix { text: text.into(), command: command.map(str::to_owned) });
        self
    }
}

/// What the facts mean. The order is the order a newcomer should fix things in.
pub fn judge(facts: &Facts) -> Vec<Check> {
    let mut checks = vec![judge_command(&facts.command), judge_git(&facts.git)];
    match &facts.service {
        Service::Demo => checks.push(check(
            "server",
            Group::Service,
            "Server",
            Mark::Unknown,
            "The demo uses no service, so the service and its models were not checked.",
        )),
        Service::Real { address, record, server, catalog } => {
            checks.push(judge_address(address.as_deref()));
            if address.is_none() {
                checks.push(judge_record(record, &facts.command));
            }
            checks.push(judge_server(server, address.is_some(), &facts.command));
            checks.extend(judge_match(server, address.is_some(), &facts.command));
            checks.push(judge_catalog(server, *catalog));
        }
    }
    match &facts.project {
        Some((directory, folder)) => checks.extend(judge_folder(directory, *folder)),
        None => checks.push(check(
            "folder",
            Group::Project,
            "Folder",
            Mark::Unknown,
            "The demo's project is made up, so no folder was checked.",
        )),
    }
    checks
}

fn judge_command(tool: &Tool) -> Check {
    let check = |mark, finding: String| check("command", Group::Command, "banyancode command", mark, finding);
    match tool {
        Tool::Missing => check(Mark::Problem, "The banyancode command was not found on the PATH.".into()).fix(
            "Install it with npm, which comes with Node.js. Restart this app afterwards so it sees the new PATH.",
            Some(INSTALL),
        ),
        Tool::Silent => {
            check(Mark::Attention, "The banyancode command is there, but it did not tell its version.".into())
                .fix("Run it in a terminal to see what it says. Installing it again may help.", Some(INSTALL))
        }
        Tool::Found { version: Some(version) } => check(Mark::Good, format!("Version {version} is installed.")),
        Tool::Found { version: None } => check(Mark::Good, "It is installed. It printed no version.".into()),
    }
}

fn judge_git(tool: &Tool) -> Check {
    let check = |mark, finding: String| check("git", Group::Command, "git", mark, finding);
    match tool {
        Tool::Missing => check(Mark::Problem, "Git was not found on the PATH.".into()).fix(
            "Install git from git-scm.com, then restart this app. Reviewing and undoing changes need it.",
            None,
        ),
        Tool::Silent => check(Mark::Attention, "Git is there, but it did not tell its version.".into())
            .fix("Run this in a terminal to see what it says.", Some("git --version")),
        Tool::Found { version: Some(version) } => check(Mark::Good, format!("Version {version} is installed.")),
        Tool::Found { version: None } => check(Mark::Good, "It is installed. It printed no version.".into()),
    }
}

fn judge_address(address: Option<&str>) -> Check {
    let check = |finding: String| check("address", Group::Service, "BANYANCODE_SERVER_URL", Mark::Good, finding);
    match address {
        Some(url) => check(format!("It is set, so this app uses {url} and looks for no other server.")),
        None => check("It is not set, so this app finds the service on this computer by itself.".into()),
    }
}

fn judge_record(record: &Record, command: &Tool) -> Check {
    let check = |mark, finding: String| check("record", Group::Service, "Registration file", mark, finding);
    match record {
        Record::Found(path) => check(Mark::Good, format!("{} is there and can be read.", path.display())),
        Record::Missing => {
            let check = check(Mark::Attention, "There is no registration file, so no service has started yet.".into());
            if command.there() {
                return check.fix("Start the service. It writes this file.", Some(START));
            }
            check.fix("Install the banyancode command first. The service writes this file when it starts.", None)
        }
        Record::Unreadable(path) => check(Mark::Problem, format!("{} cannot be read.", path.display()))
            .fix("Restart the service. It writes the file again.", Some(RESTART)),
    }
}

fn judge_server(server: &Server, chosen: bool, command: &Tool) -> Check {
    let check = |mark, finding: String| check("server", Group::Service, "Server", mark, finding);
    match server {
        Server::Answered { url, version, port } => {
            let version = if version.is_empty() { "It named no version".into() } else { format!("Version {version}") };
            let port = port.map(|port| format!(", port {port}")).unwrap_or_default();
            check(Mark::Good, format!("It answers at {url}. {version}{port}."))
        }
        Server::Unknown => {
            let check = check(Mark::Problem, "The service is not running.".into());
            if command.there() {
                return check.fix("Start it. This app also starts it when you press Try again.", Some(START));
            }
            check.fix("Install the banyancode command first. This app then starts the service by itself.", None)
        }
        Server::Silent(url) if chosen => check(Mark::Problem, format!("Nothing answered at {url}.")).fix(
            "Start that server, correct BANYANCODE_SERVER_URL, or remove it to use the service on this computer.",
            None,
        ),
        Server::Silent(url) => {
            let check = check(Mark::Problem, format!("Nothing answered at {url}. The service has probably stopped."));
            if command.there() {
                return check.fix("Start it again.", Some(START));
            }
            check.fix("Install the banyancode command first. This app then starts the service by itself.", None)
        }
        Server::BadAddress(url) => check(Mark::Problem, format!("This app cannot use {url}."))
            .fix("Set BANYANCODE_SERVER_URL to an address that starts with http://, or remove it.", None),
        Server::WrongPassword(url) if chosen => {
            check(Mark::Problem, format!("The server at {url} did not accept the password."))
                .fix("Set BANYANCODE_SERVER_PASSWORD to that server's password.", None)
        }
        Server::WrongPassword(url) => {
            check(Mark::Problem, format!("The server at {url} did not accept the password in the registration file."))
                .fix("Restart the service. This stops agents that are working.", Some(RESTART))
        }
    }
}

/// Compares the running service with the installed command. A server elsewhere may well differ.
fn judge_match(server: &Server, chosen: bool, command: &Tool) -> Option<Check> {
    let Server::Answered { version: running, .. } = server else { return None };
    let installed = command.version().filter(|_| !chosen && !running.is_empty())?;
    let check = |mark, finding: String| check("versions", Group::Service, "Versions match", mark, finding);
    if installed == running {
        return Some(check(Mark::Good, format!("The service and the command are both version {running}.")));
    }
    let finding = format!("The service runs version {running}, and the installed command is version {installed}.");
    Some(
        check(Mark::Attention, finding).fix(
            "Restart the service to run the installed version. This stops agents that are working.",
            Some(RESTART),
        ),
    )
}

fn judge_catalog(server: &Server, catalog: Option<Catalog>) -> Check {
    let check = |mark, finding: String| check("models", Group::Models, "Providers and models", mark, finding);
    if !matches!(server, Server::Answered { .. }) {
        return check(Mark::Unknown, "Only a running service can list them.".into());
    }
    let login = "Connect a provider. It asks for a key or opens your browser. Then check again.";
    match catalog {
        None => check(Mark::Unknown, "The service did not list them in time.".into())
            .fix("Check again in a moment. A service that just started needs time to load.", None),
        Some(Catalog { providers: 0, .. }) => {
            check(Mark::Problem, "No provider is set up, so no agent can answer.".into()).fix(login, Some(LOGIN))
        }
        Some(Catalog { providers, models: 0 }) => {
            let finding = format!("{} set up, but no model is switched on.", are(providers, "provider"));
            check(Mark::Problem, finding)
                .fix("Connect another provider, or look at which models your configuration turns off.", Some(LOGIN))
        }
        Some(Catalog { providers, models }) => {
            check(Mark::Good, format!("{} set up, with {}.", are(providers, "provider"), count(models, "model")))
        }
    }
}

fn judge_folder(directory: &str, folder: Folder) -> Vec<Check> {
    let place = |mark, finding: String| check("folder", Group::Project, "Folder", mark, finding);
    let repository = |mark, finding: &str| check("repository", Group::Project, "Git repository", mark, finding);
    if folder == Folder::Missing {
        let finding = if directory.is_empty() {
            "No project folder is open.".to_owned()
        } else {
            format!("{directory} is not a folder on this computer.")
        };
        return vec![
            place(Mark::Problem, finding)
                .fix("Choose another folder from the project menu above the session list.", None),
        ];
    }
    let there = place(Mark::Good, format!("{directory} is there."));
    let rest = match folder {
        Folder::Ready => repository(Mark::Good, "It is a git repository with at least one commit."),
        Folder::Unborn => repository(Mark::Attention, "It is a git repository, but nothing is committed yet.").fix(
            "Make a first commit, so changes can be compared with it. Run this in the project folder.",
            Some(FIRST_COMMIT),
        ),
        Folder::Plain => repository(Mark::Attention, "It is not a git repository.").fix(
            "Review and undo need git. Run this in the project folder, then make a first commit.",
            Some(GIT_INIT),
        ),
        Folder::Refused => {
            let trust = trust_command(directory);
            repository(Mark::Attention, "Git does not open it, because another account on this computer owns it.")
                .fix("If you trust this folder, tell git so.", trust.as_deref())
        }
        Folder::Unsure | Folder::Missing => {
            repository(Mark::Unknown, "Git did not answer, so this could not be checked.")
        }
    };
    vec![there, rest]
}

/// None when the path holds characters a shell would read inside quotes.
fn trust_command(directory: &str) -> Option<String> {
    let risky: &[char] = if cfg!(windows) { &['"', '%', '`', '$'] } else { &['"', '\\', '`', '$', '!'] };
    // Git wants forward slashes here on Windows too.
    let path = if cfg!(windows) { directory.replace('\\', "/") } else { directory.to_owned() };
    (!directory.contains(risky) && !directory.contains(char::is_control))
        .then(|| format!("git config --global --add safe.directory \"{path}\""))
}

fn count(n: usize, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
}

fn are(n: usize, what: &str) -> String {
    format!("{} {}", count(n, what), if n == 1 { "is" } else { "are" })
}

/// One line that sums the checks up.
pub fn summary(checks: &[Check]) -> String {
    let of = |mark| checks.iter().filter(|check| check.mark == mark).count();
    let look = |n: usize| format!("{} to look at", count(n, "thing"));
    match (of(Mark::Problem), of(Mark::Attention), of(Mark::Unknown)) {
        (0, 0, 0) => "Everything checked here is fine.".into(),
        (0, 0, unknown) => format!("Nothing is wrong. {} could not be checked.", count(unknown, "thing")),
        (0, look_at, _) => format!("{}. Nothing stops you.", look(look_at)),
        (problems, 0, _) => format!("{} to fix.", count(problems, "problem")),
        (problems, look_at, _) => format!("{} to fix, and {}.", count(problems, "problem"), look(look_at)),
    }
}

/// Plain text to paste into a bug report. The home folder is written as `~`.
pub fn report(checks: &[Check], app_version: &str, home: Option<&str>) -> String {
    let mut text = format!(
        "BanyanCode setup check\nApp: BanyanCode Native {app_version}\nSystem: {} {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    for group in Group::ALL {
        let mut rows = checks.iter().filter(|check| check.group == group).peekable();
        if rows.peek().is_some() {
            let _ = writeln!(text, "\n{}", group.title());
        }
        for check in rows {
            let _ = writeln!(text, "[{}] {}: {}", check.mark.word(), check.title, check.finding);
            if let Some(fix) = &check.fix {
                let command = fix.command.as_ref().map(|command| format!(" ({command})")).unwrap_or_default();
                let _ = writeln!(text, "    {}{command}", fix.text);
            }
        }
    }
    tidy(&text, home)
}

/// Writes the home folder as `~`, whichever slashes it is spelled with. `/home/ann` in `/home/anna` stays.
pub fn tidy(text: &str, home: Option<&str>) -> String {
    let Some(home) = home.map(|home| home.trim_end_matches(['/', '\\'])).filter(|home| !home.is_empty()) else {
        return text.to_owned();
    };
    let same = |a: char, b: char| {
        let slash = |c: char| c == '/' || c == '\\';
        a == b || (slash(a) && slash(b)) || (cfg!(windows) && a.to_lowercase().eq(b.to_lowercase()))
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let mut tail = rest.chars();
        let matches = home.chars().all(|expected| tail.next().is_some_and(|found| same(found, expected)));
        let ends = tail.clone().next().is_none_or(|next| !next.is_alphanumeric() && !matches!(next, '-' | '_'));
        if matches && ends {
            out.push('~');
            rest = tail.as_str();
        } else {
            out.push(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    out
}

/// The user's home folder, for [`tidy`] and [`report`].
pub fn home() -> Option<String> {
    dirs::home_dir().map(|home| home.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(version: &str) -> Tool {
        Tool::Found { version: Some(version.into()) }
    }

    fn answered(version: &str) -> Server {
        Server::Answered { url: "http://127.0.0.1:46272".into(), version: version.into(), port: Some(46272) }
    }

    fn healthy() -> Facts {
        Facts {
            command: found("2.2.5"),
            git: found("2.47.0"),
            service: Service::Real {
                address: None,
                record: Record::Found("/home/ann/.local/state/banyancode/service.json".into()),
                server: answered("2.2.5"),
                catalog: Some(Catalog { providers: 2, models: 14 }),
            },
            project: Some(("/home/ann/work/harbor".into(), Folder::Ready)),
        }
    }

    fn real(address: Option<&str>, record: Record, server: Server, catalog: Option<Catalog>) -> Service {
        Service::Real { address: address.map(str::to_owned), record, server, catalog }
    }

    fn find<'a>(checks: &'a [Check], id: &str) -> &'a Check {
        checks.iter().find(|check| check.id == id).unwrap_or_else(|| panic!("no check {id}"))
    }

    fn command<'a>(checks: &'a [Check], id: &str) -> Option<&'a str> {
        find(checks, id).fix.as_ref()?.command.as_deref()
    }

    #[test]
    fn a_healthy_setup_has_nothing_to_fix() {
        let checks = judge(&healthy());
        assert!(checks.iter().all(|check| check.mark == Mark::Good && check.fix.is_none()), "{checks:#?}");
        assert_eq!(summary(&checks), "Everything checked here is fine.");
        assert!(find(&checks, "server").finding.contains("port 46272"));
        assert_eq!(find(&checks, "models").finding, "2 providers are set up, with 14 models.");
    }

    #[test]
    fn a_computer_without_banyancode_is_told_to_install_it_once() {
        let facts = Facts {
            command: Tool::Missing,
            service: real(None, Record::Missing, Server::Unknown, None),
            ..healthy()
        };
        let checks = judge(&facts);
        assert_eq!(find(&checks, "command").mark, Mark::Problem);
        assert_eq!(command(&checks, "command"), Some(INSTALL));
        // Starting a service that is not installed would only fail.
        assert_eq!(command(&checks, "record"), None);
        assert_eq!(command(&checks, "server"), None);
        assert_eq!(find(&checks, "models").mark, Mark::Unknown);
        assert_eq!(summary(&checks), "2 problems to fix, and 1 thing to look at.");
    }

    #[test]
    fn a_stopped_service_can_be_started() {
        for server in [Server::Unknown, Server::Silent("http://127.0.0.1:1".into())] {
            let facts = Facts { service: real(None, Record::Missing, server, None), ..healthy() };
            let checks = judge(&facts);
            assert_eq!(find(&checks, "server").mark, Mark::Problem);
            assert_eq!(command(&checks, "server"), Some(START));
            assert_eq!(command(&checks, "record"), Some(START));
        }
    }

    #[test]
    fn an_unreadable_registration_asks_for_a_restart() {
        let record = Record::Unreadable("/tmp/service.json".into());
        let checks = judge(&Facts { service: real(None, record, Server::Unknown, None), ..healthy() });
        assert_eq!(find(&checks, "record").mark, Mark::Problem);
        assert_eq!(command(&checks, "record"), Some(RESTART));
    }

    #[test]
    fn a_chosen_server_is_judged_by_its_own_rules() {
        let url = "http://build.example:9000";
        let with = |server| judge(&Facts { service: real(Some(url), Record::Missing, server, None), ..healthy() });
        let silent = with(Server::Silent(url.into()));
        assert!(silent.iter().all(|check| check.id != "record"), "the registration file is not used");
        assert_eq!(command(&silent, "server"), None, "starting the local service would not help");
        assert!(find(&silent, "address").finding.contains(url));
        // A server elsewhere may run another version than the command here.
        assert!(with(answered("1.0.0")).iter().all(|check| check.id != "versions"));
        let refused = with(Server::WrongPassword(url.into()));
        assert!(find(&refused, "server").fix.as_ref().is_some_and(|fix| fix.text.contains("SERVER_PASSWORD")));
        assert_eq!(find(&with(Server::BadAddress("ftp://x".into())), "server").mark, Mark::Problem);
    }

    #[test]
    fn different_versions_are_worth_a_look() {
        let checks = judge(&Facts { command: found("2.3.0"), ..healthy() });
        let versions = find(&checks, "versions");
        assert_eq!(versions.mark, Mark::Attention);
        assert!(versions.finding.contains("2.2.5") && versions.finding.contains("2.3.0"));
        assert_eq!(command(&checks, "versions"), Some(RESTART));
        let unknown = judge(&Facts { command: Tool::Silent, ..healthy() });
        assert!(unknown.iter().all(|check| check.id != "versions"), "an unknown version matches nothing");
        assert_eq!(find(&unknown, "command").mark, Mark::Attention);
    }

    #[test]
    fn models_are_judged_by_what_the_service_lists() {
        let with = |catalog| {
            let record = Record::Found("/s.json".into());
            judge(&Facts { service: real(None, record, answered("2.2.5"), catalog), ..healthy() })
        };
        let none = with(Some(Catalog { providers: 0, models: 0 }));
        assert_eq!(find(&none, "models").mark, Mark::Problem);
        assert_eq!(command(&none, "models"), Some(LOGIN));
        let off = with(Some(Catalog { providers: 1, models: 0 }));
        assert_eq!(find(&off, "models").finding, "1 provider is set up, but no model is switched on.");
        assert_eq!(find(&with(None), "models").mark, Mark::Unknown);
        let one = with(Some(Catalog { providers: 1, models: 1 }));
        assert_eq!(find(&one, "models").finding, "1 provider is set up, with 1 model.");
    }

    #[test]
    fn a_project_folder_is_judged_step_by_step() {
        let with = |folder| judge(&Facts { project: Some(("/work/app".into(), folder)), ..healthy() });
        let missing = with(Folder::Missing);
        assert_eq!(find(&missing, "folder").mark, Mark::Problem);
        assert!(missing.iter().all(|check| check.id != "repository"));
        assert_eq!(command(&with(Folder::Plain), "repository"), Some(GIT_INIT));
        assert_eq!(command(&with(Folder::Unborn), "repository"), Some(FIRST_COMMIT));
        assert_eq!(
            command(&with(Folder::Refused), "repository"),
            Some("git config --global --add safe.directory \"/work/app\"")
        );
        assert_eq!(find(&with(Folder::Unsure), "repository").mark, Mark::Unknown);
        assert_eq!(find(&with(Folder::Ready), "repository").mark, Mark::Good);
        assert_eq!(trust_command("/work/$(rm -rf x)"), None);
    }

    #[test]
    fn the_demo_only_checks_tools() {
        let facts = Facts { git: Tool::Missing, service: Service::Demo, project: None, ..healthy() };
        let checks = judge(&facts);
        assert_eq!(find(&checks, "git").mark, Mark::Problem);
        assert_eq!(find(&checks, "server").mark, Mark::Unknown);
        assert_eq!(find(&checks, "folder").mark, Mark::Unknown);
        assert_eq!(summary(&judge(&Facts { git: found("2"), ..facts })), "Nothing is wrong. 2 things could not be checked.");
    }

    #[test]
    fn everything_that_is_not_good_says_what_to_do_or_that_it_is_unknown() {
        let servers = [
            Server::Unknown,
            Server::BadAddress("x".into()),
            Server::Silent("x".into()),
            Server::WrongPassword("x".into()),
            answered("1"),
        ];
        let folders =
            [Folder::Missing, Folder::Plain, Folder::Unborn, Folder::Refused, Folder::Unsure, Folder::Ready];
        for command in [Tool::Missing, Tool::Silent, found("2")] {
            for server in &servers {
                for address in [None, Some("http://x")] {
                    for folder in folders {
                        let service = real(address, Record::Unreadable("/s".into()), server.clone(), None);
                        let facts = Facts {
                            command: command.clone(),
                            git: command.clone(),
                            service,
                            project: Some(("/p".into(), folder)),
                        };
                        for check in judge(&facts) {
                            assert!(check.finding.ends_with('.') && !check.finding.contains('!'), "{check:?}");
                            let quiet = matches!(check.mark, Mark::Good | Mark::Unknown);
                            assert!(quiet || check.fix.is_some(), "{check:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn versions_are_read_from_what_tools_print() {
        assert_eq!(version_in("git version 2.43.0\n").as_deref(), Some("2.43.0"));
        assert_eq!(version_in("git version 2.47.1.windows.2").as_deref(), Some("2.47.1.windows.2"));
        assert_eq!(version_in("banyancode v2.2.5\n").as_deref(), Some("2.2.5"));
        assert_eq!(version_in("local\n").as_deref(), Some("local"));
        assert_eq!(version_in("0.0.0-dev-202612").as_deref(), Some("0.0.0-dev-202612"));
        assert_eq!(version_in("no idea"), None);
    }

    #[test]
    fn addresses_lose_their_secrets() {
        assert_eq!(bare("http://ann:sesame@127.0.0.1:4096/?token=abc#x"), "http://127.0.0.1:4096");
        assert_eq!(bare("http://127.0.0.1:4096"), "http://127.0.0.1:4096");
        for url in ["sesame not a url", "data:sesame"] {
            assert!(!bare(url).contains("sesame"));
        }
    }

    #[test]
    fn a_report_hides_the_home_folder_and_keeps_the_rest() {
        let text = report(&judge(&healthy()), "0.1.0", Some("/home/ann"));
        assert!(!text.contains("/home/ann"), "{text}");
        assert!(text.contains("[Good] Folder: ~/work/harbor is there."));
        assert!(text.contains("~/.local/state/banyancode/service.json"));
        assert!(text.contains("\nModels\n"));
        let broken = report(&judge(&Facts { command: Tool::Missing, ..healthy() }), "0.1.0", None);
        assert!(broken.contains("(npm install -g banyancode)"));
        assert!(broken.contains("/home/ann"));
    }

    #[test]
    fn only_the_whole_home_folder_becomes_a_tilde() {
        assert_eq!(tidy("/home/ann/x /home/anna/x /home/ann", Some("/home/ann/")), "~/x /home/anna/x ~");
        assert_eq!(tidy("in C:/Users/Ann/x.", Some(r"C:\Users\Ann")), "in ~/x.");
        assert_eq!(tidy("/home/ann-old é /home/ann.", Some("/home/ann")), "/home/ann-old é ~.");
        assert_eq!(tidy("/a", Some("/")), "/a");
        assert_eq!(tidy("a", None), "a");
    }

    #[test]
    fn a_real_folder_is_read_with_git() {
        let ask = |dir: &Path| futures::executor::block_on(folder(dir.display().to_string()));
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(ask(&dir.path().join("gone")), Folder::Missing);
        if futures::executor::block_on(tool("git")) == Tool::Missing {
            assert_eq!(ask(dir.path()), Folder::Unsure);
            return;
        }
        let git = |args: &[&str]| {
            let set = ["-c", "user.name=Test", "-c", "user.email=test@localhost", "-c", "commit.gpgsign=false"];
            let done = std::process::Command::new("git").args(set).args(args).current_dir(dir.path()).output();
            assert!(done.unwrap().status.success());
        };
        assert_eq!(ask(dir.path()), Folder::Plain);
        git(&["init"]);
        assert_eq!(ask(dir.path()), Folder::Unborn);
        git(&["commit", "--allow-empty", "-m", "First commit"]);
        assert_eq!(ask(dir.path()), Folder::Ready);
    }

    #[test]
    fn a_registration_file_is_missing_broken_or_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("service.json");
        let read = || futures::executor::block_on(runtime::spawn(read_record(path.clone())));
        assert_eq!(read().0, Record::Missing);
        std::fs::write(&path, "{").unwrap();
        assert_eq!(read().0, Record::Unreadable(path.clone()));
        std::fs::write(&path, r#"{"url":"http://127.0.0.1:1","password":"sesame"}"#).unwrap();
        let (record, found) = read();
        assert_eq!(record, Record::Found(path.clone()));
        assert!(!format!("{record:?}").contains("sesame"));
        assert_eq!(found.and_then(|found| found.password).as_deref(), Some("sesame"));
    }

    #[test]
    fn a_server_that_refuses_the_password_is_told_from_a_silent_one() {
        let ask = |url: String| {
            futures::executor::block_on(runtime::spawn(ask_server(url, Some("sesame".into())))).0
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let answers = [
                "HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                "HTTP/1.1 200 OK\r\ncontent-length: 28\r\nconnection: close\r\n\r\n{\"version\":\"2.2.5\",\"pid\":1}\n",
            ];
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]);
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        assert_eq!(ask(url.clone()), Server::WrongPassword(url.clone()));
        assert!(matches!(ask(url.clone()), Server::Answered { version, .. } if version == "2.2.5"));
        server.join().unwrap();
        assert_eq!(ask(url.clone()), Server::Silent(url));
        assert!(matches!(ask("https://127.0.0.1:1".into()), Server::BadAddress(_)));
    }
}
