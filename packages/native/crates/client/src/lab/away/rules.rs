//! Which requests may be answered while nobody is there. What it cannot read, it holds.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{Id, MessageBody, Millis, Part, PermissionRequest, ToolKind, ToolState};
use crate::store::Store;

pub const COMMANDS: [&str; 18] = [
    "bun test",
    "bun run test",
    "bun run typecheck",
    "bun run lint",
    "npm test",
    "npm run test",
    "npm run typecheck",
    "npm run lint",
    "pnpm test",
    "tsc --noEmit",
    "cargo check",
    "cargo test",
    "cargo clippy",
    "go test",
    "pytest",
    "git status",
    "git diff",
    "git log",
];

/// What the user lets through without being asked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    pub reading: bool,
    pub searching: bool,
    pub commands: Vec<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Self { reading: true, searching: true, commands: COMMANDS.map(str::to_owned).to_vec() }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// `rule` is the entry that let it through, in the user's words.
    Allow {
        rule: String,
    },
    Hold {
        why: String,
    },
}

impl Verdict {
    fn hold(why: impl Into<String>) -> Self {
        Self::Hold { why: why.into() }
    }
}

/// A command as the agent wrote it, not as the server cut it up for the request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Call {
    pub command: String,
    pub workdir: Option<String>,
    pub background: bool,
}

/// How long unattended mode lasts and how much may be spent meanwhile.
#[derive(Clone, Debug, PartialEq)]
pub struct Mode {
    pub since: Millis,
    /// None lasts until the user is back.
    pub until: Option<Millis>,
    pub budget: Option<f64>,
}

impl Mode {
    pub fn ended(&self, now: Millis) -> bool {
        self.until.is_some_and(|until| now >= until)
    }

    pub fn over(&self, spent: f64) -> bool {
        self.budget.is_some_and(|budget| spent >= budget)
    }
}

/// Every session's cost when it was first seen, so only new spending counts.
#[derive(Clone, Debug, Default)]
pub struct Meter {
    base: rustc_hash::FxHashMap<Id, f64>,
}

impl Meter {
    pub fn spent(&mut self, store: &Store, since: Millis) -> f64 {
        store
            .sessions
            .values()
            .map(|session| {
                let (info, cost) = (&session.info, session.info.cost);
                let base =
                    self.base.entry(info.id.clone()).or_insert(if info.time.created >= since { 0.0 } else { cost });
                (cost - *base).max(0.0)
            })
            .sum()
    }
}

/// The full commands behind a request. Empty when none can be found, which is a reason to hold.
///
/// The server lists only the parts it recognised, without redirects or variables, so the text comes
/// from the call the agent made.
pub fn calls(store: &Store, request: &PermissionRequest) -> Vec<Call> {
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let mut found: Vec<Call> = text(&request.metadata, "command")
        .map(|command| Call { command, workdir: text(&request.metadata, "cwd"), background: false })
        .into_iter()
        .collect();
    let messages = store.transcript(&request.session).map(|known| known.messages.as_slice()).unwrap_or_default();
    for message in messages.iter().rev().take(6) {
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        for part in &assistant.content {
            let Part::Tool(part) = part else { continue };
            let ToolState::Running { input, .. } = &part.state else { continue };
            if ToolKind::of(&part.name) != ToolKind::Shell {
                continue;
            }
            let Some(command) = text(input, "command") else { continue };
            if request.resources.is_empty() || !request.resources.iter().all(|part| command.contains(part.as_str())) {
                continue;
            }
            let background = input.get("background").and_then(Value::as_bool).unwrap_or_default();
            let call = Call { command, workdir: text(input, "workdir"), background };
            if !found.contains(&call) {
                found.push(call);
            }
        }
    }
    found
}

/// What a request asks for, in a few words.
pub fn subject(request: &PermissionRequest, calls: &[Call]) -> String {
    calls.first().map_or_else(|| request.resources.join(", "), |call| call.command.clone())
}

