//! The user's own git and gh, run as child processes. Callers run these on the background executor.

use std::io::{ErrorKind, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// Runs a program and returns what it printed, or what it printed when it failed.
pub fn run(dir: &str, program: &str, args: &[&str], input: Option<&str>) -> Result<String, String> {
    let (out, err) = output(dir, program, args, input)?;
    Ok(joined(&out, &err))
}

fn joined(out: &str, err: &str) -> String {
    [out.trim(), err.trim()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n")
}

fn output(dir: &str, program: &str, args: &[&str], input: Option<&str>) -> Result<(String, String), String> {
    if !Path::new(dir).is_dir() {
        return Err(format!("The folder {dir} is not there. It may have been moved or deleted."));
    }
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(dir)
        // Nothing can answer a prompt from here, so fail instead of hanging.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    let mut child = command.spawn().map_err(|error| match error.kind() {
        ErrorKind::NotFound => format!("{program} was not found. Install it, or add it to the PATH, then try again."),
        _ => format!("Could not start {program}: {error}"),
    })?;
    if let (Some(input), Some(mut pipe)) = (input, child.stdin.take())
        && let Err(error) = pipe.write_all(input.as_bytes())
        && error.kind() != ErrorKind::BrokenPipe
    {
        return Err(format!("Could not write to {program}: {error}"));
    }
    let output = child.wait_with_output().map_err(|error| format!("{program} did not finish: {error}"))?;
    let [out, err] = [&output.stdout, &output.stderr].map(|bytes| String::from_utf8_lossy(bytes).into_owned());
    if output.status.success() {
        return Ok((out, err));
    }
    let said = joined(&out, &err);
    Err(if said.is_empty() { format!("{program} failed without saying why ({}).", output.status) } else { said })
}

/// Patch paths are relative to the repository root, and git silently skips paths outside the
/// folder it runs in.
pub fn root(dir: &str) -> Result<String, String> {
    let (out, _) = output(dir, "git", &["rev-parse", "--show-toplevel"], None)?;
    Ok(out.trim_end_matches(['\r', '\n']).to_owned())
}

/// Commits these files as they are on disk, and nothing else that happens to be staged.
pub fn commit(dir: &str, paths: &[String], message: &str) -> Result<String, String> {
    let root = root(dir)?;
    let with = |head: &[&str], paths: &[&str]| {
        let mut args = vec!["--literal-pathspecs"];
        args.extend(head);
        args.push("--");
        args.extend(paths);
        run(&root, "git", &args, None)
    };
    // `add` refuses a file whose deletion is already staged: it is in neither place any more.
    let add: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|path| Path::new(&root).join(path).exists() || with(&["ls-files", "--error-unmatch"], &[path]).is_ok())
        .collect();
    if !add.is_empty() {
        with(&["add", "-A"], &add)?;
    }
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    with(&["commit", "-m", message], &paths)
}

/// Sends the current branch to `origin`.
pub fn push(dir: &str) -> Result<String, String> {
    run(&root(dir)?, "git", &["push", "-u", "origin", "HEAD"], None)
}

/// Opens the browser on a filled-in pull request. Nothing is created until the user submits it.
pub fn pull_request(dir: &str) -> Result<String, String> {
    run(&root(dir)?, "gh", &["pr", "create", "--fill", "--web"], None)
}

/// Applies a patch to the working tree, or takes it back out with `reverse`.
pub fn apply(dir: &str, path: &str, patch: &str, reverse: bool) -> Result<(), String> {
    let root = root(dir)?;
    let mut flags = vec!["apply", "--whitespace=nowarn"];
    if reverse {
        flags.push("--reverse");
    }
    let check = |patch: &str| {
        let mut args = flags.clone();
        args.extend(["--check", "-"]);
        run(&root, "git", &args, Some(patch))
    };
    let mut patch = patch.to_owned();
    if let Err(error) = check(&patch) {
        // A diff made with LF endings does not match a CRLF checkout.
        let crlf = std::fs::read(Path::new(&root).join(path)).is_ok_and(|bytes| bytes.windows(2).any(|w| w == b"\r\n"));
        if !crlf || patch.contains('\r') {
            return Err(error);
        }
        patch = with_crlf(&patch);
        check(&patch).map_err(|_| error)?;
    }
    let mut args = flags.clone();
    args.push("-");
    run(&root, "git", &args, Some(&patch)).map(drop)
}

