//! Reading a local repository through the user's own git. Callers run these off the UI thread.

use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use crate::change::{self, FileChange};

/// Which changes to look at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Everything on disk that is not in the last commit, new files included.
    #[default]
    Uncommitted,
    /// Everything since this branch left the default branch, committed or not.
    Branch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Git {
    pub root: PathBuf,
}

const DIFF: [&str; 7] =
    ["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/", "-M"];

impl Git {
    /// The repository this folder belongs to.
    pub fn open(dir: impl AsRef<Path>) -> Result<Git, String> {
        let here = Git { root: dir.as_ref().to_path_buf() };
        let root = here.read(&["rev-parse", "--show-toplevel"])?;
        Ok(Git { root: PathBuf::from(root.trim_end_matches(['\r', '\n'])) })
    }

    /// Runs a git command that only reads, and returns exactly what it printed.
    pub fn read(&self, args: &[&str]) -> Result<String, String> {
        self.run(args, None, &[("GIT_OPTIONAL_LOCKS", "0")])
    }

    /// Runs a git command that changes the repository. Only call this from a button the user pressed.
    pub fn write(&self, args: &[&str], input: Option<&str>) -> Result<String, String> {
        self.run(args, input, &[])
    }

    fn run(&self, args: &[&str], input: Option<&str>, env: &[(&str, &str)]) -> Result<String, String> {
        let mut command = Command::new("git");
        command
            .args(["--no-pager", "-c", "core.quotepath=off"])
            .args(args)
            .current_dir(&self.root)
            // Nothing can answer a prompt from here, so fail instead of hanging.
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .envs(env.iter().copied())
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
        let mut child = command.spawn().map_err(|error| match error.kind() {
            ErrorKind::NotFound if self.root.exists() => {
                "git was not found. Install it, or add it to the PATH, then try again.".to_owned()
            }
            _ => format!("Could not start git: {error}"),
        })?;
        if let (Some(input), Some(mut pipe)) = (input, child.stdin.take()) {
            pipe.write_all(input.as_bytes()).map_err(|error| format!("Could not write to git: {error}"))?;
        }
        let output = child.wait_with_output().map_err(|error| format!("git did not finish: {error}"))?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if said.is_empty() { "git failed without saying why.".to_owned() } else { said })
    }

    /// The branch pull requests go into, as something git can resolve.
    pub fn default_branch(&self) -> Option<String> {
        if let Ok(head) = self.read(&["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]) {
            return Some(head.trim().to_owned());
        }
        ["main", "master", "dev", "origin/main", "origin/master"]
            .into_iter()
            .find(|name| self.read(&["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")]).is_ok())
            .map(str::to_owned)
    }

    /// The commit a scope compares against.
    pub fn base(&self, scope: Scope) -> Result<String, String> {
        if self.read(&["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
            return Err("This repository has no commits yet.".into());
        }
        if scope == Scope::Uncommitted {
            return Ok("HEAD".into());
        }
        let branch = self.default_branch().ok_or("Could not tell which branch is the default one.")?;
        Ok(self.read(&["merge-base", "HEAD", &branch])?.trim().to_owned())
    }

    /// The changes in a scope, new files included. The user's index is left alone.
    pub fn changes(&self, scope: Scope) -> Result<Vec<FileChange>, String> {
        let base = self.base(scope)?;
        let index = self.read(&["rev-parse", "--git-path", "index"])?;
        let index = self.root.join(index.trim());
        let copy = std::env::temp_dir().join(format!("banyancode-index-{}-{}", std::process::id(), unique()));
        std::fs::copy(&index, &copy).map_err(|error| format!("Could not read the git index: {error}"))?;
        let path = copy.display().to_string();
        let env = [("GIT_INDEX_FILE", path.as_str())];
        let mut args = DIFF.to_vec();
        args.extend([base.as_str(), "--"]);
        let diff =
            self.run(&["add", "--intent-to-add", "--", "."], None, &env).and_then(|_| self.run(&args, None, &env));
        let _ = std::fs::remove_file(&copy);
        Ok(change::parse(&diff?))
    }

    /// What one commit changed.
    pub fn commit_changes(&self, commit: &str) -> Result<Vec<FileChange>, String> {
        let mut args = vec!["show", "--format=", "--first-parent"];
        args.extend(&DIFF[1..]);
        args.push(commit);
        self.read(&args).map(|text| change::parse(&text))
    }

    /// A file as it is on disk, or as it was at a revision.
    pub fn file(&self, revision: Option<&str>, path: &str) -> Result<String, String> {
        if let Some(revision) = revision {
            return self.read(&["show", "--no-textconv", &format!("{revision}:{path}")]);
        }
        if !Path::new(path).components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir)) {
            return Err("That file is outside the repository.".into());
        }
        let bytes = std::fs::read(self.root.join(path)).map_err(|error| format!("Could not read {path}: {error}"))?;
        String::from_utf8(bytes).map_err(|_| format!("{path} is not a text file."))
    }

    /// Tracked files and new files that are not ignored, sorted.
    pub fn files(&self) -> Result<Vec<String>, String> {
        let text = self.read(&["ls-files", "-z", "--cached", "--others", "--exclude-standard"])?;
        let mut files: Vec<String> = text.split('\0').filter(|path| !path.is_empty()).map(str::to_owned).collect();
        files.sort();
        files.dedup();
        files.retain(|path| self.root.join(path).is_file());
        Ok(files)
    }
}

fn unique() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
