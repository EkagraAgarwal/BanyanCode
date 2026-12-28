//! Finds which file, line and column a piece of output points to.

/// Extensions that make `name.ext:12` a file and not a host or a time.
const CODE: &[&str] = &[
    "astro", "bash", "c", "cc", "clj", "cpp", "cs", "css", "cts", "cxx", "dart", "ex", "exs", "fs", "go", "gradle",
    "h", "hh", "hpp", "hs", "html", "java", "js", "json", "jsx", "kt", "kts", "less", "lua", "m", "md", "mjs", "cjs",
    "ml", "mm", "mts", "nim", "php", "pl", "prisma", "proto", "ps1", "py", "pyi", "pyx", "r", "rb", "rs", "s", "scala",
    "scss", "sh", "sql", "svelte", "swift", "toml", "ts", "tsx", "vue", "xml", "yaml", "yml", "zig",
];

const LIBRARY_FOLDERS: &[&str] = &[
    "node_modules",
    "site-packages",
    "dist-packages",
    ".cargo",
    ".rustup",
    ".pnpm",
    ".yarn",
    ".nvm",
    ".m2",
    ".gradle",
    ".gem",
    ".bun",
    "bower_components",
];

/// Parts of a path that only installed software has.
const LIBRARY_PARTS: &[&str] = &[
    "/rustc/",
    "/library/std/src/",
    "/library/core/src/",
    "/library/alloc/src/",
    "/library/test/src/",
    "/usr/lib/",
    "/usr/include/",
    "/usr/local/go/src/",
    "/go/pkg/mod/",
    "/opt/homebrew/",
    "/program files",
    "/lib/python3",
    "/python3",
    "/appdata/local/programs/python",
    "/node:internal/",
    "/internal/process/",
    "/internal/modules/",
    "/windows kits/",
    "/xcode.app/",
];

const LIBRARY_PACKAGES: &[&str] = &[
    "java.",
    "javax.",
    "jdk.",
    "sun.",
    "com.sun.",
    "org.junit.",
    "org.springframework.",
    "org.apache.",
    "org.gradle.",
    "org.hibernate.",
    "kotlin.",
    "kotlinx.",
    "scala.",
    "akka.",
    "io.netty.",
    "junit.",
    "System.",
    "Microsoft.",
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// As the tool wrote it, without its address part.
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

impl Place {
    fn new(path: &str, line: Option<u32>, column: Option<u32>) -> Self {
        Self { path: tidy(path), line, column }
    }

    /// `src/a.ts:12:5`, with whichever numbers are known.
    pub fn label(&self) -> String {
        let number = |number: Option<u32>| number.map(|number| format!(":{number}")).unwrap_or_default();
        format!("{}{}{}", self.path, number(self.line), number(self.column.filter(|_| self.line.is_some())))
    }
}

/// Drops `file://`, a dev server's address and a cache mark from a path.
fn tidy(path: &str) -> String {
    let mut path = path.trim().trim_matches(['"', '\'', '`']);
    for scheme in ["async ", "file://", "webpack-internal:///", "webpack://", "turbopack:///", "rsc://React/Server/"] {
        path = path.strip_prefix(scheme).unwrap_or(path);
    }
    if let Some(rest) = path.strip_prefix("http://").or_else(|| path.strip_prefix("https://")) {
        path = rest.split_once('/').map_or(rest, |(_, path)| path);
    }
    let bytes = path.as_bytes();
    // `file:///C:/x` leaves a slash before the drive letter.
    if bytes.len() > 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        path = &path[1..];
    }
    let path = path.strip_prefix("(app-pages-browser)/").unwrap_or(path);
    let path = path.split_once('?').map_or(path, |(path, _)| path);
    path.strip_prefix("./").or_else(|| path.strip_prefix(".\\")).unwrap_or(path).to_owned()
}

fn number(text: &str) -> Option<u32> {
    (!text.is_empty() && text.len() < 8 && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok())?
}

fn extension(path: &str) -> Option<&str> {
    let name = path.rsplit(['/', '\\']).next()?;
    let (stem, extension) = name.rsplit_once('.')?;
    let known = !stem.is_empty() || !extension.is_empty();
    (known && extension.len() <= 8 && extension.starts_with(|c: char| c.is_ascii_alphabetic())).then_some(extension)
}

pub fn is_code(path: &str) -> bool {
    extension(path).is_some_and(|found| CODE.contains(&found.to_ascii_lowercase().as_str()))
}

