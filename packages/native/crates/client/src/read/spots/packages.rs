//! Which outside packages a list names, read from the whole file or from the lines a diff shows.

use super::lex::Kind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    /// As the file has it. Empty when it names none.
    pub version: String,
    /// The one-based line it stands on.
    pub line: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum List {
    Npm,
    Cargo,
    Requirements,
    Project,
    Go,
}

fn list(path: &str) -> Option<List> {
    let name = path.rsplit('/').next().unwrap_or(path);
    Some(match name {
        "package.json" => List::Npm,
        "Cargo.toml" => List::Cargo,
        "pyproject.toml" => List::Project,
        "go.mod" => List::Go,
        _ if name.starts_with("requirements") && name.ends_with(".txt") => List::Requirements,
        _ => return None,
    })
}

pub fn is_list(path: &str) -> bool {
    list(path).is_some()
}

/// Written by a package manager, so nobody reads or types it.
pub fn is_lock(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with(".lock")
        || name.ends_with(".lockb")
        || ["package-lock.json", "npm-shrinkwrap.json", "pnpm-lock.yaml", "go.sum"].contains(&name)
}

/// The packages in the lines given. `whole` says that they are the file from its first line on;
/// otherwise a line counts when it looks like an entry, as its section may be out of sight.
pub fn read<'a>(path: &str, lines: impl Iterator<Item = (u32, &'a str)>, whole: bool) -> Vec<Package> {
    let Some(list) = list(path) else { return Vec::new() };
    let mut section = if whole { String::new() } else { "?".to_owned() };
    let mut out = Vec::new();
    for (line, text) in lines {
        let text = text.trim();
        let found = match list {
            List::Npm => npm(text, &mut section),
            List::Cargo => cargo(text, &mut section),
            List::Requirements => requirement(text),
            List::Project => project(text, &mut section),
            List::Go => go(text, &mut section),
        };
        out.extend(found.into_iter().map(|(name, version)| Package { name, version, line }));
    }
    out
}

fn quoted(text: &str) -> Option<(&str, &str)> {
    let mark = text.chars().next().filter(|mark| matches!(mark, '"' | '\''))?;
    text[1..].split_once(mark)
}

fn npm(text: &str, section: &mut String) -> Vec<(String, String)> {
    if text.starts_with('}') {
        section.clear();
        return Vec::new();
    }
    let Some((name, rest)) = quoted(text) else { return Vec::new() };
    let rest = rest.trim_start().trim_start_matches(':').trim_start();
    if let Some(inside) = rest.strip_prefix('{') {
        *section = if inside.contains('}') { String::new() } else { name.to_owned() };
        return Vec::new();
    }
    let Some((version, _)) = quoted(rest) else { return Vec::new() };
    let local = ["workspace:", "file:", "link:", "portal:"].iter().any(|start| version.starts_with(start));
    let listed = section.to_lowercase().ends_with("dependencies");
    // Out of sight of its section, only a value shaped like a version tells an entry from a script.
    let shaped = version.starts_with(['^', '~', '*', '>', '<', '=']) || version == "latest" || is_version(version);
    let guessed = section == "?" && shaped && !["version", "node", "bun", "npm"].contains(&name);
    if local || !(listed || guessed) {
        return Vec::new();
    }
    vec![(name.to_owned(), version.to_owned())]
}

fn is_version(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_digit())
        && text.contains('.')
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-+".contains(&byte))
}

