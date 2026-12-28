//! Which files of the repository a file imports, as far as paths alone can tell.

use std::collections::BTreeSet;

use super::scan::{Lang, mask, words};
use crate::git::Git;

/// The repository's files and the names its packages go by.
pub struct Layout {
    pub files: BTreeSet<String>,
    /// `name` in each `package.json`, with its folder.
    packages: Vec<(String, String)>,
    /// Each crate as code writes it, with its folder.
    crates: Vec<(String, String)>,
    /// `module` in each `go.mod`, with its folder.
    modules: Vec<(String, String)>,
}

pub fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

pub fn join(folder: &str, path: &str) -> String {
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// The first quoted value of a `key = "value"` or `"key": "value"` line.
fn value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let rest = line.trim().trim_start_matches('"').strip_prefix(key)?.trim_start_matches('"').trim_start();
        let rest = rest.strip_prefix(['=', ':'])?.trim_start().strip_prefix('"')?;
        Some(rest.split('"').next()?.to_owned())
    })
}

impl Layout {
    pub fn read(git: &Git) -> Result<Layout, String> {
        let files: BTreeSet<String> = git.files()?.into_iter().collect();
        let named = |file: &str| -> Vec<(String, String)> {
            let inside = format!("/{file}");
            files
                .iter()
                .filter(|path| *path == file || path.ends_with(&inside))
                .filter_map(|path| Some((git.file(None, path).ok()?, folder(path).to_owned())))
                .collect()
        };
        let packages =
            named("package.json").into_iter().filter_map(|(text, dir)| Some((value(&text, "name")?, dir))).collect();
        let crates = named("Cargo.toml")
            .into_iter()
            .filter(|(text, _)| text.contains("[package]"))
            .filter_map(|(text, dir)| Some((value(&text, "name")?.replace('-', "_"), dir)))
            .collect();
        let modules = named("go.mod")
            .into_iter()
            .filter_map(|(text, dir)| Some((text.lines().find_map(|l| l.strip_prefix("module "))?.trim().into(), dir)))
            .collect();
        Ok(Layout { files, packages, crates, modules })
    }

    fn known(&self, path: String) -> Option<String> {
        self.files.contains(&path).then_some(path)
    }

    /// The nearest folder at or above `path` that holds `file`.
    pub fn nearest(&self, path: &str, file: &str) -> Option<String> {
        let mut dir = folder(path);
        loop {
            if self.files.contains(&join(dir, file)) {
                return Some(dir.to_owned());
            }
            if dir.is_empty() {
                return None;
            }
            dir = folder(dir);
        }
    }

    fn script(&self, base: String) -> Option<String> {
        const ENDINGS: [&str; 8] = [".ts", ".tsx", ".js", ".jsx", ".mts", ".mjs", ".cts", ".cjs"];
        if Lang::of(&base).is_some() && self.files.contains(&base) {
            return Some(base);
        }
        // TypeScript is imported by the name of the file it becomes.
        let bare = [".js", ".jsx", ".mjs", ".cjs"].iter().find_map(|end| base.strip_suffix(end)).unwrap_or(&base);
        let plain = ENDINGS.iter().find_map(|end| self.known(format!("{bare}{end}")));
        plain.or_else(|| ENDINGS.iter().find_map(|end| self.known(join(&base, &format!("index{end}")))))
    }

    fn script_import(&self, from: &str, name: &str) -> Option<String> {
        if name.starts_with('.') {
            return self.script(join(folder(from), name));
        }
        if let Some(rest) = ["@/", "~/", "#/", "src/"].iter().find_map(|start| name.strip_prefix(start)) {
            let home = self.nearest(from, "package.json").unwrap_or_default();
            return self.script(join(&home, &format!("src/{rest}"))).or_else(|| self.script(join(&home, rest)));
        }
        let (dir, rest) = self.packages.iter().find_map(|(package, dir)| {
            let rest = name.strip_prefix(package.as_str())?;
            (rest.is_empty() || rest.starts_with('/')).then_some((dir, rest.trim_start_matches('/')))
        })?;
        let rest = if rest.is_empty() { "index" } else { rest };
        self.script(join(dir, &format!("src/{rest}"))).or_else(|| self.script(join(dir, rest)))
    }