fn is_path(path: &str) -> bool {
    let path = path.trim();
    !path.is_empty()
        && path.len() < 1024
        && !path.contains(['\n', '<', '>', '|', '*'])
        && (extension(path).is_some() || path.contains(['/', '\\']) || path.starts_with("node:"))
        && path.chars().any(char::is_alphabetic)
}

/// A text that is nothing but a place: `a.ts:12:5`, `a.ts:12`, `a.ts(12,5)`, `a.cs:line 12`.
pub fn whole(text: &str) -> Option<Place> {
    let text = text.trim().trim_end_matches([':', ',', ';', '.']);
    if let Some((path, numbers)) = text.strip_suffix(')').and_then(|text| text.rsplit_once('(')) {
        let (line, column) = match numbers.split_once(',') {
            Some((line, column)) => (number(line.trim())?, Some(number(column.trim())?)),
            None => (number(numbers.trim())?, None),
        };
        return is_path(path).then(|| Place::new(path, Some(line), column));
    }
    if let Some((path, line)) = text.rsplit_once(":line ") {
        let line = number(line.trim())?;
        return is_path(path).then(|| Place::new(path, Some(line), None));
    }
    let (rest, last) = text.rsplit_once(':')?;
    let last = number(last)?;
    if let Some((path, line)) = rest.rsplit_once(':')
        && let Some(line) = number(line)
    {
        return is_path(path).then(|| Place::new(path, Some(line), Some(last)));
    }
    is_path(rest).then(|| Place::new(rest, Some(last), None))
}

/// The first place named anywhere in a line of ordinary text. Only code files count here.
pub fn within(line: &str) -> Option<Place> {
    line.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '[' | ']' | '{' | '}' | '='))
        .filter(|word| word.len() > 3 && word.contains([':', '(']))
        .filter_map(|word| {
            let word = word.trim_start_matches('(');
            whole(word).or_else(|| whole(word.trim_end_matches([')', ':', ',']))).or_else(|| {
                // `main.rb:12:in` and `a.py:3:E501` go on after the number.
                word.rsplit_once(':').and_then(|(place, _)| whole(place))
            })
        })
        .find(|place| is_code(&place.path))
}

/// Whether a frame belongs to installed software and not to the project.
pub fn is_library(path: &str, function: Option<&str>) -> bool {
    let path = format!("/{}", path.replace('\\', "/").to_lowercase().trim_start_matches('/'));
    path.starts_with("/node:")
        || path.starts_with("/bun:")
        || path.starts_with("/deno:")
        || path.starts_with("/ext:")
        || path.contains('<')
        || path.ends_with("/native")
        || path.split('/').any(|folder| LIBRARY_FOLDERS.contains(&folder))
        || LIBRARY_PARTS.iter().any(|part| path.contains(part))
        || function.is_some_and(|name| LIBRARY_PACKAGES.iter().any(|package| name.starts_with(package)))
}

fn parts(path: &str) -> Vec<String> {
    path.replace('\\', "/").split('/').filter(|part| !part.is_empty() && *part != ".").map(str::to_lowercase).collect()
}

/// What to look for in the project: the file's own name.
pub fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The path from the project folder, when it lies inside it.
pub fn inside(path: &str, folder: &str) -> Option<String> {
    let (own, folder) = (parts(path), parts(folder));
    if folder.is_empty() || own.len() <= folder.len() || own[..folder.len()] != folder[..] {
        return None;
    }
    let kept: Vec<&str> = path.split(['/', '\\']).filter(|part| !part.is_empty() && *part != ".").collect();
    Some(kept[folder.len()..].join("/"))
}

/// Which project file a path means: the one that shares the longest end with it.
/// Two files that fit equally well are no answer.
pub fn matching<'a>(path: &str, files: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let own = parts(path);
    let mut best: Option<(&str, usize, usize)> = None;
    let mut tied = false;
    for file in files {
        let other = parts(file);
        let same = own.iter().rev().zip(other.iter().rev()).take_while(|(a, b)| a == b).count();
        if same == 0 {
            continue;
        }
        let extra = other.len() - same;
        match best {
            Some((_, most, least)) if (most, usize::MAX - least) > (same, usize::MAX - extra) => {}
            Some((_, most, least)) if (most, least) == (same, extra) => tied = true,
            _ => {
                best = Some((file, same, extra));
                tied = false;
            }
        }
    }
    let (file, _, extra) = best?;
    // `mod.rs` alone fits many folders, so one that names more folders than the path did must be the only one.
    (!tied || extra == 0).then_some(file)
}
