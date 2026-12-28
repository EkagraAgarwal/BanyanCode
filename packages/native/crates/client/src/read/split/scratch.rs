//! Runs git against a temporary index. `Git` has no way to pass an index or raw bytes, and a
//! patch must reach git exactly as the file is, whatever its encoding or line endings.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::git::Git;

pub struct Scratch<'a> {
    git: &'a Git,
    dir: PathBuf,
    env: Vec<(&'static str, String)>,
}

impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl<'a> Scratch<'a> {
    /// Starts from a copy of the person's index. Unless `keep`, new objects go away with this value.
    pub fn new(git: &'a Git, keep: bool) -> Result<Self, String> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("banyancode-split-{}-{number}", std::process::id()));
        std::fs::create_dir_all(dir.join("objects"))
            .map_err(|error| format!("Could not make a temporary folder: {error}"))?;
        let index = dir.join("index");
        let mut scratch = Self { git, env: vec![("GIT_INDEX_FILE", index.display().to_string())], dir };
        let find = |name: &str| {
            let path = git.read(&["rev-parse", "--git-path", name])?;
            Ok::<_, String>(git.root.join(path.trim_end_matches(['\r', '\n'])))
        };
        if !keep {
            // Quoted, because a path may hold the separator between alternates.
            let real = find("objects")?;
            let real = std::path::absolute(&real).unwrap_or(real).display().to_string();
            let real = if cfg!(windows) { real.replace('\\', "/") } else { real.replace('\\', "\\\\") };
            let real = real.replace('"', "\\\"");
            scratch.env.push(("GIT_ALTERNATE_OBJECT_DIRECTORIES", format!("\"{real}\"")));
            scratch.env.push(("GIT_OBJECT_DIRECTORY", scratch.dir.join("objects").display().to_string()));
        }
        // The copy keeps file times and sparse checkout marks, so only changed files are read.
        let source = find("index")?;
        if source.exists() {
            let copied = std::fs::copy(&source, &index).and_then(|_| {
                // Git trusts file times older than the index, so the copy must not look newer than it is.
                std::fs::File::options().write(true).open(&index)?.set_modified(source.metadata()?.modified()?)
            });
            copied.map_err(|error| format!("Could not read the git index: {error}"))?;
        } else {
            scratch.run(&["read-tree", "HEAD"], None)?;
        }
        Ok(scratch)
    }

    /// The tree a commit of everything on disk would have.
    pub fn worktree(&self) -> Result<String, String> {
        self.run(&["add", "--all", "--", "."], None)?;
        self.text(&["write-tree"])
    }

    pub fn text(&self, args: &[&str]) -> Result<String, String> {
        self.run(args, None).map(|out| String::from_utf8_lossy(&out).trim().to_owned())
    }

    pub fn blobs(&self, hashes: &[&str]) -> Result<Vec<Vec<u8>>, String> {
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let input = hashes.iter().flat_map(|hash| [hash.as_bytes(), b"\n"].concat()).collect();
        let out = self.run(&["cat-file", "--batch"], Some(input))?;
        let mut rest = out.as_slice();
        let mut blobs = Vec::with_capacity(hashes.len());
        let odd = || "Could not read the changed files from git.".to_owned();
        for _ in hashes {
            let end = rest.iter().position(|byte| *byte == b'\n').ok_or_else(odd)?;
            let head = String::from_utf8_lossy(&rest[..end]);
            let size: usize = head.rsplit(' ').next().and_then(|size| size.parse().ok()).ok_or_else(odd)?;
            blobs.push(rest.get(end + 1..end + 1 + size).ok_or_else(odd)?.to_vec());
            rest = rest.get(end + 2 + size..).unwrap_or_default();
        }
        Ok(blobs)
    }

    pub fn run(&self, args: &[&str], input: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
        let mut command = Command::new("git");
        command
            .args(["--no-pager", "-c", "core.quotepath=off"])
            .args(args)
            .current_dir(&self.git.root)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
        let mut child = command.spawn().map_err(|error| format!("Could not start git: {error}"))?;
        // Git may answer before it has read everything, so writing cannot wait for reading.
        let feed = input.zip(child.stdin.take()).map(|(input, mut pipe)| {
            std::thread::spawn(move || {
                let _ = pipe.write_all(&input);
            })
        });
        let output = child.wait_with_output().map_err(|error| format!("git did not finish: {error}"))?;
        if let Some(feed) = feed {
            let _ = feed.join();
        }
        if output.status.success() {
            return Ok(output.stdout);
        }
        let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if said.is_empty() { "git failed without saying why.".to_owned() } else { said })
    }
}
