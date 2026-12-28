//! Where a path in a command points: inside the project, outside it, or somewhere scratch.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// Inside the project, relative to its folder.
    Inside(String),
    /// The project folder itself.
    Project,
    /// A temporary folder, or a device that keeps nothing.
    Scratch,
    /// The user's home folder itself, or the root of a drive.
    Everything,
    Outside,
    /// Only known when the command runs.
    Unknown,
}

/// The folder a command runs in, and the project it belongs to.
#[derive(Clone, Debug, Default)]
pub struct Here {
    project: Vec<String>,
    folder: Option<Vec<String>>,
}

impl Here {
    pub fn new(project: &str, folder: Option<&str>) -> Self {
        let project = parts(project).unwrap_or_default();
        let base = Self { project: project.clone(), folder: Some(project) };
        let folder = match folder.filter(|folder| !folder.is_empty()) {
            Some(folder) => base.resolve(folder),
            None => base.folder.clone(),
        };
        Self { folder, ..base }
    }

    fn resolve(&self, path: &str) -> Option<Vec<String>> {
        if let Some(whole) = parts(path) {
            return Some(whole);
        }
        let mut full = self.folder.clone()?;
        for part in path.split(['/', '\\']) {
            match part {
                "" | "." => {}
                // The first part is the drive or the root, which has nothing above it.
                ".." if full.len() > 1 => {
                    full.pop();
                }
                ".." => {}
                part => full.push(part.to_owned()),
            }
        }
        Some(full)
    }

    /// `cd` moves every later path of the same line.
    pub fn enter(&mut self, path: &str, dynamic: bool) {
        self.folder = if dynamic { None } else { self.resolve(path) };
    }

    pub fn place(&self, path: &str, dynamic: bool) -> Place {
        let lower = path.to_lowercase();
        if lower == "/dev/null" || lower == "nul" || lower == "$null" {
            return Place::Scratch;
        }
        if ["$tmpdir", "${tmpdir", "$temp", "$env:temp", "%temp%"].iter().any(|start| lower.starts_with(start)) {
            return Place::Scratch;
        }
        if matches!(lower.trim_end_matches(['/', '\\', '*']), "$home" | "${home}" | "~" | "%userprofile%") {
            return Place::Everything;
        }
        if lower.starts_with("$home/") || lower.starts_with("${home}/") {
            return Place::Outside;
        }
        if dynamic {
            return Place::Unknown;
        }
        let Some(full) = self.resolve(path) else { return Place::Unknown };
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        if !self.project.is_empty()
            && full.len() >= self.project.len()
            && self.project.iter().zip(&full).all(|(a, b)| same(a, b))
        {
            let rest: Vec<_> =
                full[self.project.len()..].iter().filter(|part| !matches!(part.as_str(), "*")).cloned().collect();
            return if rest.is_empty() { Place::Project } else { Place::Inside(rest.join("/")) };
        }
        let rest: Vec<_> = full.iter().skip(1).filter(|part| part.as_str() != "*").collect();
        match rest.first().map(|part| part.to_lowercase()) {
            None => Place::Everything,
            Some(first) if first == "tmp" => Place::Scratch,
            Some(first)
                if first == "dev" && rest.len() == 2 && matches!(rest[1].as_str(), "stdout" | "stderr" | "tty") =>
            {
                Place::Scratch
            }
            _ => Place::Outside,
        }
    }
}

/// The parts of a whole path, the drive or root first. `None` for a relative one.
fn parts(path: &str) -> Option<Vec<String>> {
    let path = path.trim();
    let mut letters = path.chars();
    let (root, rest) = match (letters.next(), letters.next()) {
        (Some(drive), Some(':')) if drive.is_ascii_alphabetic() => (drive.to_ascii_lowercase().to_string(), &path[2..]),
        (Some('~'), None | Some('/' | '\\')) => ("~".to_owned(), &path[1..]),
        (Some('/' | '\\'), _) => {
            let rest = path.trim_start_matches(['/', '\\']);
            let rest = rest.strip_prefix("mnt/").filter(|rest| drive(rest).is_some()).unwrap_or(rest);
            // Git Bash and WSL write drive C as /c and /mnt/c.
            match drive(rest) {
                Some(letter) => (letter.to_string(), &rest[1..]),
                None => ("/".to_owned(), rest),
            }
        }
        _ => return None,
    };
    let mut full = vec![root];
    for part in rest.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." if full.len() > 1 => {
                full.pop();
            }
            ".." => {}
            part => full.push(part.to_owned()),
        }
    }
    Some(full)
}

fn drive(rest: &str) -> Option<char> {
    let mut letters = rest.chars();
    let letter = letters.next().filter(char::is_ascii_alphabetic)?;
    matches!(letters.next(), None | Some('/')).then(|| letter.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_what_is_inside() {
        let here = Here::new("/home/me/app", None);
        assert_eq!(here.place("dist", false), Place::Inside("dist".into()));
        assert_eq!(here.place("./a/../b/c.ts", false), Place::Inside("b/c.ts".into()));
        assert_eq!(here.place("/home/me/app/", false), Place::Project);
        assert_eq!(here.place(".", false), Place::Project);
        assert_eq!(here.place("*", false), Place::Project);
        assert_eq!(here.place("../other", false), Place::Outside);
        assert_eq!(here.place("/home/me/app2", false), Place::Outside);
        assert_eq!(here.place("/tmp/x", false), Place::Scratch);
        assert_eq!(here.place("~", false), Place::Everything);
        assert_eq!(here.place("/", false), Place::Everything);
        assert_eq!(here.place("$HOME", true), Place::Everything);
        assert_eq!(here.place("~/Documents", false), Place::Outside);
        assert_eq!(here.place("$DIR/x", true), Place::Unknown);
    }

    #[test]
    fn follows_cd_and_the_work_folder() {
        let mut here = Here::new("/work/app", Some("packages/web"));
        assert_eq!(here.place("dist", false), Place::Inside("packages/web/dist".into()));
        here.enter("../../..", false);
        assert_eq!(here.place("dist", false), Place::Outside);
        here.enter("$X", true);
        assert_eq!(here.place("dist", false), Place::Unknown);
    }

    #[test]
    fn reads_windows_paths_in_every_spelling() {
        let here = Here::new(r"C:\work\lighthouse", None);
        for path in [
            r"C:\Work\Lighthouse\dist",
            "c:/work/lighthouse/dist",
            "/c/work/lighthouse/dist",
            "/mnt/c/work/lighthouse/dist",
        ] {
            assert_eq!(here.place(path, false), Place::Inside("dist".into()), "{path}");
        }
        assert_eq!(here.place(r"C:\", false), Place::Everything);
        assert_eq!(here.place(r"D:\backup", false), Place::Outside);
    }
}