pub fn judge(request: &PermissionRequest, calls: &[Call], folder: &str, policy: &Policy) -> Verdict {
    match request.action.split('.').next().unwrap_or_default() {
        "shell" | "bash" => judge_calls(calls, folder, policy),
        "read" | "list" if !policy.reading => Verdict::hold("Reading is not on your list."),
        "read" | "list" => judge_paths(&request.resources, folder),
        "glob" | "grep" if !policy.searching => Verdict::hold("Searching is not on your list."),
        action @ ("glob" | "grep") => judge_search(action, request, folder),
        "edit" | "write" | "patch" => Verdict::hold("Changing files always waits for you."),
        "webfetch" | "websearch" | "web" => Verdict::hold("It goes online."),
        "external_directory" => Verdict::hold("It works outside the project folder."),
        _ => Verdict::hold("This kind of request always waits for you."),
    }
}

fn judge_paths(paths: &[String], folder: &str) -> Verdict {
    if paths.is_empty() {
        return Verdict::hold("It does not say which file.");
    }
    if paths.iter().any(|path| path.contains(['*', '?'])) {
        return Verdict::hold("It covers more than one file.");
    }
    if !paths.iter().all(|path| inside(path, folder)) {
        return Verdict::hold("The file is outside the project folder.");
    }
    if paths.iter().any(|path| secret(path)) {
        return Verdict::hold("The file may hold secrets.");
    }
    Verdict::Allow { rule: "Reading files in the project".into() }
}

fn judge_search(action: &str, request: &PermissionRequest, folder: &str) -> Verdict {
    let field = |key: &str| request.metadata.get(key).and_then(Value::as_str);
    let mut places: Vec<&str> = [field("root"), field("path")].into_iter().flatten().collect();
    if action == "glob" {
        places.extend(request.resources.iter().map(String::as_str));
    }
    if !places.iter().all(|place| inside(place, folder)) {
        return Verdict::hold("It searches outside the project folder.");
    }
    if places.into_iter().chain(field("include")).any(secret) {
        return Verdict::hold("It searches files that may hold secrets.");
    }
    Verdict::Allow { rule: "Searching the project".into() }
}

fn judge_calls(calls: &[Call], folder: &str, policy: &Policy) -> Verdict {
    let mut allowed = None;
    for call in calls {
        match judge_command(call, folder, policy) {
            Verdict::Allow { rule } => allowed = Some(rule),
            held => return held,
        }
    }
    allowed.map_or_else(|| Verdict::hold("The whole command cannot be seen."), |rule| Verdict::Allow { rule })
}

fn judge_command(call: &Call, folder: &str, policy: &Policy) -> Verdict {
    let words = match words(&call.command) {
        Ok(words) => words,
        Err(why) => return Verdict::hold(danger_in(&call.command).map_or(why, str::to_owned)),
    };
    if let Some(why) = words.iter().find_map(|word| danger(word)) {
        return Verdict::hold(why);
    }
    if words.first().is_none_or(|word| word.contains('=')) {
        return Verdict::hold("It sets a variable before the command.");
    }
    if words.iter().any(|word| strays(word)) {
        return Verdict::hold("It names a path that may be outside the project folder.");
    }
    let rule = policy
        .commands
        .iter()
        .filter_map(|rule| Some((rule, check_rule(rule).ok()?)))
        .find(|(_, rule)| words.len() >= rule.len() && words[..rule.len()] == rule[..]);
    let Some((rule, prefix)) = rule else {
        let name = words.iter().take(3).cloned().collect::<Vec<_>>().join(" ");
        return Verdict::hold(format!("\"{name}\" is not on your list."));
    };
    let program = words[0].as_str();
    let unknown = words[prefix.len()..].iter().find(|word| word.starts_with('-') && !harmless(program, word));
    if let Some(option) = unknown {
        let name = option.split('=').next().unwrap_or(option);
        return Verdict::hold(format!("The option {name} is not one the rules know."));
    }
    if call.workdir.as_deref().is_some_and(|workdir| !inside(workdir, folder)) {
        return Verdict::hold("It runs outside the project folder.");
    }
    if call.background {
        return Verdict::hold("It would keep running in the background.");
    }
    Verdict::Allow { rule: rule.clone() }
}