    fn python_import(&self, from: &str, dots: usize, name: &str) -> Option<String> {
        let path = name.replace('.', "/");
        let tries = |base: &str| {
            let whole = join(base, &path);
            [format!("{whole}.py"), format!("{whole}/__init__.py")].into_iter().find_map(|path| self.known(path))
        };
        if dots > 0 {
            let up = "../".repeat(dots - 1);
            return tries(&join(folder(from), &up));
        }
        let mut dir = folder(from);
        loop {
            if let Some(found) = tries(dir).or_else(|| tries(&join(dir, "src"))) {
                return Some(found);
            }
            if dir.is_empty() {
                return None;
            }
            dir = folder(dir);
        }
    }

    fn rust_import(&self, from: &str, path: &[&str], inline: bool) -> Option<String> {
        let home = self.nearest(from, "Cargo.toml")?;
        let source = join(&home, "src");
        let (dir, rest): (String, &[&str]) = match path.first().copied()? {
            "crate" => (source, &path[1..]),
            "super" | "self" => {
                let ups = path.iter().take_while(|part| matches!(**part, "super" | "self")).count();
                let above = path.iter().filter(|part| **part == "super").count();
                let name = from.rsplit('/').next().unwrap_or_default();
                let mut here = from.strip_suffix(".rs").unwrap_or(from).to_owned();
                if matches!(name, "mod.rs" | "lib.rs" | "main.rs") {
                    here = folder(from).to_owned();
                }
                for _ in 0..above.saturating_sub(usize::from(inline)) {
                    here = folder(&here).to_owned();
                }
                (here, &path[ups..])
            }
            name => {
                let (_, dir) = self.crates.iter().find(|(known, _)| known == name)?;
                (join(dir, "src"), &path[1..])
            }
        };
        for len in (0..=rest.len()).rev() {
            let at = join(&dir, &rest[..len].join("/"));
            let tries = [format!("{at}.rs"), format!("{at}/mod.rs"), format!("{at}/lib.rs"), format!("{at}/main.rs")];
            if let Some(found) = tries.into_iter().find_map(|path| self.known(path)) {
                return Some(found);
            }
        }
        None
    }

    fn go_import(&self, name: &str) -> Vec<String> {
        let Some((dir, rest)) = self.modules.iter().find_map(|(module, dir)| {
            let rest = name.strip_prefix(module.as_str())?;
            (rest.is_empty() || rest.starts_with('/')).then_some((dir, rest.trim_start_matches('/')))
        }) else {
            return Vec::new();
        };
        let dir = join(dir, rest);
        let source = |path: &&String| folder(path) == dir && path.ends_with(".go") && !path.ends_with("_test.go");
        self.files.iter().filter(source).cloned().collect()
    }

    /// The repository's files that `text` imports. `inline` is set for a test module inside its own file.
    pub fn imports(&self, path: &str, lang: Lang, text: &str, inline: bool) -> BTreeSet<String> {
        let mut found = match lang {
            Lang::Js => {
                let code = mask(text, lang, false);
                words(&code)
                    .filter(|(_, word)| matches!(*word, "from" | "import" | "require"))
                    .filter_map(|(at, word)| {
                        let open = at + word.len() + code[at + word.len()..].find(|c: char| !" \n\t(".contains(c))?;
                        let quote = code[open..].chars().next().filter(|c| matches!(c, '"' | '\''))?;
                        let name = text.get(open + 1..)?.split(quote).next()?;
                        self.script_import(path, name)
                    })
                    .collect()
            }
            Lang::Python => self.python_imports(path, text),
            Lang::Rust => rust_paths(&mask(text, lang, false))
                .iter()
                .filter_map(|names| {
                    self.rust_import(path, &names.iter().map(String::as_str).collect::<Vec<_>>(), inline)
                })
                .collect(),
            Lang::Go => {
                let code = mask(text, lang, true);
                let head = code.split("\nfunc ").next().unwrap_or_default();
                head.split('"').skip(1).step_by(2).flat_map(|name| self.go_import(name)).collect()
            }
        };
        found.remove(path);
        found
    }

