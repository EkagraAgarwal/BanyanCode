//! The likely command for a set of test files, worked out from what the repository uses.

use std::collections::BTreeMap;

use super::imports::{Layout, folder};
use super::scan::Lang;
use crate::git::Git;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub text: String,
    /// What the guess rests on.
    pub why: String,
}

/// A test file on disk, and the names of the cases in it.
pub struct Wanted<'a> {
    pub path: &'a str,
    pub text: &'a str,
    pub inline: bool,
    pub cases: Vec<&'a str>,
}

fn quote(part: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-@+:=".contains(c);
    if part.chars().all(plain) { part.to_owned() } else { format!("\"{part}\"") }
}

fn within<'a>(dir: &str, path: &'a str) -> &'a str {
    if dir.is_empty() { path } else { path.strip_prefix(dir).unwrap_or(path).trim_start_matches('/') }
}

fn from(dir: &str, command: String) -> String {
    if dir.is_empty() { command } else { format!("cd {} && {command}", quote(dir)) }
}

pub fn commands(git: &Git, layout: &Layout, wanted: &[Wanted]) -> Vec<Command> {
    let mut groups: BTreeMap<(u8, String), Vec<&Wanted>> = BTreeMap::new();
    for test in wanted {
        let Some(lang) = Lang::of(test.path) else { continue };
        let marker = ["package.json", "Cargo.toml", "pyproject.toml", "go.mod"][lang as usize];
        let home = layout.nearest(test.path, marker).unwrap_or_default();
        groups.entry((lang as u8, home)).or_default().push(test);
    }
    groups
        .iter()
        .flat_map(|((lang, home), tests)| match *lang {
            0 => script(git, layout, home, tests),
            1 => cargo(git, layout, home, tests),
            2 => python(git, layout, home, tests),
            _ => go(home, tests),
        })
        .collect()
}

fn script(git: &Git, layout: &Layout, home: &str, tests: &[&Wanted]) -> Vec<Command> {
    let at = |dir: &str, file: &str| if dir.is_empty() { file.to_owned() } else { format!("{dir}/{file}") };
    let test_script = |dir: &str| {
        let text = git.file(None, &at(dir, "package.json")).ok()?;
        let json: serde_json::Value = serde_json::from_str(&text).ok()?;
        json.get("scripts")?.get("test")?.as_str().map(str::to_owned)
    };
    let has = |file: &str| layout.files.contains(file) || layout.files.contains(&at(home, file));
    let runner = if has("bun.lock") || has("bun.lockb") {
        "bunx"
    } else if has("pnpm-lock.yaml") {
        "pnpm exec"
    } else if has("yarn.lock") {
        "yarn"
    } else {
        "npx"
    };
    let tool = |said: &str| {
        Some(match said {
            s if s.contains("vitest") => format!("{runner} vitest run"),
            s if s.contains("playwright") => format!("{runner} playwright test"),
            s if s.contains("jest") => format!("{runner} jest"),
            s if s.contains("mocha") => format!("{runner} mocha"),
            s if s.contains("bun test") || s.contains("bun:test") => "bun test".to_owned(),
            s if s.contains("node --test") || s.contains("node:test") => "node --test".to_owned(),
            _ => return None,
        })
    };
    // What a file imports beats the script: one package may use two runners.
    let mut groups: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    let script = test_script(home);
    for test in tests {
        let imported = ["bun:test", "vitest", "@playwright/test", "@jest/globals", "node:test"]
            .into_iter()
            .find(|name| test.text.contains(&format!("\"{name}\"")) || test.text.contains(&format!("'{name}'")));
        let found = imported
            .and_then(|name| Some((tool(name)?, format!("the tests import {name}"))))
            .or_else(|| Some((tool(script.as_deref()?)?, "the test script in package.json".to_owned())));
        let Some((command, why)) = found else { continue };
        // `bun test` reads a bare name as a filter, and a path only with `./` in front.
        groups.entry(command).or_insert((why, Vec::new())).1.push(quote(&format!("./{}", within(home, test.path))));
    }
    groups
        .into_iter()
        .map(|(command, (why, files))| Command { text: from(home, format!("{command} {}", files.join(" "))), why })
        .collect()
}

