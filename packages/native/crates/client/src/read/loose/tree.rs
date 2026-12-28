//! The files of a repository, and which of them something outside the code opens.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::lex::{Lang, is_word};
use crate::git::Git;

/// Generated and vendored files are larger than this, written ones are not.
const FILE_LIMIT: u64 = 400_000;
const TOTAL_LIMIT: usize = 24_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Code(Lang),
    /// Settings, markup and scripts: a name in them counts as a use.
    Loose,
    Doc,
}

pub fn class(path: &str) -> Option<Class> {
    if let Some(lang) = Lang::of(path) {
        return Some(Class::Code(lang));
    }
    let name = path.rsplit('/').next()?.to_lowercase();
    if name.starts_with(".env") || ["dockerfile", "makefile", "justfile", "procfile"].contains(&name.as_str()) {
        return Some(Class::Loose);
    }
    if ["package-lock.json", "pnpm-lock.yaml", "npm-shrinkwrap.json"].contains(&name.as_str()) {
        return None;
    }
    Some(match name.rsplit_once('.')?.1 {
        "md" | "mdx" | "rst" | "txt" | "adoc" => Class::Doc,
        "vue" | "svelte" | "astro" | "html" | "htm" | "json" | "jsonc" | "json5" | "toml" | "yaml" | "yml" | "sh"
        | "bash" | "ps1" | "prisma" | "graphql" | "sql" | "ejs" | "hbs" | "njk" | "cfg" | "ini" | "xml" | "go"
        | "rb" | "php" | "java" | "kt" | "swift" | "cs" | "pyi" => Class::Loose,
        _ => return None,
    })
}

#[derive(Clone, Debug)]
pub struct File {
    pub path: String,
    pub text: String,
    pub class: Class,
}

#[derive(Clone, Debug, Default)]
pub struct Tree {
    pub files: Vec<File>,
    /// Every path, read or not.
    pub paths: BTreeSet<String>,
    pub root: Option<PathBuf>,
    /// Files that could hold a use but were not read.
    pub unread: BTreeSet<String>,
}

impl Tree {
    pub fn read(git: &Git) -> Result<Tree, String> {
        let paths: BTreeSet<String> = git.files()?.into_iter().collect();
        let mut tree = Tree { root: Some(git.root.clone()), ..Tree::default() };
        let mut total = 0;
        for path in &paths {
            let Some(class) = class(path) else { continue };
            if vendored(path) {
                continue;
            }
            let full = git.root.join(path);
            let size = std::fs::metadata(&full).map_or(0, |meta| meta.len());
            if size > FILE_LIMIT || total > TOTAL_LIMIT {
                tree.unread.insert(path.clone());
                continue;
            }
            let Ok(text) = git.file(None, path) else { continue };
            total += text.len();
            tree.files.push(File { path: path.clone(), text, class });
        }
        tree.paths = paths;
        Ok(tree)
    }

    /// A tree made of texts, for repositories that are not on disk.
    pub fn of(files: &[(&str, &str)]) -> Tree {
        let mut tree = Tree::default();
        for (path, text) in files {
            tree.paths.insert((*path).to_owned());
            if let Some(class) = class(path) {
                tree.files.push(File { path: (*path).to_owned(), text: (*text).to_owned(), class });
            }
        }
        tree.files.sort_by(|a, b| a.path.cmp(&b.path));
        tree
    }

    pub fn find(&self, path: &str) -> Option<usize> {
        self.files.binary_search_by(|file| file.path.as_str().cmp(path)).ok()
    }

    /// The first path that is `base`, `base.…` or `base/index.…`, as bundlers and runtimes look it up.
    pub fn target(&self, base: &str) -> Option<String> {
        let stem = script_stem(base);
        for ext in ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "d.ts", "vue", "svelte", "json"] {
            for path in [format!("{base}.{ext}"), format!("{stem}.{ext}"), join(base, &format!("index.{ext}"))] {
                if self.paths.contains(&path) {
                    return Some(path);
                }
            }
        }
        if self.paths.contains(base) {
            return Some(base.to_owned());
        }
        for start in [format!("{base}."), format!("{stem}."), join(base, "index."), join(base, "package.json")] {
            if let Some(path) = self.paths.range(start.clone()..).next().filter(|path| path.starts_with(&start)) {
                return Some(path.clone());
            }
        }
        // Ignored files are not in the list, but an import of one works on this computer.
        let root = self.root.as_ref()?;
        ["", ".ts", ".js", ".tsx", ".d.ts", "/index.ts", "/index.js"]
            .into_iter()
            .map(|end| format!("{base}{end}"))
            .chain([".ts", ".d.ts"].map(|end| format!("{stem}{end}")))
            .find(|path| root.join(path).is_file())
    }
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") }
}

pub fn dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

pub fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The path without the ending of a script, if it has one.
pub fn script_stem(path: &str) -> &str {
    [".d.ts", ".tsx", ".mts", ".cts", ".ts", ".jsx", ".mjs", ".cjs", ".js"]
        .into_iter()
        .find_map(|end| path.strip_suffix(end))
        .unwrap_or(path)
}

/// The name up to its first dot.
pub fn stem(path: &str) -> &str {
    name(path).split('.').next().unwrap_or_default()
}