    fn python_imports(&self, path: &str, text: &str) -> BTreeSet<String> {
        let code = mask(text, Lang::Python, false);
        let mut found = BTreeSet::new();
        for (at, line) in code.lines().scan(0, |at, line| {
            let start = *at;
            *at += line.len() + 1;
            Some((start, line))
        }) {
            let line = line.trim();
            if let Some(names) = line.strip_prefix("import ") {
                let names = names.split(',').filter_map(|name| name.split_whitespace().next());
                found.extend(names.filter_map(|name| self.python_import(path, 0, name)));
                continue;
            }
            let Some((module, names)) = line.strip_prefix("from ").and_then(|rest| rest.split_once(" import ")) else {
                continue;
            };
            let module = module.trim();
            let dots = module.bytes().take_while(|b| *b == b'.').count();
            let module = &module[dots..];
            let mut names = names;
            if names.trim_start().starts_with('(') {
                let rest = code.get(at..).unwrap_or_default();
                names = rest.split_once('(').and_then(|(_, rest)| rest.split(')').next()).unwrap_or_default();
            }
            let parts = names.split([',', '(', ')']).filter_map(|name| name.split_whitespace().next());
            // `from package import module` names a file, `from module import name` does not.
            let inner = parts.filter_map(|name| {
                let whole = if module.is_empty() { name.to_owned() } else { format!("{module}.{name}") };
                self.python_import(path, dots, &whole)
            });
            found.extend(inner);
            if !module.is_empty() {
                found.extend(self.python_import(path, dots, module));
            }
        }
        found
    }
}

/// Every `a::b::c` in the code, with the braces of `use` spelled out.
fn rust_paths(code: &str) -> BTreeSet<Vec<String>> {
    let mut paths = BTreeSet::new();
    let mut rest = code;
    while let Some(at) = rest.find("::") {
        let start = rest[..at]
            .rfind(|c: char| !c.is_alphanumeric() && c != '_')
            .map_or(0, |i| i + rest[i..].chars().next().map_or(1, char::len_utf8));
        let end = path_tree(&rest[start..], &mut Vec::new(), &mut paths);
        rest = &rest[(start + end).max(at + 2)..];
    }
    paths
}

/// Reads one path, with its `{a, b::c}` parts. Returns how much it read.
fn path_tree(text: &str, before: &mut Vec<String>, out: &mut BTreeSet<Vec<String>>) -> usize {
    let depth = before.len();
    let mut at = 0;
    loop {
        let rest = &text[at..];
        if rest.starts_with('{') {
            at += 1;
            while at < text.len() && !text[at..].starts_with('}') {
                let step = text[at..].find(|c: char| !c.is_whitespace() && c != ',').unwrap_or(text.len() - at);
                at += step;
                if text[at..].starts_with('}') {
                    break;
                }
                let read = path_tree(&text[at..], before, out);
                at += read;
                let skip = text[at..].find([',', '}']).unwrap_or(text.len() - at);
                at += skip;
            }
            at = (at + 1).min(text.len());
            break;
        }
        let len = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
        if len == 0 {
            if before.len() > 0 {
                out.insert(before.clone());
            }
            break;
        }
        before.push(rest[..len].to_owned());
        at += len;
        if !text[at..].starts_with("::") {
            out.insert(before.clone());
            break;
        }
        at += 2;
    }
    before.truncate(depth);
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spells_out_rust_use_trees() {
        let paths = rust_paths("use a::{b, c::{D, self}, e::*};\nlet x = krate::f::<u8>();");
        let joined: Vec<String> = paths.iter().map(|path| path.join("::")).collect();
        assert_eq!(joined, ["a::b", "a::c::D", "a::c::self", "a::e", "krate::f"]);
    }

    #[test]
    fn joins_like_a_file_system() {
        assert_eq!(join("a/b", "../c/./d"), "a/c/d");
        assert_eq!(join("", "./x"), "x");
    }
}
