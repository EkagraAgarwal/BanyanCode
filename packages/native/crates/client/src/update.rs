//! Updates of an app the Windows setup program installed. The `banyancode` program beside the app does the work
//! while both keep running, so afterwards only a restart is left.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context as _, bail};
use serde::Deserialize;

use crate::runtime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// No app from the setup program is here.
    None,
    Current,
    Available,
    /// The version is out, but its setup program is not uploaded yet.
    Waiting,
    Updated,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Report {
    pub status: Status,
    /// The newest version of this app's channel.
    pub target: String,
}

#[derive(Deserialize)]
struct Marker {
    installer: String,
    version: String,
}

/// The version on disk, which is newer than the running one after an update. `None` when the setup program did
/// not install this app.
pub fn installed() -> Option<String> {
    installed_in(&folder()?)
}

fn installed_in(folder: &Path) -> Option<String> {
    let marker: Marker = serde_json::from_slice(&std::fs::read(folder.join("banyancode-setup.json")).ok()?).ok()?;
    (marker.installer == "windows-setup").then_some(marker.version)
}

fn folder() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.to_owned())
}

/// Looks for the newest version, and installs it unless `check_only`.
pub async fn run(check_only: bool) -> anyhow::Result<Report> {
    runtime::spawn(async move {
        let program = folder().context("The app's folder was not found.")?.join("banyancode.exe");
        let mut command = tokio::process::Command::new(&program);
        command.args(["desktop", "--update", "latest"]).args(check_only.then_some("--check")).stdin(Stdio::null());
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let output = command.output().await.with_context(|| format!("Could not run {}.", program.display()))?;
        if !output.status.success() {
            let text = String::from_utf8_lossy(&output.stderr).into_owned();
            let reason = text.lines().map(str::trim).rfind(|line| !line.is_empty()).map(str::to_owned);
            bail!(reason.unwrap_or_else(|| "The update stopped without saying why.".to_owned()));
        }
        read(&String::from_utf8_lossy(&output.stdout))
    })
    .await
}

fn read(output: &str) -> anyhow::Result<Report> {
    let line = output.lines().rfind(|line| line.starts_with('{')).context("The update gave no answer.")?;
    serde_json::from_str(line).context("The update gave an answer this app could not read.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_answer_of_the_program() {
        let report = read("notice\n{\"status\":\"updated\",\"installed\":\"2.0.0\",\"target\":\"2.0.0\"}\n").unwrap();
        assert_eq!(report, Report { status: Status::Updated, target: "2.0.0".into() });
        assert!(read("nothing").is_err());
    }

    #[test]
    fn only_a_setup_install_has_a_version_on_disk() {
        let folder = std::env::temp_dir().join(format!("banyan-update-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(installed_in(&folder), None);
        std::fs::write(folder.join("banyancode-setup.json"), r#"{"installer":"windows-setup","version":"1.2.3"}"#)
            .unwrap();
        assert_eq!(installed_in(&folder).as_deref(), Some("1.2.3"));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
