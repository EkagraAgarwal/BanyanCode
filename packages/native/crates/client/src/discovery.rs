//! Finds the running BanyanCode background service, and starts it when asked.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, bail};
use serde::Deserialize;

use crate::model::ServerInfo;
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
    runtime::spawn(find()).await
}

/// Like [`discover`], but runs `banyancode service start` when nothing answers.
pub async fn ensure(on_progress: impl Fn(&str) + Send + Sync + 'static) -> anyhow::Result<Endpoint> {
    runtime::spawn(async move {
        on_progress("Looking for the BanyanCode service");
        if let Some(endpoint) = find().await? {
            return Ok(endpoint);
        }
        if let Some(url) = env("BANYANCODE_SERVER_URL") {
            bail!("No BanyanCode server answered at {url}. Check BANYANCODE_SERVER_URL and the server.");
        }
        start(&on_progress).await
    })
    .await
}

async fn find() -> anyhow::Result<Option<Endpoint>> {
    let Some(registration) = registration().await else {
        return Ok(None);
    };
    Ok(probe(Endpoint {
        url: registration.url,
        username: "opencode".into(),
        password: registration.password,
        version: registration.version,
    })
    .await)
}

async fn registration() -> Option<Registration> {
    if let Some(url) = env("BANYANCODE_SERVER_URL") {
        return Some(Registration { url, password: env("BANYANCODE_SERVER_PASSWORD"), version: None });
    }
    let state =
        env("XDG_STATE_HOME").map(PathBuf::from).or_else(|| Some(dirs::home_dir()?.join(".local").join("state")))?;
    let bytes = tokio::fs::read(state.join("banyancode").join("service.json")).await.ok()?;
    serde_json::from_slice(&bytes)
        .inspect_err(|error| tracing::debug!(%error, "the service registration is not readable"))
        .ok()
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

async fn probe(endpoint: Endpoint) -> Option<Endpoint> {
    let api = crate::Api::new(endpoint.clone()).ok()?;
    let info: ServerInfo = api.probe(PROBE_TIMEOUT).await.ok()?;
    // Another program may have taken the port of a service that is gone, and any JSON object reads as empty info.
    if info.version.is_empty() && info.pid == 0 {
        return None;
    }
    Some(Endpoint {
        version: Some(info.version).filter(|version| !version.is_empty()).or(endpoint.version),
        ..endpoint
    })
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
        if let Some(endpoint) = find().await? {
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
    dirs.flat_map(|dir| names.iter().map(move |name| dir.join(name))).find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_server::FakeServer;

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
                probe(server.api.endpoint().clone()).await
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
}
