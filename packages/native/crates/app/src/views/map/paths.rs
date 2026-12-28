//! Paths as the server, the tools and Windows write them, made comparable. Always with forward slashes.

fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || path.as_bytes().get(1) == Some(&b':')
}

fn clean(path: &str) -> String {
    let path = path.replace('\\', "/");
    let start = if path.starts_with("//") {
        "//"
    } else if path.starts_with('/') {
        "/"
    } else {
        ""
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/').filter(|part| !part.is_empty() && *part != ".") {
        if part == ".." && parts.last().is_some_and(|last| *last != "..") {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    format!("{start}{}", parts.join("/"))
}

/// The whole path of a file named from `folder`.
pub fn resolve(path: &str, folder: &str) -> String {
    if is_absolute(&path.replace('\\', "/")) || folder.is_empty() {
        return clean(path);
    }
    clean(&format!("{folder}/{path}"))
}

/// The rest of a path that lies in `folder`. Windows does not care about case, so there the folder's does not count.
pub fn within(path: &str, folder: &str) -> Option<String> {
    let (path, folder) = (clean(path), clean(folder));
    if folder.is_empty() || !is_absolute(&path) {
        return (!is_absolute(&path)).then_some(path);
    }
    let folder = folder.trim_end_matches('/');
    let (start, rest) = path.split_at_checked(folder.len())?;
    let same = start == folder || (folder.contains(':') && start.eq_ignore_ascii_case(folder));
    let rest = rest.strip_prefix('/').filter(|rest| same && !rest.is_empty())?;
    Some(rest.to_owned())
}

/// Whether `path` is `folder` or lies in it.
pub fn holds(folder: &str, path: &str) -> bool {
    clean(folder) == clean(path) || within(path, folder).is_some()
}

/// The project folder that files are in: `directory` or the closest folder above it that holds them all.
/// A worktree lies elsewhere, and then it is the deepest folder the files share.
pub fn root_of<'a>(directory: &str, files: impl Iterator<Item = &'a str>) -> String {
    let directory = clean(directory);
    let mut shared: Option<String> = None;
    for file in files.map(clean).filter(|file| is_absolute(file)) {
        let mut folder = shared.unwrap_or_else(|| parent(&file).to_owned());
        while !folder.is_empty() && within(&file, &folder).is_none() {
            folder = parent(&folder).to_owned();
        }
        shared = Some(folder);
    }
    let Some(shared) = shared.filter(|folder| !folder.is_empty()) else { return directory };
    if shared == directory || within(&shared, &directory).is_some() {
        return directory;
    }
    shared
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_named_from_its_folder() {
        assert_eq!(within("/work/harbor/src/a.ts", "/work/harbor/").as_deref(), Some("src/a.ts"));
        assert_eq!(within("/work/harbor-two/src/a.ts", "/work/harbor"), None);
        assert_eq!(within("/Work/harbor/a.ts", "/work/harbor"), None);
        assert_eq!(within("c:\\Work\\a.ts", "C:\\work").as_deref(), Some("a.ts"));
        assert_eq!(within("/work/\u{e9}t\u{e9}/a.ts", "/work/ab"), None);
        assert_eq!(resolve("./src/../b.ts", "/work/harbor"), "/work/harbor/b.ts");
    }

    #[test]
    fn the_root_holds_every_file() {
        let root = |directory: &str, files: &[&str]| root_of(directory, files.iter().copied());
        assert_eq!(root("/work/harbor", &["/work/harbor/src/a.ts", "/work/harbor/src/b.ts"]), "/work/harbor");
        assert_eq!(root("/work/harbor/web", &["/work/harbor/a.ts", "/work/harbor/web/b.ts"]), "/work/harbor");
        assert_eq!(root("/trees/one", &["/work/harbor/a.ts", "/work/harbor/web/b.ts"]), "/work/harbor");
        assert_eq!(root("/work/harbor", &["/work/harbor/a.ts", "/etc/b.ts"]), "/work/harbor");
        assert_eq!(root("C:\\work", &["C:\\work\\a.ts"]), "C:/work");
        assert_eq!(root("/work/harbor", &[]), "/work/harbor");
    }
}