fn with_crlf(patch: &str) -> String {
    let mut body = false;
    patch
        .split_inclusive('\n')
        .map(|line| {
            body |= line.starts_with("@@");
            match line.strip_suffix('\n') {
                Some(rest) if body && line.starts_with([' ', '+', '-']) => format!("{rest}\r\n"),
                _ => line.to_owned(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::review::patch;

    fn scratch(name: &str) -> String {
        let base = option_env!("CARGO_TARGET_DIR").map_or_else(std::env::temp_dir, Into::into);
        let dir = base.join("scratch").join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.display().to_string();
        for args in [
            &["init", "-q"][..],
            &["config", "user.email", "t@example.test"],
            &["config", "user.name", "t"],
            &["config", "core.autocrlf", "false"],
        ] {
            run(&dir, "git", args, None).unwrap();
        }
        dir
    }

    fn lines(end: &str, changed: &[usize]) -> String {
        (1..=20).map(|n| if changed.contains(&n) { format!("new {n}{end}") } else { format!("{n}{end}") }).collect()
    }

    fn undo_one_piece(name: &str, end: &str, strip_cr: bool) {
        let dir = scratch(name);
        let file = Path::new(&dir).join("a.txt");
        std::fs::write(&file, lines(end, &[])).unwrap();
        run(&dir, "git", &["add", "a.txt"], None).unwrap();
        run(&dir, "git", &["commit", "-qm", "one"], None).unwrap();
        std::fs::write(&file, lines(end, &[2, 18])).unwrap();
        let mut diff = run(&dir, "git", &["diff"], None).unwrap() + "\n";
        if strip_cr {
            diff = diff.replace('\r', "");
        }
        let parsed = patch::parse("a.txt", "modified", &diff);
        assert_eq!(parsed.hunks.len(), 2);
        let first = patch::hunk_patch(&parsed, &parsed.hunks[0]);
        apply(&dir, "a.txt", &first, true).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), lines(end, &[18]));
        assert!(apply(&dir, "a.txt", &first, true).is_err(), "a piece cannot be undone twice");
        apply(&dir, "a.txt", &first, false).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), lines(end, &[2, 18]));
    }

    #[test]
    fn undoes_and_restores_one_piece() {
        undo_one_piece("lf", "\n", false);
    }

    fn git(dir: &str, args: &[&str]) -> String {
        run(dir, "git", args, None).unwrap()
    }

    /// A repository with three committed files and a bare `origin` next to it.
    fn with_origin(name: &str) -> (String, String) {
        let origin = scratch(&format!("{name}-origin"));
        git(&origin, &["config", "core.bare", "true"]);
        let dir = scratch(name);
        git(&dir, &["remote", "add", "origin", &origin]);
        for file in ["a.txt", "gone.txt", "other.txt"] {
            std::fs::write(Path::new(&dir).join(file), "one\n").unwrap();
        }
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        (dir, origin)
    }

    #[test]
    fn commits_only_the_chosen_files() {
        let (dir, _) = with_origin("commit");
        let path = |name: &str| Path::new(&dir).join(name);
        std::fs::write(path("a.txt"), "two\n").unwrap();
        std::fs::write(path("new file.txt"), "new\n").unwrap();
        std::fs::write(path("other.txt"), "staged by the user\n").unwrap();
        git(&dir, &["add", "other.txt"]);
        // Already staged, the case `git add` alone refuses.
        git(&dir, &["rm", "-q", "gone.txt"]);
        let chosen = ["a.txt", "gone.txt", "new file.txt"].map(str::to_owned);
        commit(&dir, &chosen, "fix: two").unwrap();
        assert_eq!(git(&dir, &["show", "--name-only", "--format=", "HEAD"]), "a.txt\ngone.txt\nnew file.txt");
        assert_eq!(git(&dir, &["status", "--porcelain"]), "M  other.txt");
    }

    #[test]
    fn commits_an_unstaged_deletion() {
        let (dir, _) = with_origin("delete");
        std::fs::remove_file(Path::new(&dir).join("gone.txt")).unwrap();
        commit(&dir, &["gone.txt".to_owned()], "chore: drop").unwrap();
        assert_eq!(git(&dir, &["status", "--porcelain"]), "");
    }

    #[test]
    fn pushes_the_branch_to_origin() {
        let (dir, origin) = with_origin("push");
        git(&dir, &["checkout", "-qb", "topic"]);
        push(&dir).unwrap();
        assert_eq!(git(&origin, &["rev-parse", "topic"]), git(&dir, &["rev-parse", "HEAD"]));
        git(&dir, &["remote", "set-url", "origin", "does-not-exist"]);
        assert!(push(&dir).is_err_and(|said| said.contains("does-not-exist")));
    }

    #[test]
    fn says_when_a_program_is_missing() {
        let said = run(".", "no-such-program-here", &[], None).unwrap_err();
        assert!(said.contains("was not found"), "{said}");
    }

    fn write(dir: &str, name: &str, bytes: impl AsRef<[u8]>) {
        std::fs::write(Path::new(dir).join(name), bytes).unwrap();
    }

    #[cfg(unix)]
    fn hook(dir: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let hook = Path::new(dir).join(".git/hooks/pre-commit");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, script).unwrap();
        std::fs::set_permissions(&hook, PermissionsExt::from_mode(0o755)).unwrap();
    }

    #[test]
    fn finds_the_folder_when_git_also_warns() {
        let (dir, _) = with_origin("warns");
        git(&dir, &["config", "core.fsync", "bogus"]);
        write(&dir, "a.txt", "two\n");
        commit(&dir, &["a.txt".to_owned()], "fix: two").unwrap();
    }

    #[test]
    fn says_when_the_folder_is_gone() {
        let said = root("no-such-folder-here").unwrap_err();
        assert!(said.contains("folder"), "{said}");
    }

    #[cfg(unix)]
    #[test]
    fn has_words_for_a_silent_failure() {
        let (dir, _) = with_origin("silent");
        write(&dir, "a.txt", "two\n");
        hook(&dir, "#!/bin/sh\nexit 1\n");
        let said = commit(&dir, &["a.txt".to_owned()], "fix: two").unwrap_err();
        assert!(said.contains("without saying why"), "{said}");
    }

    #[test]
    fn works_on_crlf_files() {
        undo_one_piece("crlf", "\r\n", false);
        undo_one_piece("crlf-stripped", "\r\n", true);
    }
}