/// `./` and `../` in an import, seen from a folder. Nothing when it leaves the repository.
pub fn resolve(from: &str, spec: &str) -> Option<String> {
    let mut parts: Vec<&str> = from.split('/').filter(|part| !part.is_empty()).collect();
    for part in spec.split(['?', '#']).next()?.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn vendored(path: &str) -> bool {
    path.contains(".min.")
        || dir(path).split('/').any(|part| ["node_modules", "vendor", "third_party", "dist", ".yarn"].contains(&part))
}

pub fn test(path: &str) -> bool {
    let file = name(path);
    file.contains(".test.")
        || file.contains(".spec.")
        || file.contains("_test.")
        || file.starts_with("test_")
        || ["conftest.py", "tests.rs", "test.rs", "tests.py"].contains(&file)
        || dir(path).split('/').any(|part| {
            ["test", "tests", "__tests__", "__mocks__", "spec", "e2e", "fixtures", "mocks", "testdata", "benches"]
                .contains(&part)
        })
}

/// Files a tool, a framework or a person starts by themselves, so no import is expected.
pub fn entry(path: &str, tree: &Tree) -> bool {
    let file = name(path);
    let stem = stem(path);
    let folders: Vec<&str> = dir(path).split('/').collect();
    let inside = |names: &[&str]| folders.iter().any(|part| names.contains(part));
    if test(path) || file.starts_with('.') || file.starts_with('+') || file.starts_with('_') {
        return true;
    }
    if inside(&["bin", "scripts", "script", "examples", "example", "migrations", "seeds", "public", "static", "docs"])
        || folders.iter().any(|part| part.starts_with('.'))
    {
        return true;
    }
    match Lang::of(path) {
        Some(Lang::Rust) => ["main", "lib", "build", "mod"].contains(&stem) || inside(&["fuzz", "xtask"]),
        Some(Lang::Python) => {
            [
                "main", "app", "manage", "setup", "wsgi", "asgi", "settings", "urls", "admin", "apps", "models",
                "tasks", "signals", "noxfile", "tasks", "fabfile", "cli", "run", "server", "config",
            ]
            .contains(&stem)
                || inside(&["commands", "management", "plugins", "dags", "alembic", "versions", "templatetags"])
        }
        Some(Lang::Script) => {
            let conventional = [
                "index",
                "main",
                "server",
                "app",
                "cli",
                "worker",
                "sw",
                "service-worker",
                "middleware",
                "instrumentation",
                "proxy",
                "setup",
                "preload",
                "client",
                "entry",
                "root",
                "background",
                "content",
                "popup",
                "gulpfile",
                "gruntfile",
                "Gruntfile",
                "jakefile",
                "vite-env",
                "env",
                "global",
                "globals",
            ];
            let routed = [
                "page",
                "layout",
                "route",
                "loading",
                "error",
                "not-found",
                "template",
                "default",
                "global-error",
                "sitemap",
                "robots",
                "manifest",
                "opengraph-image",
                "icon",
                "head",
            ];
            conventional.contains(&stem) && !(stem == "client" && folders.len() > 2)
                || file.split('.').skip(1).any(|part| {
                    ["config", "d", "stories", "story", "worker", "setup", "server", "client", "rc"].contains(&part)
                })
                || stem.ends_with("rc")
                || stem.starts_with("entry-")
                || inside(&["app"]) && routed.contains(&stem)
                || inside(&["pages", "routes", "functions", "netlify", "stories", "commands", "workers", "patches"])
                || folders[0] == "api"
                || tree.paths.contains(&join(dir(path), "package.json"))
        }
        None => true,
    }
}

/// Whether a text names a file by its path, whole or in part, seen from the file `from`.
pub fn mentions(text: &str, from: &str, path: &str) -> bool {
    let stem = stem(path);
    let bare = path.strip_suffix(name(path).split_once('.').map_or("", |(_, end)| end)).unwrap_or(path);
    let bare = bare.strip_suffix('.').unwrap_or(bare);
    let bytes = text.as_bytes();
    let part = |byte: u8| is_word(byte) || matches!(byte, b'.' | b'/' | b'-' | b'@' | b'~' | b'#');
    text.match_indices(stem).any(|(at, _)| {
        let end = at + stem.len();
        let glued = |byte: Option<&u8>| byte.is_some_and(|&byte| is_word(byte) || byte == b'-');
        if glued(at.checked_sub(1).and_then(|at| bytes.get(at))) || glued(bytes.get(end)) {
            return false;
        }
        let start = bytes[..at].iter().rposition(|&byte| !part(byte)).map_or(0, |at| at + 1);
        let Some(lead) = text.get(start..at) else { return false };
        let ending = bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_alphabetic);
        let whole = format!("{lead}{stem}");
        if lead.starts_with('.') {
            return [dir(from), ""]
                .into_iter()
                .any(|dir| resolve(dir, &whole).is_some_and(|found| found == bare || built(&found, bare)));
        }
        let alias = lead.starts_with(['@', '~', '#', '$']);
        let tail = if alias { whole.split_once('/').map_or("", |(_, tail)| tail) } else { whole.as_str() };
        let tail = tail.trim_start_matches('/');
        if tail.is_empty() || !(ending || alias || lead.contains('/')) {
            return false;
        }
        bare == tail || bare.ends_with(&format!("/{tail}")) || built(tail, bare)
    })
}

/// Whether `dist/cli` is what `src/cli` turns into.
fn built(output: &str, source: &str) -> bool {
    let Some((folder, rest)) = output.split_once('/') else { return false };
    ["dist", "build", "lib", "out", "output"].contains(&folder)
        && (source.ends_with(&format!("src/{rest}")) || source == rest)
}
