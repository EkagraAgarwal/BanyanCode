//! Finds the running BanyanCode background service, and starts it when asked.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, anyhow, bail};
use serde::Deserialize;

use crate::api::ApiError;
use crate::model::{ModelRef, ServerInfo};
use crate::runtime;

const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const START_TIMEOUT: Duration = Duration::from_secs(30);
const NOT_INSTALLED: &str = "BanyanCode is not installed. Run npm install -g banyancode, then try again.";

#[derive(Clone)]
pub struct Endpoint {
    pub url: String,
    pub username: String,
    pub password: Option<String>,
    pub version: Option<String>,
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Endpoint")
            .field("url", &self.url)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("version", &self.version)
            .finish()
    }
}

#[derive(Deserialize)]
struct Registration {
    url: String,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    version: Option<String>,
}

/// The healthy service, if there is one. A missing or corrupt registration and a dead server are both `None`.
pub async fn discover() -> anyhow::Result<Option<Endpoint>> {
    Ok(runtime::spawn(find()).await)
}

/// True when the user pointed the app at a server with `BANYANCODE_SERVER_URL`.
pub fn uses_named_server() -> bool {
    named().is_some()
}

/// Ways the managed service can be restarted: stops the service this app manages and starts it again.
pub async fn restart(on_progress: impl Fn(&str) + Send + Sync + 'static) -> anyhow::Result<Endpoint> {
    runtime::spawn(async move {
        if named().is_some() {
            bail!("The app is connected to a server address you set, so it cannot restart that server.");
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let program = executable(std::env::split_paths(&path)).context(NOT_INSTALLED)?;
        on_progress("Restarting the BanyanCode service");

        let log = std::env::temp_dir().join(format!("banyancode-restart-{}.log", std::process::id()));
        let mut command = tokio::process::Command::new(&program);
        command
            .args(["service", "restart"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).map_or_else(|_| Stdio::null(), Stdio::from));
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = command.spawn().with_context(|| format!("Could not run {}.", program.display()))?;

        let deadline = tokio::time::Instant::now() + START_TIMEOUT;
        let mut failure = None;
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                if status.success() {
                    if let Some(endpoint) = find().await {
                        let _ = tokio::fs::remove_file(&log).await;
                        return Ok(endpoint);
                    }
                    failure = Some(None);
                } else {
                    failure = Some(last_line(&log).await);
                }
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let _ = tokio::fs::remove_file(&log).await;
        match failure {
            Some(Some(line)) => bail!("The BanyanCode service did not restart: {line}"),
            Some(None) => {
                bail!("The BanyanCode service did not restart. Run banyancode service restart to see why.")
            }
            None => {
                let _ = child.start_kill();
                bail!("The BanyanCode service did not restart within 30 seconds. Try again in a moment.")
            }
        }
    })
    .await
}

/// Like [`discover`], but runs `banyancode service start` when nothing answers.
pub async fn ensure(on_progress: impl Fn(&str) + Send + Sync + 'static) -> anyhow::Result<Endpoint> {
    runtime::spawn(async move {
        on_progress("Looking for the BanyanCode service");
        if let Some(named) = named() {
            return attach(named).await;
        }
        if let Some(endpoint) = find().await {
            return Ok(endpoint);
        }
        start(&on_progress).await
    })
    .await
}

async fn find() -> Option<Endpoint> {
    if let Some(named) = named() {
        return probe(named).await.ok();
    }
    find_in(state_dir()?).await
}

/// The stable registration first, then a dev build's. Whichever server answers wins.
async fn find_in(dir: PathBuf) -> Option<Endpoint> {
    for file in ["service.json", "service-dev.json"] {
        if let Some(registration) = read_registration(&dir, file).await
            && let Ok(endpoint) = probe(registration).await
        {
            return Some(endpoint);
        }
    }
    None
}

async fn attach(named: Registration) -> anyhow::Result<Endpoint> {
    let url = named.url.clone();
    probe(named).await.map_err(|error| match error.downcast_ref::<ApiError>() {
        Some(ApiError { status: Some(401), .. }) => {
            anyhow!("The server at {url} did not accept the password. Check BANYANCODE_SERVER_PASSWORD.")
        }
        Some(ApiError { status: None, .. }) => {
            anyhow!("No BanyanCode server answered at {url}. Check BANYANCODE_SERVER_URL and the server.")
        }
        _ => error,
    })
}

fn named() -> Option<Registration> {
    Some(Registration {
        url: env("BANYANCODE_SERVER_URL")?,
        password: env("BANYANCODE_SERVER_PASSWORD"),
        version: None,
    })
}

fn state_dir() -> Option<PathBuf> {
    env("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(dirs::home_dir()?.join(".local").join("state")))
        .map(|state| state.join("banyancode"))
}

/// Models marked as favourites in the terminal app, in its order. A missing or odd file means none.
pub async fn favourites() -> Vec<ModelRef> {
    let Some(dir) = state_dir() else { return Vec::new() };
    runtime::spawn(async move { favourites_in(&tokio::fs::read(dir.join("model.json")).await.unwrap_or_default()) })
        .await
}

fn favourites_in(bytes: &[u8]) -> Vec<ModelRef> {
    let kept: serde_json::Value = serde_json::from_slice(bytes).unwrap_or_default();
    let named = |entry: &serde_json::Value| {
        let text = |key: &str| entry.get(key)?.as_str().map(str::to_owned);
        Some(ModelRef { id: text("modelID")?, provider: text("providerID")?, variant: None })
    };
    kept["favorite"].as_array().map(|all| all.iter().filter_map(named).collect()).unwrap_or_default()
}

async fn read_registration(dir: &Path, file: &str) -> Option<Registration> {
    let bytes = tokio::fs::read(dir.join(file)).await.ok()?;
    serde_json::from_slice(&bytes)
        .inspect_err(|error| tracing::debug!(%error, "the service registration is not readable"))
        .ok()
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

async fn probe(registration: Registration) -> anyhow::Result<Endpoint> {
    let endpoint = Endpoint {
        url: registration.url,
        username: "opencode".into(),
        password: registration.password,
        version: registration.version,
    };
    let info: ServerInfo = crate::Api::new(endpoint.clone())?.probe(PROBE_TIMEOUT).await?;
    // Another program may have taken the port of a service that is gone, and any JSON object reads as empty info.
    if info.version.is_empty() && info.pid == 0 {
        bail!("The server at {} is not a BanyanCode service.", endpoint.url);
    }
    Ok(Endpoint { version: Some(info.version).filter(|version| !version.is_empty()).or(endpoint.version), ..endpoint })
}

async fn start(on_progress: &(impl Fn(&str) + Send + Sync)) -> anyhow::Result<Endpoint> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let program = executable(std::env::split_paths(&path)).context(NOT_INSTALLED)?;
    on_progress("Starting the BanyanCode service");

    // A file, not a pipe: the service it spawns would inherit a pipe and keep it open forever.
    let log = std::env::temp_dir().join(format!("banyancode-start-{}.log", std::process::id()));
    let mut command = tokio::process::Command::new(&program);
    command
        .args(["service", "start"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).map_or_else(|_| Stdio::null(), Stdio::from));
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = command.spawn().with_context(|| format!("Could not run {}.", program.display()))?;

    let deadline = tokio::time::Instant::now() + START_TIMEOUT;
    let mut failure = None;
    while tokio::time::Instant::now() < deadline {
        if let Some(endpoint) = find().await {
            let _ = tokio::fs::remove_file(&log).await;
            return Ok(endpoint);
        }
        if let Ok(Some(status)) = child.try_wait()
            && !status.success()
        {
            failure = Some(last_line(&log).await);
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let _ = tokio::fs::remove_file(&log).await;
    match failure {
        Some(Some(line)) => bail!("The BanyanCode service did not start: {line}"),
        Some(None) => bail!("The BanyanCode service did not start. Run banyancode service start to see why."),
        None => bail!("The BanyanCode service did not answer within 30 seconds. Try again in a moment."),
    }
}

async fn last_line(log: &Path) -> Option<String> {
    let text = String::from_utf8_lossy(&tokio::fs::read(log).await.ok()?).into_owned();
    text.lines().map(str::trim).rfind(|line| !line.is_empty()).map(str::to_owned)
}

fn executable(dirs: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    // npm installs a `.cmd` shim on Windows; the extensionless file next to it is a shell script.
    let names: &[&str] = if cfg!(windows) { &["banyancode.exe", "banyancode.cmd"] } else { &["banyancode"] };
    // A setup install without a PATH entry still has the program beside the app.
    let beside = std::env::current_exe().ok().and_then(|app| Some(app.parent()?.to_owned()));
    dirs.chain(beside).flat_map(|dir| names.iter().map(move |name| dir.join(name))).find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_server::FakeServer;

    #[test]
    fn favourites_survive_an_odd_file() {
        assert_eq!(favourites_in(b""), []);
        assert_eq!(favourites_in(b"not json"), []);
        let kept = br#"{"favorite":[{"providerID":"go","modelID":"flash"},{"modelID":7}]}"#;
        assert_eq!(favourites_in(kept), [ModelRef { id: "flash".into(), provider: "go".into(), variant: None }]);
    }

    #[test]
    fn debug_hides_the_password() {
        let endpoint = Endpoint {
            url: "http://127.0.0.1:1".into(),
            username: "opencode".into(),
            password: Some("sesame".into()),
            version: None,
        };
        assert!(!format!("{endpoint:?}").contains("sesame"));
    }

    #[test]
    fn a_program_that_took_over_the_port_is_not_the_service() {
        let found = |body: &'static str| {
            tokio::runtime::Runtime::new().unwrap().block_on(async move {
                let server = FakeServer::start(move |_, peer| peer.reply("200 OK", "application/json", body)).await;
                let endpoint = server.api.endpoint().clone();
                let named = Registration { url: endpoint.url, password: endpoint.password, version: endpoint.version };
                probe(named).await.ok()
            })
        };
        assert!(found("{}").is_none());
        assert!(found(r#"{"status":"ok"}"#).is_none());
        assert!(found("<html></html>").is_none());
        assert_eq!(found(r#"{"version":"1.2.3","pid":7}"#).unwrap().version.as_deref(), Some("1.2.3"));
    }

    #[test]
    fn finds_the_npm_shim() {
        let dir = tempfile::tempdir().unwrap();
        let name = if cfg!(windows) { "banyancode.cmd" } else { "banyancode" };
        std::fs::write(dir.path().join(name), "").unwrap();
        let found = executable([PathBuf::from("missing"), dir.path().to_owned()].into_iter());
        assert_eq!(found, Some(dir.path().join(name)));
    }

    fn answering(status: u16, body: &'static str) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 2048]);
            let head = format!("HTTP/1.1 {status} -\r\ncontent-length: {}\r\n\r\n", body.len());
            stream.write_all((head + body).as_bytes()).unwrap();
        });
        url
    }

    fn reason(url: &str) -> String {
        let named = Registration { url: url.into(), password: Some("wrong".into()), version: None };
        futures::executor::block_on(runtime::spawn(attach(named))).unwrap_err().to_string()
    }

    #[test]
    fn a_named_server_says_why_it_cannot_be_used() {
        let refused = answering(401, r#"{"_tag":"UnauthorizedError","message":"Authentication required"}"#);
        assert_eq!(
            reason(&refused),
            format!("The server at {refused} did not accept the password. Check BANYANCODE_SERVER_PASSWORD.")
        );
        let starting = answering(503, r#"{"version":"1","pid":7,"urls":[],"paths":{"tmp":"/tmp"}}"#);
        assert_eq!(reason(&starting), "The BanyanCode service is starting or stopping. Try again in a moment.");
        assert_eq!(reason("https://example.com"), "The server address must start with http://.");
        let gone = "http://127.0.0.1:1";
        assert_eq!(
            reason(gone),
            format!("No BanyanCode server answered at {gone}. Check BANYANCODE_SERVER_URL and the server.")
        );
    }

    fn registered(dir: &Path, file: &str, url: &str) {
        std::fs::write(dir.join(file), format!(r#"{{"url":"{url}","password":"pw"}}"#)).unwrap();
    }

    fn found_in(dir: &Path) -> Option<Endpoint> {
        futures::executor::block_on(runtime::spawn(find_in(dir.to_owned())))
    }

    #[test]
    fn a_dev_registration_answers_when_the_stable_one_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let live = answering(200, r#"{"version":"1","pid":7}"#);
        registered(dir.path(), "service.json", "http://127.0.0.1:1");
        registered(dir.path(), "service-dev.json", &live);
        assert_eq!(found_in(dir.path()).unwrap().url, live);
    }

    #[test]
    fn the_stable_registration_wins_when_both_answer() {
        let dir = tempfile::tempdir().unwrap();
        let stable = answering(200, r#"{"version":"1","pid":7}"#);
        let dev = answering(200, r#"{"version":"1","pid":8}"#);
        registered(dir.path(), "service.json", &stable);
        registered(dir.path(), "service-dev.json", &dev);
        assert_eq!(found_in(dir.path()).unwrap().url, stable);
    }

    #[test]
    fn an_unreadable_stable_registration_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let live = answering(200, r#"{"version":"1","pid":7}"#);
        std::fs::write(dir.path().join("service.json"), "not json").unwrap();
        registered(dir.path(), "service-dev.json", &live);
        assert_eq!(found_in(dir.path()).unwrap().url, live);
    }
}
