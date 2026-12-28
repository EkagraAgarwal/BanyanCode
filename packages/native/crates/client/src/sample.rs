//! Writes a tiny project with one planted bug and a test that shows it, to try an agent on.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::runtime;

pub const NAME: &str = "banyancode-sample";
/// What the test needs, and how to run it.
pub const RUNTIME: &str = "node";
pub const TEST: &str = "node test.js";
/// A first message that has the agent find the bug.
pub const PROMPT: &str = "The test in this project fails. Run \"node test.js\", find the cause, fix it, and run the test again to show that it passes.";

const COPIES: usize = 200;

const FILES: &[(&str, &str)] = &[
    (
        "README.md",
        "# Sample project

A tiny shop with one planted bug. Use it to try BanyanCode without touching your own code.

## The bug

An order of three or more items should get 10% off.
An order of exactly three items pays the full price.
The mistake is in `src/cart.js`, and `test.js` fails because of it.

## Run the test

You need Node.js. There is nothing to install.

```sh
node test.js
```

One of the four checks fails until the bug is fixed.

## Files

- `src/cart.js` adds up an order. All prices are in cents.
- `src/receipt.js` prints an order as text.
- `test.js` checks both.

Delete this folder when you are done with it.
",
    ),
    (
        "package.json",
        "{
  \"name\": \"banyancode-sample\",
  \"version\": \"1.0.0\",
  \"private\": true,
  \"scripts\": {
    \"test\": \"node test.js\"
  }
}
",
    ),
    (
        "src/cart.js",
        "const BULK_SIZE = 3
const BULK_DISCOUNT = 0.1

function count(items) {
  return items.reduce((sum, item) => sum + item.quantity, 0)
}

function total(items) {
  const full = items.reduce((sum, item) => sum + item.price * item.quantity, 0)
  if (count(items) > BULK_SIZE) return Math.round(full * (1 - BULK_DISCOUNT))
  return full
}

module.exports = { count, total }
",
    ),
    (
        "src/receipt.js",
        "const { total } = require(\"./cart\")

function money(cents) {
  return `$${(cents / 100).toFixed(2)}`
}

function receipt(items) {
  const lines = items.map((item) => `${item.quantity} x ${item.name}  ${money(item.price * item.quantity)}`)
  return [...lines, `Total  ${money(total(items))}`].join(\"\\n\")
}

module.exports = { receipt }
",
    ),
    (
        "test.js",
        "const assert = require(\"node:assert\")
const { total } = require(\"./src/cart\")
const { receipt } = require(\"./src/receipt\")

const mug = (quantity) => [{ name: \"Mug\", price: 1000, quantity }]

const checks = {
  \"two items cost the full price\": () => assert.strictEqual(total(mug(2)), 2000),
  \"three items get 10% off\": () => assert.strictEqual(total(mug(3)), 2700),
  \"four items get 10% off\": () => assert.strictEqual(total(mug(4)), 3600),
  \"a receipt ends with the total\": () => assert.ok(receipt(mug(1)).endsWith(\"Total  $10.00\")),
}

let failed = 0
for (const [name, check] of Object.entries(checks)) {
  try {
    check()
    console.log(`ok    ${name}`)
  } catch (error) {
    failed += 1
    console.log(`FAIL  ${name}: ${error.message.replace(/\\s+/g, \" \")}`)
  }
}
console.log(failed === 0 ? \"All checks passed.\" : `${failed} of ${Object.keys(checks).length} checks failed.`)
process.exitCode = failed === 0 ? 0 : 1
",
    ),
];

#[derive(Clone, Debug, PartialEq)]
pub enum History {
    /// The files are in a first commit.
    Committed,
    /// Git is not installed, so the folder is not a repository.
    NoGit,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub directory: PathBuf,
    pub history: History,
}

/// Writes the project into a new folder inside `parent`. Fails with words for the user.
pub async fn make(parent: PathBuf) -> Result<Made, String> {
    runtime::spawn(async move {
        tokio::task::spawn_blocking(move || write(&parent))
            .await
            .unwrap_or_else(|_| Err("Writing the sample project stopped unexpectedly.".into()))
    })
    .await
}

fn write(parent: &Path) -> Result<Made, String> {
    if !parent.is_dir() {
        return Err(format!("{} is not a folder on this computer.", parent.display()));
    }
    let directory = fresh(parent)?;
    for (path, text) in FILES {
        let path = directory.join(path);
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, text))
            .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
    }
    let history = commit(&directory);
    Ok(Made { directory, history })
}

/// Makes a folder that was not there before, so nothing is ever overwritten.
fn fresh(parent: &Path) -> Result<PathBuf, String> {
    for copy in 1..=COPIES {
        let name = if copy == 1 { NAME.to_owned() } else { format!("{NAME}-{copy}") };
        let directory = parent.join(name);
        match std::fs::create_dir(&directory) {
            Ok(()) => return Ok(directory),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("Could not make a folder in {}: {error}", parent.display())),
        }
    }
    Err(format!("{} already holds {COPIES} sample projects. Delete some, or choose another folder.", parent.display()))
}

fn commit(directory: &Path) -> History {
    let steps: [&[&str]; 3] = [
        &["init", "--quiet"],
        &["add", "--all"],
        &["commit", "--quiet", "--no-verify", "--message", "Sample project with one planted bug"],
    ];
    for step in steps {
        match git(directory, step) {
            Ok(()) => {}
            Err(history) => return history,
        }
    }
    History::Committed
}

fn git(directory: &Path, args: &[&str]) -> Result<(), History> {
    let mut command = Command::new("git");
    command
        // Only for these calls. The user's own git settings stay as they are.
        .args(["-c", "user.name=BanyanCode sample", "-c", "user.email=sample@localhost"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(directory)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    let output = command.output().map_err(|error| match error.kind() {
        ErrorKind::NotFound => History::NoGit,
        _ => History::Failed(format!("Git could not start: {error}")),
    })?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(History::Failed(if said.is_empty() { "Git failed without saying why.".into() } else { said }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUG: &str = "count(items) > BULK_SIZE";
    const FIXED: &str = "count(items) >= BULK_SIZE";

    fn run(directory: &Path, program: &str, args: &[&str]) -> Option<(bool, String)> {
        let output = Command::new(program).args(args).current_dir(directory).output().ok()?;
        Some((output.status.success(), String::from_utf8_lossy(&output.stdout).into_owned()))
    }

    #[test]
    fn writes_every_file_into_a_new_folder() {
        let parent = tempfile::tempdir().unwrap();
        let made = futures::executor::block_on(make(parent.path().to_owned())).unwrap();
        assert_eq!(made.directory, parent.path().join(NAME));
        for (path, text) in FILES {
            assert_eq!(std::fs::read_to_string(made.directory.join(path)).unwrap(), *text);
        }
    }

    #[test]
    fn never_overwrites() {
        let parent = tempfile::tempdir().unwrap();
        let mine = parent.path().join(NAME);
        std::fs::create_dir(&mine).unwrap();
        std::fs::write(mine.join("README.md"), "mine").unwrap();
        // A file in the way counts as taken too.
        std::fs::write(parent.path().join(format!("{NAME}-2")), "a file").unwrap();
        let made = write(parent.path()).unwrap();
        assert_eq!(made.directory, parent.path().join(format!("{NAME}-3")));
        assert_eq!(std::fs::read_to_string(mine.join("README.md")).unwrap(), "mine");
        assert_eq!(std::fs::read_dir(&mine).unwrap().count(), 1);
    }

    #[test]
    fn a_missing_parent_is_said_in_words() {
        let parent = tempfile::tempdir().unwrap();
        let error = write(&parent.path().join("gone")).unwrap_err();
        assert!(error.ends_with("is not a folder on this computer."), "{error}");
        assert!(!parent.path().join("gone").exists());
    }

    #[test]
    fn makes_one_commit_with_a_local_name() {
        let parent = tempfile::tempdir().unwrap();
        let made = write(parent.path()).unwrap();
        if made.history == History::NoGit {
            return;
        }
        assert_eq!(made.history, History::Committed);
        let git = |args: &[&str]| run(&made.directory, "git", args).unwrap().1;
        assert_eq!(git(&["log", "--format=%an <%ae>"]).trim(), "BanyanCode sample <sample@localhost>");
        assert_eq!(git(&["status", "--porcelain"]), "");
        assert_eq!(git(&["ls-files"]).lines().count(), FILES.len());
        assert_eq!(git(&["config", "--local", "--get", "user.email"]), "", "the name must not stick to the folder");
    }

    #[test]
    fn the_test_fails_until_the_bug_is_fixed() {
        let parent = tempfile::tempdir().unwrap();
        let made = write(parent.path()).unwrap();
        let Some((passed, said)) = run(&made.directory, RUNTIME, &["test.js"]) else { return };
        assert!(!passed);
        assert!(said.contains("FAIL  three items get 10% off"), "{said}");
        assert!(said.contains("1 of 4 checks failed."), "{said}");
        let path = made.directory.join("src/cart.js");
        let code = std::fs::read_to_string(&path).unwrap();
        assert_eq!(code.matches(BUG).count(), 1);
        std::fs::write(&path, code.replace(BUG, FIXED)).unwrap();
        let (passed, said) = run(&made.directory, RUNTIME, &["test.js"]).unwrap();
        assert!(passed && said.contains("All checks passed."), "{said}");
    }

    #[test]
    fn the_words_match_the_files() {
        let text = |name: &str| FILES.iter().find(|file| file.0 == name).unwrap().1;
        assert!(text("README.md").contains(TEST) && PROMPT.contains(TEST) && text("package.json").contains(TEST));
        assert!(text("README.md").contains("Node.js") && text("README.md").contains("exactly three"));
        serde_json::from_str::<serde_json::Value>(text("package.json")).unwrap();
    }
}