fn cargo(git: &Git, layout: &Layout, home: &str, tests: &[&Wanted]) -> Vec<Command> {
    let manifest = |dir: &str| {
        let path = if dir.is_empty() { "Cargo.toml".to_owned() } else { format!("{dir}/Cargo.toml") };
        git.file(None, &path).unwrap_or_default()
    };
    let text = manifest(home);
    let mut root = home.to_owned();
    let mut above = home.to_owned();
    while !above.is_empty() && !manifest(&root).contains("[workspace]") {
        above = folder(&above).to_owned();
        if manifest(&above).contains("[workspace]") {
            root.clone_from(&above);
        }
    }
    let name = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("name")?.trim().strip_prefix('=')?.trim().strip_prefix('"'));
    let name = name.and_then(|name| name.split('"').next()).unwrap_or_default();
    let package = if name.is_empty() || root == home { String::new() } else { format!(" -p {name}") };
    let why = "Cargo.toml".to_owned();
    let mut out = Vec::new();
    let mut whole: Vec<String> = Vec::new();
    for test in tests {
        let inside = within(home, test.path);
        if let Some(rest) = inside.strip_prefix("tests/") {
            let target = rest.split('/').next().unwrap_or(rest).trim_end_matches(".rs");
            let flag = format!("--test {}", quote(target));
            if !whole.contains(&flag) {
                whole.push(flag);
            }
            continue;
        }
        let module =
            inside.trim_start_matches("src/").trim_end_matches(".rs").trim_end_matches("/mod").replace('/', "::");
        let library = layout.files.contains(&format!("{home}/src/lib.rs").trim_start_matches('/').to_owned());
        let filter = if matches!(module.as_str(), "lib" | "main") { "tests::" } else { &module };
        let flag = if library { " --lib" } else { "" };
        out.push(Command { text: from(&root, format!("cargo test{package}{flag} {filter}")), why: why.clone() });
    }
    if !whole.is_empty() {
        out.insert(0, Command { text: from(&root, format!("cargo test{package} {}", whole.join(" "))), why });
    }
    out
}

fn python(git: &Git, layout: &Layout, home: &str, tests: &[&Wanted]) -> Vec<Command> {
    let at = |file: &str| if home.is_empty() { file.to_owned() } else { format!("{home}/{file}") };
    let settings = ["pyproject.toml", "setup.cfg", "tox.ini", "pytest.ini", "requirements.txt", "requirements-dev.txt"];
    let named = settings.into_iter().find(|file| git.file(None, &at(file)).is_ok_and(|text| text.contains("pytest")));
    let imported = tests.iter().any(|test| test.text.contains("import pytest") || test.text.contains("from pytest"));
    let files: Vec<String> = tests.iter().map(|test| quote(within(home, test.path))).collect();
    let start = if layout.files.contains(&at("uv.lock")) {
        "uv run "
    } else if layout.files.contains(&at("poetry.lock")) {
        "poetry run "
    } else {
        ""
    };
    let (tool, why) = match named {
        Some(file) => ("pytest", format!("{file} mentions pytest")),
        None if imported => ("pytest", "the tests import pytest".to_owned()),
        None if tests.iter().any(|test| test.text.contains("unittest")) => {
            ("python -m unittest", "the tests import unittest".to_owned())
        }
        None => ("pytest", "it can run any Python test".to_owned()),
    };
    vec![Command { text: from(home, format!("{start}{tool} {}", files.join(" "))), why }]
}

fn go(home: &str, tests: &[&Wanted]) -> Vec<Command> {
    let mut dirs: Vec<String> = Vec::new();
    let mut cases: Vec<&str> = Vec::new();
    for test in tests {
        let dir = folder(within(home, test.path));
        let dir = if dir.is_empty() { ".".to_owned() } else { quote(&format!("./{dir}")) };
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
        cases.extend(&test.cases);
    }
    cases.sort_unstable();
    cases.dedup();
    let only = if cases.is_empty() { String::new() } else { format!(" -run \"^({})$\"", cases.join("|")) };
    vec![Command { text: from(home, format!("go test {}{only}", dirs.join(" "))), why: "go.mod".to_owned() }]
}
