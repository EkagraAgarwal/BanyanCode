//! A small real git repository, made on disk for the demo and the tests: a few commits by two
//! people and an agent, a stash, branches, a worktree stopped in a merge, and changes on top.

mod files;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::model::Millis;

const DAY: f64 = 86_400_000.0;
const HOUR: f64 = 3_600_000.0;

pub const MARA: Author = Author("Mara Lind", "mara@harbor.example");
pub const THEO: Author = Author("Theo Vance", "theo@harbor.example");
pub const AGENT: Author = Author("BanyanCode", "agent@harbor.example");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Author(pub &'static str, pub &'static str);

/// The repository and its second worktree. Both folders go away with this value.
pub struct Sample {
    home: PathBuf,
}

impl Sample {
    /// Makes the repository in a new folder under the system's temporary folder.
    pub fn make(now: Millis) -> Result<Sample, String> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("banyancode-sample-{}-{number}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let sample = Sample { home };
        std::fs::create_dir_all(sample.repo()).map_err(|error| format!("Could not make the sample: {error}"))?;
        sample.fill(now)?;
        Ok(sample)
    }

    pub fn repo(&self) -> PathBuf {
        self.home.join("harbor")
    }

    /// A second worktree on `rate-limit`, stopped in the middle of a merge with conflicts.
    pub fn merging(&self) -> PathBuf {
        self.home.join("harbor-rate-limit")
    }

    fn fill(&self, now: Millis) -> Result<(), String> {
        let repo = Maker { dir: self.repo() };
        repo.git(&["init", "-q", "-b", "main"], None)?;
        repo.commit(MARA, now - 40.0 * DAY, "feat: start the harbor service", &files::START)?;
        repo.commit(THEO, now - 33.0 * DAY, "feat(auth): sign in with a password", &files::PASSWORD)?;
        repo.commit(MARA, now - 21.0 * DAY, "feat(http): guard routes with the session", &files::GUARD)?;
        repo.commit(THEO, now - 12.0 * DAY, "fix(auth): reject an empty cookie", &files::EMPTY_COOKIE)?;
        repo.git(&["branch", "rate-limit"], None)?;
        repo.git(&["checkout", "-q", "-b", "passkeys"], None)?;
        repo.commit(AGENT, now - 5.0 * HOUR, "feat(auth): sessions remember passkeys", &files::PASSKEY_SESSION)?;
        repo.commit(MARA, now - 3.0 * HOUR, "docs: how to sign in", &files::DOCS)?;
        repo.git(&["checkout", "-q", "main"], None)?;
        repo.commit(THEO, now - 2.0 * DAY, "fix(auth): keep sessions for a week", &files::WEEK)?;
        repo.git(&["checkout", "-q", "passkeys"], None)?;

        let merging = self.merging().display().to_string();
        repo.git(&["worktree", "add", "-q", &merging, "rate-limit"], None)?;
        let other = Maker { dir: self.merging() };
        other.commit(AGENT, now - 26.0 * HOUR, "feat(auth): slow down repeated sign-ins", &files::RATE_LIMIT)?;
        // Stops on purpose: both branches changed the same lines.
        let _ = other.git(&["merge", "-q", "main"], Some((THEO, now - HOUR)));

        repo.put(&[("src/berths/berth-routes.ts", Some(files::STASHED))])?;
        repo.git(&["stash", "push", "-q", "-m", "try: berths sorted by length"], Some((MARA, now - 4.0 * HOUR)))?;
        repo.put(&files::UNCOMMITTED)?;
        // Assembled here so that no scanner takes the sample for a leaked key.
        let key = ["AKIA", "Z7HARBOR", "DEMO2345"].concat();
        repo.put(&[("src/mail/config.ts", Some(&files::MAIL_CONFIG.replace("<key>", &key)))])
    }
}

impl Drop for Sample {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

type File<'a> = (&'a str, Option<&'a str>);

struct Maker {
    dir: PathBuf,
}

impl Maker {
    /// Writes files, and removes the ones without content.
    fn put(&self, files: &[File]) -> Result<(), String> {
        for (path, text) in files {
            let path = self.dir.join(path);
            let done = match text {
                Some(text) => {
                    path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, text))
                }
                None => std::fs::remove_file(&path),
            };
            done.map_err(|error| format!("Could not write the sample: {error}"))?;
        }
        Ok(())
    }

    fn commit(&self, author: Author, at: Millis, message: &str, files: &[File]) -> Result<(), String> {
        self.put(files)?;
        self.git(&["add", "-A"], None)?;
        self.git(&["commit", "-q", "-m", message], Some((author, at)))
    }

    fn git(&self, args: &[&str], by: Option<(Author, Millis)>) -> Result<(), String> {
        let (author, at) = by.unwrap_or((MARA, 1.7e12));
        let date = format!("{} +0000", (at / 1000.0) as i64);
        let output = Command::new("git")
            // The person's own hooks, signing and line endings must not reach the sample.
            .args(["-c", "core.autocrlf=false", "-c", "commit.gpgsign=false", "-c", "init.templateDir="])
            .args(args)
            .current_dir(&self.dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", Path::new(&self.dir).join("no-such-config"))
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", author.0)
            .env("GIT_AUTHOR_EMAIL", author.1)
            .env("GIT_COMMITTER_NAME", author.0)
            .env("GIT_COMMITTER_EMAIL", author.1)
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("Could not start git: {error}"))?;
        if output.status.success() {
            return Ok(());
        }
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}
