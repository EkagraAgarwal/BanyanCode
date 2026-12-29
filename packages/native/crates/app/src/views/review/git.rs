//! The user's own git and gh, run as child processes. Callers run these on the background executor.

use std::collections::HashSet;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use super::patch;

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
        .env("SSH_ASKPASS_REQUIRE", "force")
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
    let git = |head: &[&str], paths: &[&str]| {
        let mut args = vec!["--literal-pathspecs"];
        args.extend(head);
        args.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        run(&root, "git", &args, Some(&paths.join("\0")))
    };
    let (listed, _) = output(&root, "git", &["ls-files", "-z"], None)?;
    let known: HashSet<&str> = listed.split('\0').collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let new: Vec<&str> = paths
        .iter()
        .copied()
        .filter(|path| !known.contains(path) && Path::new(&root).join(path).symlink_metadata().is_ok())
        .collect();
    if !new.is_empty() {
        git(&["add", "--intent-to-add"], &new)?;
    }
    let done = git(&["commit", "-m", message], &paths);
    if let (Err(said), false) = (&done, new.is_empty()) {
        git(&["rm", "--cached", "--quiet"], &new)
            .map_err(|left| format!("{said}\nThe new files are still marked for adding: {left}"))?;
    }
    done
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
    let changed = |mark: char, test: &dyn Fn(&str) -> bool| {
        let body = patch.split_once("\n@@").map_or("", |(_, body)| body);
        body.lines().filter_map(|line| line.strip_prefix(mark)).any(test)
    };
    if reverse && changed('-', &|line| line.contains(char::REPLACEMENT_CHARACTER)) {
        return Err("the old text is not UTF-8, so it would come back damaged. Restore the file with git.".to_owned());
    }
    if Path::new(&root).join(path).is_dir() && changed('+', &|line| line.starts_with("Subproject commit ")) {
        return Err("it is a submodule. Move it back with git submodule update.".to_owned());
    }
    let file = Path::new(&root).join(path);
    let bytes = file.symlink_metadata().is_ok_and(|kind| kind.is_file()).then(|| std::fs::read(&file).ok()).flatten();
    if let (Some(bytes), [hunk]) = (&bytes, patch::parse(path, "", patch).hunks.as_slice()) {
        let (here, places) = hunk.places(&String::from_utf8_lossy(bytes), reverse);
        if !here && places > 1 {
            return Err("the file has changed and the piece fits in several places. Load the changes again.".to_owned());
        }
    }
    let mut flags = vec!["-c", "apply.ignorewhitespace=no"];
    flags.extend(match &bytes {
        Some(bytes) => endings(bytes),
        None if reverse => &[],
        None => LF,
    });
    flags.extend(["apply", "--whitespace=nowarn"]);
    if reverse {
        flags.push("--reverse");
    }
    let check = |patch: &str| {
        let mut args = flags.clone();
        args.extend(["--check", "-"]);
        run(&root, "git", &args, Some(patch))
            .map_err(|said| format!("it no longer applies to the file. {}", said.lines().next().unwrap_or_default()))
    };
    let mut patch = patch.to_owned();
    if let Err(error) = check(&patch) {
        // A diff made with LF endings does not match a CRLF checkout.
        let crlf = bytes.is_some_and(|bytes| bytes.windows(2).any(|pair| pair == b"\r\n"));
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

const LF: &[&str] = &["-c", "core.autocrlf=false", "-c", "core.eol=lf"];
const CRLF: &[&str] = &["-c", "core.autocrlf=true"];

fn endings(bytes: &[u8]) -> &'static [&'static str] {
    let all = bytes.iter().filter(|&&byte| byte == b'\n').count();
    let crlf = bytes.windows(2).filter(|pair| pair == b"\r\n").count();
    if crlf > 0 && crlf == all { CRLF } else { LF }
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
        let first = patch::hunk_patch(&parsed, &parsed.hunks[0], |_| false);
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
    fn skips_files_that_are_already_committed() {
        let (dir, _) = with_origin("clean");
        git(&dir, &["rm", "-q", "gone.txt"]);
        git(&dir, &["commit", "-qm", "drop"]);
        assert!(commit(&dir, &["gone.txt".to_owned()], "x").is_err());
        std::fs::write(Path::new(&dir).join("a.txt"), "two\n").unwrap();
        commit(&dir, &["a.txt", "other.txt"].map(str::to_owned), "fix: two").unwrap();
        assert_eq!(git(&dir, &["show", "--name-only", "--format=", "HEAD"]), "a.txt");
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

    fn read(dir: &str, name: &str) -> Vec<u8> {
        std::fs::read(Path::new(dir).join(name)).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_refused_commit_leaves_the_index_alone() {
        let (dir, _) = with_origin("refused");
        write(&dir, "a.txt", "staged\n");
        git(&dir, &["add", "a.txt"]);
        write(&dir, "a.txt", "on disk\n");
        write(&dir, "new.txt", "new\n");
        let before = git(&dir, &["status", "--porcelain"]);
        hook(&dir, "#!/bin/sh\nexit 1\n");
        let said = commit(&dir, &["a.txt".to_owned(), "new.txt".to_owned()], "fix: two").unwrap_err();
        assert!(!said.is_empty(), "a silent hook still needs words");
        assert_eq!(git(&dir, &["status", "--porcelain"]), before);
        assert_eq!(git(&dir, &["show", ":a.txt"]), "staged");
    }

    #[test]
    fn a_merge_keeps_its_conflicts() {
        let (dir, _) = with_origin("merge");
        git(&dir, &["checkout", "-qb", "side"]);
        write(&dir, "a.txt", "side\n");
        git(&dir, &["commit", "-qam", "side"]);
        git(&dir, &["checkout", "-q", "-"]);
        write(&dir, "a.txt", "main\n");
        git(&dir, &["commit", "-qam", "main"]);
        run(&dir, "git", &["merge", "side"], None).unwrap_err();
        assert_eq!(git(&dir, &["status", "--porcelain"]), "UU a.txt");
        let said = commit(&dir, &["a.txt".to_owned()], "fix: two").unwrap_err();
        assert!(said.contains("merge"), "{said}");
        assert_eq!(git(&dir, &["status", "--porcelain"]), "UU a.txt");
    }

    #[test]
    fn commits_awkward_names_on_a_first_commit() {
        let dir = scratch("unborn");
        let mut names = vec!["-n", " lead", "it's a.txt", "[x].txt", "h\u{e9}llo \u{1f600}.txt"];
        if cfg!(unix) {
            // A colon or a star cannot be in a Windows file name; the rest can.
            names.extend(["qu\"ote", "back\\slash", "tab\there", ":(top)", "[x]*.txt"]);
        }
        for name in &names {
            write(&dir, name, "x\n");
        }
        write(&dir, "x.txt", "not chosen\n");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("nowhere", Path::new(&dir).join("dangling")).unwrap();
            names.push("dangling");
        }
        let chosen: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        commit(&dir, &chosen, "feat: first").unwrap();
        assert_eq!(git(&dir, &["status", "--porcelain"]), "?? x.txt");
    }

    #[test]
    fn commits_more_files_than_a_command_line_holds() {
        let dir = scratch("many");
        // A full path longer than 260 cannot be committed by git on Windows. At this length
        // 300 names still far exceed a command line, which is the point of the test.
        let long = "n".repeat(250usize.saturating_sub(dir.len() + 4).min(if cfg!(windows) { 180 } else { 240 }));
        let names: Vec<String> = (0..if cfg!(windows) { 300 } else { 8_600 }).map(|n| format!("{long}{n}")).collect();
        for name in &names {
            write(&dir, name, "");
        }
        commit(&dir, &names, "feat: many").unwrap();
        assert_eq!(git(&dir, &["status", "--porcelain"]), "");
    }

    fn asked(dir: &str, against: &[&str], name: &str, status: &str) -> patch::FilePatch {
        let mut command = Command::new("git");
        command.current_dir(dir).args(["-c", "core.autocrlf=false", "-c", "core.quotepath=false"]);
        command.args(["diff", "--no-ext-diff", "--no-renames", "--unified=100000"]).args(against).args(["--", name]);
        let output = command.output().unwrap();
        patch::parse(name, status, &String::from_utf8_lossy(&output.stdout))
    }

    fn turn(dir: &str, file: &patch::FilePatch, ix: usize, reverse: bool) -> Result<(), String> {
        turn_with(dir, file, ix, reverse, &HashSet::new())
    }

    fn turn_with(
        dir: &str,
        file: &patch::FilePatch,
        ix: usize,
        reverse: bool,
        undone: &HashSet<u64>,
    ) -> Result<(), String> {
        let piece = patch::hunk_patch(file, &file.hunks[ix], |id| undone.contains(&id));
        apply(dir, &file.path, &piece, reverse)
    }

    #[cfg(unix)]
    #[test]
    fn brings_back_a_deleted_file_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("modes");
        write(&dir, "run.sh", "echo\n");
        let script = Path::new(&dir).join("run.sh");
        std::fs::set_permissions(&script, PermissionsExt::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("run.sh", Path::new(&dir).join("link")).unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        for name in ["run.sh", "link"] {
            std::fs::remove_file(Path::new(&dir).join(name)).unwrap();
            turn(&dir, &asked(&dir, &["HEAD"], name, "deleted"), 0, true).unwrap();
        }
        assert_eq!(git(&dir, &["status", "--porcelain"]), "");
    }

    #[cfg(unix)]
    #[test]
    fn takes_out_and_puts_back_a_new_link() {
        let dir = scratch("link");
        let link = Path::new(&dir).join("link");
        std::os::unix::fs::symlink("nowhere", &link).unwrap();
        let file = asked(&dir, &["--no-index", "/dev/null"], "link", "added");
        turn(&dir, &file, 0, true).unwrap();
        assert!(link.symlink_metadata().is_err());
        turn(&dir, &file, 0, false).unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), Path::new("nowhere"));
    }

    #[test]
    fn does_not_claim_to_undo_a_submodule() {
        let (dir, _) = with_origin("submodule");
        let inner = Path::new(&dir).join("inner").display().to_string();
        std::fs::create_dir_all(&inner).unwrap();
        for args in [
            &["init", "-q"][..],
            &["-c", "user.name=t", "-c", "user.email=t@example.test", "commit", "-q", "--allow-empty", "-m", "one"],
        ] {
            git(&inner, args);
        }
        git(&dir, &["add", "inner"]);
        git(&dir, &["commit", "-qm", "inner"]);
        git(
            &inner,
            &["-c", "user.name=t", "-c", "user.email=t@example.test", "commit", "-q", "--allow-empty", "-m", "two"],
        );
        let said = turn(&dir, &asked(&dir, &["HEAD"], "inner", "modified"), 0, true).unwrap_err();
        assert!(said.contains("submodule"), "{said}");
    }

    #[test]
    fn never_writes_text_it_could_not_read() {
        let dir = scratch("latin");
        write(&dir, "a.txt", b"caf\xe9\n");
        write(&dir, "gone.txt", b"caf\xe9\n");
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        write(&dir, "a.txt", "tea\n");
        std::fs::remove_file(Path::new(&dir).join("gone.txt")).unwrap();
        assert!(turn(&dir, &asked(&dir, &["HEAD"], "a.txt", "modified"), 0, true).is_err());
        assert!(turn(&dir, &asked(&dir, &["HEAD"], "gone.txt", "deleted"), 0, true).is_err());
        assert_eq!(read(&dir, "a.txt"), b"tea\n");
        assert!(!Path::new(&dir).join("gone.txt").exists());
    }

    #[test]
    fn a_windows_checkout_stays_a_windows_checkout() {
        let dir = scratch("windows");
        write(&dir, "a.txt", lines("\n", &[]));
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        git(&dir, &["config", "core.autocrlf", "true"]);
        write(&dir, "a.txt", lines("\r\n", &[2]));
        let file = asked(&dir, &["HEAD"], "a.txt", "modified");
        turn(&dir, &file, 0, true).unwrap();
        assert_eq!(read(&dir, "a.txt"), lines("\r\n", &[]).as_bytes());
        turn(&dir, &file, 0, false).unwrap();
        assert_eq!(read(&dir, "a.txt"), lines("\r\n", &[2]).as_bytes());
    }

    #[test]
    fn keeps_line_endings_whatever_git_is_set_to() {
        for (n, (setting, attributes)) in
            [("true", ""), ("input", ""), ("false", ""), ("true", "* text=auto\n"), ("false", "* text=auto\n")]
                .into_iter()
                .enumerate()
        {
            for end in ["\n", "\r\n", "mixed"] {
                let lines = |end: &str, changed: &[usize]| {
                    if end != "mixed" {
                        return lines(end, changed);
                    }
                    let odd = lines("\r\n", changed);
                    odd.split_inclusive('\n')
                        .enumerate()
                        .map(|(n, line)| if n % 7 == 6 { line.replace('\r', "") } else { line.to_owned() })
                        .collect()
                };
                if end == "mixed" && !attributes.is_empty() {
                    continue;
                }
                let dir = scratch(&format!("eol{n}{}", end.len()));
                write(&dir, "a.txt", lines(end, &[]));
                write(&dir, ".gitattributes", attributes);
                git(&dir, &["add", "."]);
                git(&dir, &["commit", "-qm", "one"]);
                git(&dir, &["config", "core.autocrlf", setting]);
                write(&dir, "a.txt", lines(end, &[2, 18]));
                let file = asked(&dir, &["HEAD"], "a.txt", "modified");
                let case = format!("{setting} {attributes:?} {end:?}");
                turn(&dir, &file, 0, true).unwrap_or_else(|said| panic!("{case}: {said}"));
                assert_eq!(read(&dir, "a.txt"), lines(end, &[18]).as_bytes(), "{case}");
                turn(&dir, &file, 0, false).unwrap_or_else(|said| panic!("{case}: {said}"));
                assert_eq!(read(&dir, "a.txt"), lines(end, &[2, 18]).as_bytes(), "{case}");
            }
        }
    }

    #[test]
    fn undoes_the_piece_that_was_pressed_among_twins() {
        let dir = scratch("twins");
        let block =
            |added: bool| format!("{{\n  a\n  b\n  c\n{}  d\n  e\n  f\n}}\n", if added { "  new\n" } else { "" });
        let all = |top: &str, added: [bool; 4]| format!("{top}{}", added.map(block).concat());
        write(&dir, "a.txt", all("1\n2\n3\n4\n5\n", [false; 4]));
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        let top = "1\n9\n9\n9\n9\n9\n9\n9\n9\n9\n2\n3\n4\n5\n";
        write(&dir, "a.txt", all(top, [true; 4]));
        let file = asked(&dir, &["HEAD"], "a.txt", "modified");
        assert_eq!(file.hunks.len(), 5);
        let ids: HashSet<u64> = file.hunks.iter().map(|hunk| hunk.id).collect();
        assert_eq!(ids.len(), 5, "each piece is marked on its own");
        turn(&dir, &file, 0, true).unwrap();
        let undone = HashSet::from([file.hunks[0].id]);
        turn_with(&dir, &file, 3, true, &undone).unwrap();
        let now = String::from_utf8(read(&dir, "a.txt")).unwrap();
        assert_eq!(now, all("1\n2\n3\n4\n5\n", [true, true, false, true]));
        turn_with(&dir, &file, 3, false, &undone).unwrap();
        let now = String::from_utf8(read(&dir, "a.txt")).unwrap();
        assert_eq!(now, all("1\n2\n3\n4\n5\n", [true; 4]));
        write(&dir, "a.txt", format!("0\n{now}"));
        assert!(turn_with(&dir, &file, 3, true, &undone).is_err_and(|said| said.contains("several places")));
    }

    #[test]
    fn random_changes_come_back_byte_for_byte() {
        let dir = scratch("random");
        let mut seed = 0x9e37_79b9_u64;
        let mut roll = |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };
        let words = [
            "",
            "a",
            "b",
            "--- x",
            "+++ y",
            "@@ -1 +1 @@",
            "\\ No newline at end of file",
            " ",
            "\t",
            "\u{e9}",
            "-",
            "+",
        ];
        for round in 0..40 {
            let end = if roll(3) == 0 { "\r\n" } else { "\n" };
            let mut old: Vec<String> = Vec::new();
            for _ in 0..roll(60) {
                old.push(format!("{}{end}", words[roll(words.len() as u64) as usize]));
            }
            let mut new = old.clone();
            for _ in 0..=roll(6) {
                let at = roll(new.len() as u64 + 1) as usize;
                if roll(2) == 0 && at < new.len() {
                    new.remove(at);
                } else {
                    new.insert(at, format!("{}{end}", words[roll(words.len() as u64) as usize]));
                }
            }
            let text = |lines: &[String], cut: bool| {
                let text = lines.concat();
                if cut { text.trim_end_matches(['\r', '\n']).to_owned() } else { text }
            };
            let whole = roll(2) == 0;
            let (old, new) = (text(&old, !whole && roll(2) == 0), text(&new, !whole && roll(2) == 0));
            write(&dir, "a.txt", &old);
            git(&dir, &["add", "a.txt"]);
            write(&dir, "a.txt", &new);
            let file = asked(&dir, &[], "a.txt", "modified");
            let mut order: Vec<usize> = (0..file.hunks.len()).collect();
            for at in (1..order.len()).rev() {
                order.swap(at, roll(at as u64 + 1) as usize);
            }
            let mut undone = HashSet::new();
            let mut states = vec![new.clone().into_bytes()];
            for &ix in &order {
                turn_with(&dir, &file, ix, true, &undone).unwrap_or_else(|said| panic!("round {round}: {said}"));
                undone.insert(file.hunks[ix].id);
                states.push(read(&dir, "a.txt"));
                if whole {
                    let expected = patch::without(&file, |id| undone.contains(&id));
                    assert_eq!(
                        String::from_utf8_lossy(&states[states.len() - 1]),
                        expected,
                        "round {round} piece {ix}"
                    );
                }
            }
            assert_eq!(states.pop().unwrap(), old.as_bytes(), "round {round} undo");
            for &ix in order.iter().rev() {
                undone.remove(&file.hunks[ix].id);
                turn_with(&dir, &file, ix, false, &undone).unwrap_or_else(|said| panic!("round {round}: {said}"));
                assert_eq!(read(&dir, "a.txt"), states.pop().unwrap(), "round {round} put back");
            }
        }
    }

    #[test]
    fn undoes_in_files_with_awkward_names() {
        let dir = scratch("names");
        let mut names = vec!["-n", " lead", "a b.txt", "it's a.txt", "[x].txt", "h\u{e9}llo.txt", "a b/a b.txt"];
        if cfg!(unix) {
            names.extend(["qu\"ote", "back\\slash", "tab\there", "new\nline", "end "]);
        }
        std::fs::create_dir(Path::new(&dir).join("a b")).unwrap();
        for name in &names {
            write(&dir, name, lines("\n", &[]));
        }
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        for name in &names {
            write(&dir, name, lines("\n", &[2]));
            let file = asked(&dir, &["HEAD"], name, "modified");
            turn(&dir, &file, 0, true).unwrap_or_else(|said| panic!("{name:?}: {said}"));
            assert_eq!(read(&dir, name), lines("\n", &[]).as_bytes(), "{name:?}");
            let shown = gpui_kit::component::diff::DiffFile::parse(&file.text).unwrap();
            assert_eq!(shown[0].path().to_string(), *name);
            std::fs::remove_file(Path::new(&dir).join(name)).unwrap();
            turn(&dir, &asked(&dir, &["HEAD"], name, "deleted"), 0, true).unwrap();
        }
        assert_eq!(git(&dir, &["status", "--porcelain"]), "");
    }

    #[cfg(unix)]
    #[test]
    fn ssh_never_waits_for_a_terminal() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, _) = with_origin("ssh");
        let ssh = Path::new(&dir).join("ssh.sh");
        std::fs::write(&ssh, "#!/bin/sh\necho \"askpass $SSH_ASKPASS_REQUIRE\" >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&ssh, PermissionsExt::from_mode(0o755)).unwrap();
        git(&dir, &["config", "core.sshCommand", &ssh.display().to_string()]);
        git(&dir, &["remote", "set-url", "origin", "git@host.invalid:a/b.git"]);
        assert!(push(&dir).is_err_and(|said| said.contains("askpass force")));
    }

    #[test]
    fn works_on_crlf_files() {
        undo_one_piece("crlf", "\r\n", false);
        undo_one_piece("crlf-stripped", "\r\n", true);
    }

    #[test]
    fn refuses_a_piece_when_the_file_moved_on() {
        let dir = scratch("moved");
        let file = Path::new(&dir).join("a.txt");
        std::fs::write(&file, lines("\n", &[])).unwrap();
        git(&dir, &["add", "a.txt"]);
        git(&dir, &["commit", "-qm", "one"]);
        std::fs::write(&file, lines("\n", &[2, 18])).unwrap();
        let diff = git(&dir, &["diff"]) + "\n";
        let parsed = patch::parse("a.txt", "modified", &diff);
        let first = patch::hunk_patch(&parsed, &parsed.hunks[0], |_| false);
        // Someone else edits a context line of the piece after the diff was read.
        let moved = lines("\n", &[2, 18]).replace("4\n", "four\n");
        std::fs::write(&file, &moved).unwrap();
        assert!(apply(&dir, "a.txt", &first, true).is_err(), "a stale piece must refuse");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), moved, "refusing leaves the file alone");
    }

    #[test]
    fn undoes_new_deleted_spaced_and_renamed_files() {
        // New file: undo takes it back off disk, put-back restores it.
        let dir = scratch("newfile");
        let fresh = Path::new(&dir).join("new file.txt");
        std::fs::write(&fresh, "one\ntwo\n").unwrap();
        git(&dir, &["add", "new file.txt"]);
        let diff = git(&dir, &["diff", "--cached"]) + "\n";
        let parsed = patch::parse("new file.txt", "added", &diff);
        assert_eq!(parsed.hunks.len(), 1);
        let piece = patch::hunk_patch(&parsed, &parsed.hunks[0], |_| false);
        apply(&dir, "new file.txt", &piece, true).unwrap();
        assert!(!fresh.exists(), "undoing a new file removes it");
        apply(&dir, "new file.txt", &piece, false).unwrap();
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "one\ntwo\n");

        // Deleted file: undo brings it back, put-back deletes it again.
        let dir = scratch("deleted");
        let gone = Path::new(&dir).join("gone.txt");
        std::fs::write(&gone, "one\ntwo\n").unwrap();
        git(&dir, &["add", "gone.txt"]);
        git(&dir, &["commit", "-qm", "one"]);
        std::fs::remove_file(&gone).unwrap();
        let diff = git(&dir, &["diff"]) + "\n";
        let parsed = patch::parse("gone.txt", "deleted", &diff);
        assert_eq!(parsed.hunks.len(), 1);
        let piece = patch::hunk_patch(&parsed, &parsed.hunks[0], |_| false);
        apply(&dir, "gone.txt", &piece, true).unwrap();
        assert_eq!(std::fs::read_to_string(&gone).unwrap(), "one\ntwo\n");
        apply(&dir, "gone.txt", &piece, false).unwrap();
        assert!(!gone.exists(), "putting back a deletion removes the file again");

        // A rename reaches the desk as a deletion plus a new file (the service asks
        // git for no renames), so each half undoes on its own.
        let dir = scratch("renamed");
        let old = Path::new(&dir).join("old name.txt");
        let new = Path::new(&dir).join("new name.txt");
        std::fs::write(&old, "one\ntwo\n").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        git(&dir, &["mv", "old name.txt", "new name.txt"]);
        let removal = patch::parse(
            "old name.txt",
            "deleted",
            &(git(&dir, &["diff", "--cached", "--no-renames", "--", "old name.txt"]) + "\n"),
        );
        let addition = patch::parse(
            "new name.txt",
            "added",
            &(git(&dir, &["diff", "--cached", "--no-renames", "--", "new name.txt"]) + "\n"),
        );
        assert_eq!((removal.hunks.len(), addition.hunks.len()), (1, 1));
        apply(&dir, "old name.txt", &patch::hunk_patch(&removal, &removal.hunks[0], |_| false), true).unwrap();
        apply(&dir, "new name.txt", &patch::hunk_patch(&addition, &addition.hunks[0], |_| false), true).unwrap();
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "one\ntwo\n");
        assert!(!new.exists());
    }

    #[test]
    fn undoes_one_piece_in_a_path_with_spaces() {
        let dir = scratch("spaces");
        let file = Path::new(&dir).join("my file.txt");
        std::fs::write(&file, lines("\n", &[])).unwrap();
        git(&dir, &["add", "my file.txt"]);
        git(&dir, &["commit", "-qm", "one"]);
        std::fs::write(&file, lines("\n", &[2, 18])).unwrap();
        let diff = git(&dir, &["diff"]) + "\n";
        let parsed = patch::parse("my file.txt", "modified", &diff);
        let first = patch::hunk_patch(&parsed, &parsed.hunks[0], |_| false);
        apply(&dir, "my file.txt", &first, true).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), lines("\n", &[18]));
    }
}