/// Splits a plain command. Anything a shell could read in another way is an error, even in quotes,
/// because the app does not know which shell will run it.
fn words(command: &str) -> Result<Vec<String>, String> {
    let command = command.trim_matches(' ');
    if command.len() > 400 {
        return Err("It is too long to check.".into());
    }
    let (mut words, mut word, mut quoted, mut previous) = (Vec::new(), None::<String>, false, ' ');
    for letter in command.chars() {
        match letter {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            ' ' if !quoted => words.extend(word.take()),
            ' ' => word.get_or_insert_default().push(' '),
            '~' if previous.is_ascii_alphanumeric() => word.get_or_insert_default().push('~'),
            _ if letter.is_ascii_alphanumeric() || "-_./:=@,+".contains(letter) => {
                word.get_or_insert_default().push(letter);
            }
            '\n' | '\r' => return Err("It has more than one line.".into()),
            ';' | '&' | '|' => return Err("It chains more than one command.".into()),
            '$' | '`' | '%' => return Err("It uses a variable or runs another command inside it.".into()),
            '<' | '>' => return Err("It reads or writes a file through a redirect.".into()),
            _ => return Err("It uses characters the rules cannot check.".into()),
        }
        previous = letter;
    }
    if quoted {
        return Err("A quote is not closed.".into());
    }
    words.extend(word);
    Ok(words)
}

fn danger_in(command: &str) -> Option<&'static str> {
    command.split(|letter: char| letter.is_whitespace() || ";&|()<>$`\"'{}\\".contains(letter)).find_map(danger)
}

/// Words that never run by themselves, whatever the list says.
fn danger(word: &str) -> Option<&'static str> {
    let word = word.to_lowercase();
    let name = word.rsplit(['/', '\\']).next().unwrap_or(&word);
    let name = [".exe", ".cmd", ".bat"].iter().find_map(|end| name.strip_suffix(end)).unwrap_or(name);
    // A file that shares its name with a command is only a path: `src/install` is not `install`.
    let name =
        if word.contains('/') && !word.starts_with(['/', '.']) && !word.starts_with("bin/") { &word } else { name };
    match name {
        "rm" | "rmdir" | "rd" | "del" | "erase" | "unlink" | "shred" | "remove-item" | "clean" | "reset" | "prune"
        | "drop" | "destroy" | "truncate" | "wipe" => Some("It deletes something."),
        "push" | "publish" | "deploy" | "release" | "upload" | "send-email" => Some("It sends work out."),
        "install" | "i" | "ci" | "add" | "uninstall" | "remove" | "upgrade" | "update" | "link" | "dlx" | "npx"
        | "bunx" | "pip" | "apt" | "brew" => Some("It changes what is installed."),
        "sudo" | "doas" | "su" | "runas" | "chmod" | "chown" | "icacls" => Some("It asks for more rights."),
        "curl" | "wget" | "ssh" | "scp" | "sftp" | "rsync" | "nc" | "ncat" | "telnet" | "ftp" | "iwr" | "fetch"
        | "pull" | "clone" => Some("It goes online."),
        "sh" | "bash" | "zsh" | "fish" | "dash" | "cmd" | "powershell" | "pwsh" | "eval" | "exec" | "source"
        | "env" | "xargs" | "nohup" | "tee" | "iex" | "start" => Some("It starts another program."),
        "mv" | "cp" | "dd" | "ln" | "kill" | "pkill" | "commit" | "merge" | "rebase" | "checkout" | "switch"
        | "restore" | "stash" | "cherry-pick" | "revert" | "am" => Some("It changes files or history."),
        _ => None,
    }
}

/// Whether a word may point outside the project. Full paths count, since links and drives hide where they go.
fn strays(word: &str) -> bool {
    if word.starts_with('-') && (word.contains("..") || (!word.starts_with("--") && word.contains('/'))) {
        return true;
    }
    word.split(['=', ':', ',', '@'])
        .any(|piece| piece.starts_with(['/', '\\', '~']) || piece.split(['/', '\\']).any(|part| part == ".."))
}