fn cargo(text: &str, section: &mut String) -> Vec<(String, String)> {
    if let Some(header) = text.strip_prefix('[').and_then(|text| text.split(']').next()) {
        *section = header.trim_matches('[').to_owned();
        return Vec::new();
    }
    let Some((name, value)) = text.split_once('=') else { return Vec::new() };
    let (name, value) = (name.trim(), value.trim());
    if let Some((table, package)) = section.rsplit_once('.')
        && table.ends_with("dependencies")
    {
        let version = quoted(value).map_or("", |(version, _)| version);
        return if name == "version" { vec![(package.to_owned(), version.to_owned())] } else { Vec::new() };
    }
    let shaped = quoted(value).is_some_and(|(value, _)| {
        value == "*"
            || value.starts_with(['^', '~', '='])
            || value.chars().all(|letter| letter.is_ascii_digit() || letter == '.')
    }) || value.contains("version =")
        || value.contains("git =");
    let guessed = section == "?" && shaped && !["version", "edition", "rust-version"].contains(&name);
    if !(section.ends_with("dependencies") || guessed) || name.contains(".workspace") {
        return Vec::new();
    }
    if let Some((version, _)) = quoted(value) {
        return vec![(name.to_owned(), version.to_owned())];
    }
    if value.contains("workspace = true") || (value.contains("path =") && !value.contains("version =")) {
        return Vec::new();
    }
    let field = |key: &str| {
        value.split_once(&format!("{key} =")).and_then(|(_, rest)| quoted(rest.trim_start())).map(|(value, _)| value)
    };
    let version = match (field("version"), field("git")) {
        (Some(version), _) => version.to_owned(),
        (None, Some(address)) => address.to_owned(),
        (None, None) => String::new(),
    };
    vec![(name.to_owned(), version)]
}

/// `name[extra]>=1.0; python_version < "3.9"`
fn requirement(text: &str) -> Vec<(String, String)> {
    let text = text.split(" #").next().unwrap_or(text).trim();
    if text.is_empty() || text.starts_with(['#', '-', '.', '/']) {
        return Vec::new();
    }
    let text = text.split(';').next().unwrap_or(text).trim();
    let end = text.find(|letter: char| !(letter.is_alphanumeric() || "._-".contains(letter))).unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    let rest = match rest.trim_start().strip_prefix('[').and_then(|rest| rest.split_once(']')) {
        Some((_, rest)) => rest,
        None => rest,
    };
    let version = rest.trim().trim_start_matches('@').trim();
    if name.is_empty() || version.starts_with("file:") {
        return Vec::new();
    }
    vec![(name.to_owned(), version.trim_start_matches("==").to_owned())]
}

fn project(text: &str, section: &mut String) -> Vec<(String, String)> {
    // Inside a list, `section` ends with a colon.
    if section.ends_with(':') || section == "?" {
        let closed = text.starts_with(']');
        let found = quoted(text).map(|(entry, _)| requirement(entry)).unwrap_or_default();
        if closed {
            section.pop();
        }
        if closed || section != "?" {
            return found;
        }
        if found.iter().any(|(_, version)| version.starts_with(['=', '>', '<', '~', '!'])) {
            return found;
        }
    }
    if let Some(header) = text.strip_prefix('[').and_then(|text| text.split(']').next()) {
        *section = header.trim_matches('[').to_owned();
        return Vec::new();
    }
    let Some((name, value)) = text.split_once('=') else { return Vec::new() };
    let (name, value) = (name.trim(), value.trim());
    if section.starts_with("tool.poetry") && section.ends_with("dependencies") {
        let version = quoted(value).map_or("", |(version, _)| version);
        return if name == "python" || value.contains("path =") {
            Vec::new()
        } else {
            vec![(name.to_owned(), version.to_owned())]
        };
    }
    let listed = (section == "project" && name == "dependencies")
        || section == "project.optional-dependencies"
        || section == "dependency-groups";
    let Some(inside) = value.strip_prefix('[').filter(|_| listed) else { return Vec::new() };
    if !inside.contains(']') {
        section.push(':');
    }
    let mut out = Vec::new();
    let mut rest = inside.trim_start();
    while let Some((entry, after)) = quoted(rest) {
        out.extend(requirement(entry));
        rest = after.trim_start_matches([',', ' ']);
    }
    out
}

fn go(text: &str, section: &mut String) -> Vec<(String, String)> {
    if text.starts_with(')') {
        section.clear();
        return Vec::new();
    }
    if let Some(name) = text.strip_suffix('(') {
        *section = name.trim().to_owned();
        return Vec::new();
    }
    let entry = text.strip_prefix("require ").or((section == "require" || section == "?").then_some(text));
    let Some((name, version)) = entry.and_then(|entry| entry.trim().split_once(' ')) else { return Vec::new() };
    if version.contains("// indirect") || !version.starts_with('v') || !name.contains('.') {
        return Vec::new();
    }
    vec![(name.to_owned(), version.split(' ').next().unwrap_or(version).to_owned())]
}

