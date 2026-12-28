//! What a shell command is for.

/// The single commands of a line, each as words.
fn parts(command: &str) -> Vec<Vec<&str>> {
    // What follows `<<` is a file's text, not commands.
    let command = command.split_once("<<").map_or(command, |(head, _)| head);
    command
        .split(['\n', ';', '|', '&'])
        .map(|part| {
            part.split_whitespace()
                // `CI=1 bun test` runs `bun test`.
                .skip_while(|word| word.contains('=') && !word.starts_with('-'))
                .collect::<Vec<_>>()
        })
        // `2>&1` and `&>log` leave these behind.
        .filter(|words| words.first().is_some_and(|first| *first != "1" && !first.starts_with('>')))
        .collect()
}

/// Programs whose exit code says "nothing found" or "it differs", not that something broke.
fn looks(words: &[&str]) -> bool {
    const LOOK: &[&str] = &[
        "cat", "ls", "grep", "rg", "ugrep", "find", "head", "tail", "echo", "cd", "pwd", "which", "where", "diff",
        "cmp", "test", "[", "sed", "awk", "wc", "stat", "file", "tree", "less", "type", "true", "sleep", "sort",
        "pgrep", "kill", "pkill", "command", "git",
    ];
    words.first().is_some_and(|first| LOOK.contains(first))
}

pub fn only_looks(command: &str) -> bool {
    parts(command).iter().all(|words| looks(words))
}

/// Where in the words the check is named: `bun run typecheck` gives 2.
fn check_word(words: &[&str]) -> Option<usize> {
    const CHECKS: &[&str] = &[
        "test",
        "tests",
        "check",
        "typecheck",
        "type-check",
        "lint",
        "clippy",
        "build",
        "spec",
        "pytest",
        "jest",
        "vitest",
        "tsc",
        "tsgo",
        "eslint",
        "biome",
        "oxlint",
        "ruff",
        "mypy",
        "pyright",
        "rspec",
        "phpunit",
        "ctest",
        "playwright",
        "nextest",
        "vet",
        "verify",
        "make",
        "ninja",
        "unittest",
    ];
    // `mkdir build` and `npm install jest` only name one.
    let names = matches!(words.first(), Some(&("mkdir" | "cp" | "mv" | "rm" | "touch" | "chmod" | "tar")))
        || matches!(words.get(1), Some(&("install" | "add" | "i" | "remove" | "uninstall")));
    if looks(words) || names {
        return None;
    }
    words.iter().take(6).position(|word| {
        let word = word.rsplit('/').next().unwrap_or(word);
        CHECKS.contains(&word.split(':').next().unwrap_or(word))
    })
}

pub fn is_check(command: &str) -> bool {
    parts(command).iter().any(|words| check_word(words).is_some())
}

/// Whether a later command does over what an earlier one tried.
pub fn same_job(earlier: &str, later: &str) -> bool {
    if earlier == later {
        return true;
    }
    let later = parts(later);
    let mut wanted = parts(earlier);
    wanted.retain(|words| !looks(words));
    let job = |words: &[&str]| -> Vec<String> {
        let upto = check_word(words).map_or(3, |ix| ix + 1).min(words.len());
        words[..upto].iter().map(|word| (*word).to_owned()).collect()
    };
    !wanted.is_empty() && wanted.iter().all(|words| later.iter().any(|other| job(words) == job(other)))
}