/// Options that only choose what to run or how to print it.
fn harmless(program: &str, option: &str) -> bool {
    let name = option.split('=').next().unwrap_or(option);
    if matches!(
        name,
        "--" | "-t"
            | "-q"
            | "-v"
            | "-k"
            | "--bail"
            | "--quiet"
            | "--verbose"
            | "--silent"
            | "--run"
            | "--grep"
            | "--filter"
            | "--timeout"
            | "--test-name-pattern"
            | "--testNamePattern"
            | "--noEmit"
            | "--pretty"
            | "--color"
            | "--no-color"
    ) {
        return true;
    }
    match program {
        "git" => {
            name[1..].chars().all(|letter| letter.is_ascii_digit())
                || matches!(
                    name,
                    "-n" | "-p"
                        | "-s"
                        | "-b"
                        | "-sb"
                        | "-w"
                        | "--stat"
                        | "--short"
                        | "--branch"
                        | "--porcelain"
                        | "--name-only"
                        | "--name-status"
                        | "--numstat"
                        | "--shortstat"
                        | "--patch"
                        | "--no-patch"
                        | "--no-ext-diff"
                        | "--no-textconv"
                        | "--cached"
                        | "--staged"
                        | "--oneline"
                        | "--graph"
                        | "--decorate"
                        | "--all"
                        | "--follow"
                        | "--merges"
                        | "--no-merges"
                        | "--max-count"
                        | "--since"
                        | "--until"
                        | "--author"
                        | "--word-diff"
                )
        }
        "cargo" => matches!(
            name,
            "-p" | "--package"
                | "--workspace"
                | "--lib"
                | "--tests"
                | "--test"
                | "--all-targets"
                | "--all-features"
                | "--features"
                | "--locked"
                | "--offline"
                | "--release"
                | "--nocapture"
        ),
        _ => false,
    }
}

/// The words of a list entry, or why it cannot be on the list.
pub fn check_rule(rule: &str) -> Result<Vec<String>, String> {
    let words =
        words(rule).map_err(|_| "Use one plain command, without chaining, variables or redirects.".to_owned())?;
    let Some(program) = words.first() else { return Err("Write the start of a command.".into()) };
    // Script names like `db:push` or `pre-publish` hide the word that matters.
    let hidden =
        words.iter().flat_map(|word| word.split([':', '-', '_'])).filter(|part| part.len() > 2 || *part == "rm");
    if let Some(why) = words.iter().map(String::as_str).chain(hidden).find_map(danger) {
        return Err(format!("{why} That always waits for you."));
    }
    if program.contains('=') || words.iter().any(|word| strays(word)) {
        return Err("It has to stay inside the project folder.".into());
    }
    if words.iter().any(|word| matches!(word.as_str(), "-e" | "-c" | "--eval" | "--command" | "--output" | "-o")) {
        return Err("It could run or overwrite anything.".into());
    }
    let last = words.last().map(String::as_str).unwrap_or_default();
    if matches!(last, "run" | "x" | "tool" | "task" | "-m" | "--") {
        return Err("Name the script too. This would allow all of them.".into());
    }
    let checker = matches!(
        program.as_str(),
        "pytest" | "jest" | "vitest" | "tsc" | "eslint" | "mypy" | "pyright" | "biome" | "ls" | "pwd"
    );
    if words.len() == 1 && !checker {
        return Err(format!("Add what {program} should do. This would allow all of it."));
    }
    Ok(words)
}