/// Why a version does not pin anything down, or nothing when it does.
pub fn loose(path: &str, version: &str) -> Option<&'static str> {
    let address = version.contains("://") || version.starts_with("git") || version.starts_with("github:");
    if address {
        return Some("straight from an address");
    }
    if version.is_empty() || ["*", "latest", "x", "next"].contains(&version) {
        return Some("any version");
    }
    let open_ended = version.starts_with('>') && !version.contains('<');
    if open_ended || (Kind::of(path) == Kind::Json && version.contains("||")) {
        return Some("a range without an upper end");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(path: &str, text: &str) -> Vec<(String, String)> {
        read(path, text.lines().enumerate().map(|(ix, line)| (ix as u32 + 1, line)), true)
            .into_iter()
            .map(|package| (package.name, package.version))
            .collect()
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
    }

    #[test]
    fn reads_each_kind_of_list() {
        let npm = "{\n \"name\": \"a\",\n \"version\": \"1.0.0\",\n \"scripts\": {\n \"dev\": \"x\"\n },\n \"devDependencies\": {\n \"b\": \"^1.0\",\n \"mine\": \"workspace:*\",\n \"c\": \"*\"\n }\n}";
        assert_eq!(names("web/package.json", npm), pairs(&[("b", "^1.0"), ("c", "*")]));
        let cargo = "[package]\nversion = \"1\"\n[dependencies]\na = \"1\"\nb = { version = \"2\", features = [\"x\"] }\nc = { path = \"../c\" }\nd.workspace = true\ne = { git = \"https://g.it/e\" }\n[dev-dependencies.f]\nversion = \"3\"\n[features]\ng = [\"a\"]";
        assert_eq!(names("Cargo.toml", cargo), pairs(&[("a", "1"), ("b", "2"), ("e", "https://g.it/e"), ("f", "3")]));
        let pip = "# list\n-r base.txt\nflask==3.0\nrequests[socks]>=2 # why\nrich\n";
        assert_eq!(names("requirements-dev.txt", pip), pairs(&[("flask", "3.0"), ("requests", ">=2"), ("rich", "")]));
        let project = "[project]\nname = \"a\"\ndependencies = [\n  \"httpx>=0.27\",\n  \"rich\",\n]\nrequires-python = \">=3.11\"\n[project.optional-dependencies]\ndev = [\"ruff==0.5\"]\n[tool.ruff]\nselect = [\"E\"]\n[tool.poetry.dependencies]\npython = \"^3\"\nclick = \"^8\"";
        assert_eq!(
            names("pyproject.toml", project),
            pairs(&[("httpx", ">=0.27"), ("rich", ""), ("ruff", "0.5"), ("click", "^8")])
        );
        let go =
            "module a.b/c\ngo 1.22\nrequire x.y/z v1.0.0\nrequire (\n\tq.r/s v2.1.0\n\tt.u/v v0.1.0 // indirect\n)";
        assert_eq!(names("go.mod", go), pairs(&[("x.y/z", "v1.0.0"), ("q.r/s", "v2.1.0")]));
    }

    #[test]
    fn a_piece_counts_only_what_looks_like_an_entry() {
        let piece = [(9, "\"dev\": \"bun src\","), (10, "\"b\": \"^1.0\","), (11, "\"version\": \"2.0.0\"")];
        let found = read("package.json", piece.into_iter(), false);
        assert_eq!(found.iter().map(|package| (package.name.as_str(), package.line)).collect::<Vec<_>>(), [("b", 10)]);
    }

    #[test]
    fn loose_versions() {
        assert!(loose("package.json", "*").is_some());
        assert!(loose("package.json", "latest").is_some());
        assert!(loose("requirements.txt", ">=2").is_some());
        assert!(loose("requirements.txt", ">=2,<3").is_none());
        assert!(loose("package.json", "^11.0.0").is_none());
        assert!(loose("Cargo.toml", "1").is_none());
    }
}