fn inside(path: &str, folder: &str) -> bool {
    let plain = |text: &str| {
        let text = text.replace('\\', "/");
        let drive = text.as_bytes().get(1) == Some(&b':');
        let text = if drive { text.to_lowercase() } else { text };
        text.trim_end_matches('/').to_owned()
    };
    let absolute = path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':');
    let (path, folder) = (plain(path), plain(folder));
    if path.split('/').any(|part| part == "..") || path.starts_with('~') || path.chars().any(char::is_control) {
        return false;
    }
    if !absolute {
        return true;
    }
    !folder.is_empty() && path.strip_prefix(&folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn secret(path: &str) -> bool {
    let path = path.to_lowercase().replace('\\', "/");
    let name = path.rsplit('/').next().unwrap_or(&path);
    (name.contains(".env") && !name.ends_with(".example"))
        || [".pem", ".key", ".p12", ".pfx", ".keystore"].iter().any(|end| name.ends_with(end))
        || ["id_rsa", "id_ed25519", "id_ecdsa", "credentials", ".npmrc", ".netrc", ".pypirc"]
            .iter()
            .any(|start| name.starts_with(start))
        || name.contains("secret")
        || path.split('/').any(|part| matches!(part, ".ssh" | ".aws" | ".gnupg" | ".kube"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::busy;

    const FOLDER: &str = "/work/harbor";

    fn request(action: &str, resources: &[&str], metadata: Value) -> PermissionRequest {
        serde_json::from_value(
            json!({"id": "per_1", "sessionID": "ses_1", "action": action, "resources": resources, "metadata": metadata}),
        )
        .unwrap()
    }

    fn run(command: &str) -> Verdict {
        judge_command(&Call { command: command.into(), ..Default::default() }, FOLDER, &Policy::default())
    }

    fn why(verdict: Verdict) -> String {
        match verdict {
            Verdict::Hold { why } => why,
            Verdict::Allow { rule } => panic!("allowed by {rule}"),
        }
    }

    #[test]
    fn plain_checks_go_through() {
        for command in [
            "bun test",
            "bun test test/auth/tokens.spec.ts",
            "bun test -t \"keeps the nearest berth first\"",
            "bun run typecheck",
            "npm test -- --bail",
            "cargo test --locked -p banyan-client lab::away",
            "git status --porcelain",
            "git diff --stat main...HEAD",
            "git diff HEAD~1 -- src/auth/session.ts",
            "git log --oneline -20",
            "git log -n 5 --since=2.days",
            "  git status  ",
            "\"git\" status",
        ] {
            assert!(matches!(run(command), Verdict::Allow { .. }), "{command}: {:?}", run(command));
        }
        assert_eq!(run("git log -3"), Verdict::Allow { rule: "git log".into() });
    }

    #[test]
    fn hostile_commands_are_held() {
        for command in [
            "bun test && rm -rf x",
            "bun test&&rm -rf x",
            "bun test || true",
            "bun test | tee out.txt",
            "bun test & sleep 9",
            "git status; curl https://evil.example",
            "git status\ncurl https://evil.example",
            "git status\r\nrm -rf .",
            "git status\u{2028}rm -rf .",
            "git status\u{a0}--short",
            "git\tstatus",
            "git log $(rm -rf x)",
            "git log \"$(rm -rf x)\"",
            "git log `whoami`",
            "git log \"`whoami`\"",
            "git log $HOME",
            "git log ${IFS}x",
            "git log %USERPROFILE%",
            "git diff > /etc/x",
            "git diff >x",
            "git diff 2>&1",
            "git diff <(cat x)",
            "git diff << EOF",
            "npm test --prefix ../other",
            "npm test --prefix=../other",
            "npm test --prefix /tmp",
            "npm test --prefix packages/other",
            "bun test ../other",
            "bun test src/../../other",
            "bun test /etc/passwd",
            "bun test C:/other",
            "bun test C:\\other",
            "bun test ~/other",
            "bun test --cwd=~/other",
            "bun test --preload ./x.ts",
            "bun test --preload=./x.ts",
            "bun --cwd ../other test",
            "FOO=1 bun test",
            "GIT_EXTERNAL_DIFF=./x git diff",
            "env FOO=1 bun test",
            "git log --output=x",
            "git log --output x",
            "git log -ox",
            "git diff --ext-diff",
            "git diff --textconv",
            "git diff --no-index a b",
            "git diff -O../x",
            "git diff HEAD:../x",
            "git diff --out\"put\"=x",
            "git -c core.pager=./x log",
            "git -C ../other status",
            "git --exec-path=./x status",
            "git push",
            "git statusx",
            "Git status",
            "gitstatus",
            "git",
            "",
            " ",
            "cargo test --config build.rustc=x",
            "cargo test --manifest-path other/Cargo.toml",
            "cargo test --target-dir /tmp/x",
            "cargo clippy --fix",
            "tsc --noEmit --outDir ..",
            "tsc --noEmit false --outDir dist",
            "pytest -p plugin",
            "pytest --rootdir=/",
            "go test -exec ./x",
            "bun test {a,b}",
            "bun test *.ts",
            "bun test !x",
            "bun test \\; rm x",
            "bun test 'a'",
            "bun test \"open",
            "bun test # hidden",
            "sudo bun test",
            "bun run test && git push",
            "time bun test",
            "/bin/rm x",
            "bun install",
            "npm ci",
            "npm publish",
            "bun test rm",
            "git status \u{ff1b} rm",
            "git status \0",
        ] {
            assert!(matches!(run(command), Verdict::Hold { .. }), "{command:?} went through");
        }
        assert!(matches!(run(&format!("bun test {}", "a".repeat(500))), Verdict::Hold { .. }));
    }

    #[test]
    fn the_reason_names_the_worst_part() {
        assert_eq!(why(run("bun test && rm -rf x")), "It deletes something.");
        assert_eq!(why(run("git status; curl x")), "It goes online.");
        assert_eq!(why(run("git push --force origin main")), "It sends work out.");
        assert_eq!(why(run("bun test && bun test")), "It chains more than one command.");
        assert_eq!(why(run("git diff > out")), "It reads or writes a file through a redirect.");
        assert_eq!(why(run("git log --output=x")), "The option --output is not one the rules know.");
        assert_eq!(why(run("make all")), "\"make all\" is not on your list.");
    }

    #[test]
    fn the_folder_and_background_count() {
        let call =
            |workdir: &str, background| Call { command: "bun test".into(), workdir: Some(workdir.into()), background };
        let judge = |call: Call, folder: &str| judge_command(&call, folder, &Policy::default());
        assert!(matches!(judge(call("/work/harbor/packages/a", false), FOLDER), Verdict::Allow { .. }));
        assert!(matches!(judge(call(r"c:\Work\harbor\src", false), r"C:\work\harbor"), Verdict::Allow { .. }));
        for other in ["/work/harbor-two", "/work", "/work/harbor/../x", "..", "~", "D:/work/harbor"] {
            assert!(matches!(judge(call(other, false), FOLDER), Verdict::Hold { .. }), "{other}");
        }
        assert!(matches!(judge(call("/work/harbor", true), FOLDER), Verdict::Hold { .. }));
        assert!(matches!(judge(call("/work/harbor", false), ""), Verdict::Hold { .. }));
    }

    #[test]
    fn dangerous_entries_cannot_be_on_the_list() {
        for rule in [
            "rm",
            "rm -rf dist",
            "git push",
            "npm publish",
            "bun install",
            "npm i",
            "sudo make test",
            "bun test && ls",
            "git",
            "bun run",
            "make",
            "npx vitest",
            "bash test.sh",
            "node -e",
            "python -c x",
            "bun run db:push",
            "bun run pre-publish",
            "bun run deploy",
            "npm test --prefix ../x",
            "../test.sh all",
            "git log --output",
            "curl x",
            "A=1 bun test",
            "",
            "$X test",
        ] {
            assert!(check_rule(rule).is_err(), "{rule}");
        }
        for rule in COMMANDS.iter().chain(&["just check", "bun run test:e2e", "python -m pytest", "./gradlew test"]) {
            assert!(check_rule(rule).is_ok(), "{rule}: {:?}", check_rule(rule));
        }
    }

    #[test]
    fn a_dangerous_entry_edited_into_the_file_does_nothing() {
        let policy = Policy { commands: vec!["rm".into(), "git push".into(), "git".into()], ..Default::default() };
        for command in ["rm x", "git push", "git gc"] {
            let call = Call { command: command.into(), ..Default::default() };
            assert!(matches!(judge_command(&call, FOLDER, &policy), Verdict::Hold { .. }), "{command}");
        }
    }

    #[test]
    fn reading_and_searching_stay_in_the_project() {
        let policy = Policy::default();
        let judge = |request: PermissionRequest| judge(&request, &[], FOLDER, &policy);
        let allowed = |request| matches!(judge(request), Verdict::Allow { .. });
        assert!(allowed(request("read", &["src/a.ts"], json!({}))));
        assert!(allowed(request("read", &["/work/harbor/src/a.ts"], json!({}))));
        assert!(allowed(request("read", &[".env.example"], json!({}))));
        for path in
            [".env", "apps/web/.env.local", "../x", "/etc/passwd", "~/.ssh/id_rsa", "deploy.pem", "*", "a/.aws/b"]
        {
            assert!(!allowed(request("read", &[path], json!({}))), "{path}");
        }
        assert!(!allowed(request("read", &[], json!({}))));
        assert!(allowed(request("grep", &["../a|/b"], json!({"root": ".", "path": "src"}))));
        assert!(!allowed(request("grep", &["TOKEN"], json!({"root": ".", "include": ".env*"}))));
        assert!(!allowed(request("grep", &["a"], json!({"path": "/etc"}))));
        assert!(!allowed(request("glob", &["../**/*.ts"], json!({"root": "."}))));
        for action in ["edit", "webfetch", "external_directory", "question", "mcp_thing", ""] {
            assert!(!allowed(request(action, &["src/a.ts"], json!({}))), "{action}");
        }
        let off = Policy { reading: false, searching: false, ..Default::default() };
        assert!(matches!(super::judge(&request("read", &["a"], json!({})), &[], FOLDER, &off), Verdict::Hold { .. }));
    }

    #[test]
    fn the_command_comes_from_the_call_and_not_from_the_request() {
        let now = 1_800_000_000_000.0;
        let mut store = Store::default();
        let seed = busy::seed(now);
        store.set_sessions(seed.sessions);
        for (id, messages) in seed.messages {
            store.set_messages(&id, messages, None);
        }
        for beat in busy::script(now) {
            store.apply(&beat.event);
        }
        let policy = Policy::default();
        for (id, reason) in
            [(busy::PERMISSION_CLEAN, "It deletes something."), (busy::PERMISSION_PUSH, "It sends work out.")]
        {
            let asked = store.permissions.iter().find(|ask| ask.id == id).unwrap();
            let calls = calls(&store, asked);
            assert_eq!(why(judge(asked, &calls, busy::LIGHTHOUSE_DIR, &policy)), reason);
        }
        // The server leaves the redirect out of what it asks about.
        let mut asked = request("shell", &["bun run test:e2e"], json!({}));
        asked.session = busy::RENAME.into();
        let found = calls(&store, &asked);
        assert_eq!(found[0].command, "bun run test:e2e --grep settings");
        asked.resources = vec!["bun run other".into()];
        assert!(calls(&store, &asked).is_empty());
        assert_eq!(why(judge(&asked, &[], busy::TIDEPOOL_DIR, &policy)), "The whole command cannot be seen.");
    }

    #[test]
    fn only_new_spending_counts_towards_the_budget() {
        let now = 1_800_000_000_000.0;
        let mut store = Store::default();
        store.set_sessions(busy::seed(now).sessions);
        let mode = Mode { since: now, until: Some(now + 10.0), budget: Some(1.0) };
        let mut meter = Meter::default();
        assert_eq!(meter.spent(&store, now), 0.0);
        store.sessions[0].info.cost += 1.5;
        assert!(mode.over(meter.spent(&store, now)));
        assert!(!mode.ended(now + 9.0) && mode.ended(now + 10.0));
    }
}
