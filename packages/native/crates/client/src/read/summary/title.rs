//! A conventional commit title of at most 72 characters.

use std::collections::BTreeMap;

use super::code::What;
use super::facts::{Fact, FileFacts, Place, Sort};
use super::write::list;
use crate::change::FileStatus;

pub(super) const WIDTH: usize = 72;

pub(super) struct Title {
    pub text: String,
    /// What the type and the scope were chosen from.
    pub why: String,
    pub places: Vec<Place>,
}

/// `passkey-routes.ts` as "passkey routes". Names that say nothing give their folder's name.
pub(super) fn plain(path: &str) -> String {
    let mut parts = path.rsplit('/');
    let name = parts.next().unwrap_or(path);
    let mut stem = name.trim_start_matches('.').split('.').next().unwrap_or(name);
    if matches!(stem, "index" | "mod" | "main" | "lib" | "__init__") {
        stem = parts.find(|part| *part != "src").unwrap_or(stem);
    }
    // "config" alone could be any of them.
    let vague = ["config", "types", "utils", "util", "helpers", "constants", "routes", "service", "api", "schema"];
    if vague.contains(&stem)
        && let Some(folder) = parts.next().filter(|part| *part != "src")
    {
        return format!("{} {stem}", plain(folder));
    }
    let mut out = String::new();
    let mut before = ' ';
    for c in stem.chars() {
        if matches!(c, '-' | '_') {
            out.push(' ');
        } else if c.is_uppercase() && (before.is_lowercase() || before.is_ascii_digit()) {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.extend(c.to_lowercase());
        }
        before = c;
    }
    out.trim().to_owned()
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A phrase and where it comes from.
type Phrase = (String, Vec<Place>);

fn names<'a>(
    files: &[&'a FileFacts],
    pick: impl Fn(&'a FileFacts, &'a Fact) -> Option<String>,
) -> (Vec<String>, Vec<Place>) {
    let mut found: (Vec<String>, Vec<Place>) = Default::default();
    for file in files {
        for seen in &file.seen {
            if let Some(name) = pick(file, &seen.fact) {
                found.0.push(name);
                found.1.push(seen.place.clone());
            }
        }
    }
    found
}

/// Whether everything a new file exports came from elsewhere.
pub(super) fn only_moved(file: &FileFacts) -> bool {
    let mut moved = false;
    for seen in &file.seen {
        match seen.fact {
            Fact::Moved { .. } => moved = true,
            Fact::New { .. } | Fact::RouteNew(_) => return false,
            _ => {}
        }
    }
    moved
}

fn added(files: &[&FileFacts]) -> Option<Phrase> {
    let created: Vec<_> =
        files.iter().filter(|file| file.status == FileStatus::Added && !only_moved(file)).copied().collect();
    let with_routes: Vec<_> = files
        .iter()
        .filter(|file| file.seen.iter().any(|seen| matches!(seen.fact, Fact::RouteNew(_))))
        .copied()
        .collect();
    if let [file] = with_routes[..] {
        let (routes, places) = names(&[file], |_, fact| match fact {
            Fact::RouteNew(route) => Some(route.clone()),
            _ => None,
        });
        if file.status != FileStatus::Added {
            return Some((format!("add {}", list(&routes, 2)), places));
        }
        let name = plain(&file.path);
        let says = ["route", "handler", "controller", "endpoint", "api"].iter().any(|word| name.contains(word));
        return Some((format!("add {name}{}", if says { "" } else { " routes" }), places));
    }
    let code: Vec<_> =
        created.iter().filter(|file| matches!(file.sort, Sort::Code | Sort::Migration)).copied().collect();
    if !code.is_empty() {
        let mut code = code;
        code.sort_by_key(|file| std::cmp::Reverse(file.added));
        let names: Vec<String> = code.iter().map(|file| plain(&file.path)).collect();
        return Some((format!("add {}", list(&names, 2)), code.iter().map(|file| file.first.clone()).collect()));
    }
    let (new, places) = names(files, |_, fact| match fact {
        Fact::New { name, what } if *what != What::Value => Some(name.clone()),
        _ => None,
    });
    (!new.is_empty()).then(|| (format!("add {}", list(&new, 2)), places))
}

fn removed(files: &[&FileFacts]) -> Option<Phrase> {
    let deleted: Vec<_> = files
        .iter()
        .filter(|file| file.status == FileStatus::Deleted && file.sort == Sort::Code && !file.gave)
        .collect();
    if !deleted.is_empty() {
        let names: Vec<String> = deleted.iter().map(|file| plain(&file.path)).collect();
        return Some((format!("remove {}", list(&names, 2)), deleted.iter().map(|file| file.first.clone()).collect()));
    }
    let (gone, places) = names(files, |_, fact| match fact {
        Fact::Gone { name, what } if *what != What::Value => Some(name.clone()),
        Fact::RouteGone(route) => Some(route.clone()),
        _ => None,
    });
    (!gone.is_empty()).then(|| (format!("remove {}", list(&gone, 2)), places))
}

fn altered(files: &[&FileFacts]) -> Option<Phrase> {
    for file in files {
        for seen in &file.seen {
            if let Fact::Signature { name, takes, .. } = &seen.fact {
                let text = match takes.is_empty() {
                    true => format!("change the signature of {name}"),
                    false => format!("let {name} take {}", list(takes, 2)),
                };
                return Some((text, vec![seen.place.clone()]));
            }
        }
    }
    let (moved, places) = names(files, |file, fact| match fact {
        Fact::Moved { name, .. } => Some(format!("{name} to {}", file_name(&file.path))),
        _ => None,
    });
    if moved.len() == 1 {
        return Some((format!("move {}", moved[0]), places));
    }
    let constants = names(files, |_, fact| match fact {
        Fact::Constant { name, .. } => Some(name.clone()),
        _ => None,
    });
    if !constants.0.is_empty() {
        return Some((format!("change {}", list(&constants.0, 2)), constants.1));
    }
    let renamed: Vec<_> = files.iter().filter_map(|file| Some((file, file.old_path.as_deref()?))).collect();
    if let [(file, old)] = renamed[..] {
        let text = format!("rename {} to {}", file_name(old), file_name(&file.path));
        return Some((text, vec![file.first.clone()]));
    }
    let bodies = names(files, |_, fact| match fact {
        Fact::Body { name } => Some(name.clone()),
        _ => None,
    });
    (!bodies.0.is_empty()).then(|| (format!("update {}", list(&bodies.0, 2)), bodies.1))
}

fn packages(files: &[&FileFacts]) -> Option<Phrase> {
    for file in files {
        let mut texts: Vec<(String, Place)> = Vec::new();
        for seen in &file.seen {
            let text = match &seen.fact {
                Fact::PackageNew { name, .. } => format!("add {name}"),
                Fact::PackageChanged { name, new, .. } if !new.is_empty() => format!("update {name} to {new}"),
                Fact::PackageChanged { name, .. } => format!("update {name}"),
                Fact::PackageGone { name } => format!("remove {name}"),
                _ => continue,
            };
            texts.push((text, seen.place.clone()));
        }
        if let [(text, place)] = &texts[..] {
            return Some((text.clone(), vec![place.clone()]));
        }
        if !texts.is_empty() {
            let places = texts.into_iter().map(|(_, place)| place).collect::<Vec<_>>();
            return Some((format!("change {} packages in {}", places.len(), file.path), places));
        }
    }
    None
}

/// The files themselves, when nothing in them has a name.
fn plainly(files: &[&FileFacts], by_file_name: bool) -> Phrase {
    let mut files = files.to_vec();
    files.sort_by_key(|file| std::cmp::Reverse(file.added + file.removed));
    let status = |wanted: FileStatus| files.iter().all(|file| file.status == wanted);
    let verb = if status(FileStatus::Added) {
        "add"
    } else if status(FileStatus::Deleted) {
        "remove"
    } else {
        "update"
    };
    let name = |file: &&FileFacts| if by_file_name { file_name(&file.path).to_owned() } else { plain(&file.path) };
    let names: Vec<String> = files.iter().map(name).collect();
    let text = if names.len() > 2 {
        format!("{verb} {} and {} more files", names[0], names.len() - 1)
    } else {
        list(&names, 2)
    };
    let text = if names.len() > 2 { text } else { format!("{verb} {text}") };
    (text, files.iter().map(|file| file.first.clone()).collect())
}

/// The part of the code that has most of the changed lines, when one does.
pub(super) fn scope(files: &[&FileFacts]) -> Option<(String, usize)> {
    let mut lines: BTreeMap<&str, usize> = BTreeMap::new();
    for file in files.iter().filter(|file| matches!(file.sort, Sort::Code | Sort::Settings | Sort::Migration)) {
        *lines.entry(&file.area).or_default() += (file.added + file.removed).max(1);
    }
    let total: usize = lines.values().sum();
    let (area, most) = lines.into_iter().max_by_key(|(_, lines)| *lines)?;
    let name = area.rsplit('/').next()?.trim_start_matches('.').to_lowercase();
    let plain = !name.is_empty() && !name.contains(' ') && !matches!(name.as_str(), "src" | "lib" | "app");
    (plain && most * 2 >= total).then(|| (name, most * 100 / total))
}

/// Whether the request itself is about something broken.
fn asks_for_a_fix(words: &str) -> bool {
    words.split(|c: char| !c.is_alphanumeric()).take(12).any(|word| {
        matches!(word.to_lowercase().as_str(), "fix" | "fixes" | "fixing" | "bug" | "broken" | "crash" | "crashes")
    })
}

pub(super) fn title(files: &[FileFacts], request: Option<&str>) -> Title {
    let all: Vec<&FileFacts> = files.iter().collect();
    let only = |sorts: &[Sort]| files.iter().all(|file| sorts.contains(&file.sort));
    let special = |kind: &str, phrase: Phrase, why: &str| Title {
        text: fit(kind, vec![phrase.0]),
        why: format!("{kind}: {why}"),
        places: phrase.1,
    };
    if files.iter().all(|file| file.spacing) {
        let phrase = plainly(&all, true);
        let text = phrase.0.replacen("update", "change spacing in", 1);
        return special("style", (text, phrase.1), "only spacing changed");
    }
    if only(&[Sort::Docs]) {
        return special("docs", plainly(&all, true), "only documents changed");
    }
    if only(&[Sort::Test]) {
        return special("test", plainly(&all, true), "only test files changed");
    }
    if only(&[Sort::Packages, Sort::Lock]) {
        let phrase = packages(&all).unwrap_or_else(|| plainly(&all, true));
        return special("build(deps)", phrase, "only package files changed");
    }
    if files.iter().all(|file| file.path.starts_with(".github/")) {
        return special("ci", plainly(&all, true), "only workflow files changed");
    }

    let body: Vec<&FileFacts> =
        all.iter().filter(|file| !matches!(file.sort, Sort::Test | Sort::Docs)).copied().collect();
    let body = if body.is_empty() { all } else { body };
    let (new, gone, other) = (added(&body), removed(&body), altered(&body));
    let fix = request.is_some_and(asks_for_a_fix);
    let (kind, reason) = match (&new, &gone, &other) {
        _ if fix => ("fix", "the request says that something is broken"),
        (Some(_), ..) => ("feat", "there are new files, routes or exported names"),
        (None, Some(_), _) => ("refactor", "names or files are gone and none are new"),
        (None, None, Some((text, _))) if text.starts_with("move") || text.starts_with("rename") => {
            ("refactor", "code moved and nothing is new")
        }
        _ => ("chore", "existing code changed, and the facts do not say if it is a fix"),
    };
    let scope = scope(&body);
    let head = scope.as_ref().map_or(kind.to_owned(), |(name, _)| format!("{kind}({name})"));
    let mut why = format!("{kind}: {reason}.");
    if let Some((name, share)) = &scope {
        why.push_str(&format!(" {name}: {share}% of the changed lines."));
    }
    let mut phrases = Vec::new();
    let mut places = Vec::new();
    for (text, from) in [new, gone].into_iter().flatten() {
        phrases.push(text);
        places.extend(from);
    }
    if phrases.is_empty() {
        let (text, from) = other.or_else(|| packages(&body)).unwrap_or_else(|| plainly(&body, false));
        phrases.push(text);
        places = from;
    }
    Title { text: fit(&head, phrases), why, places }
}

/// Leaves out the second phrase, then the scope, then whole words, until the title fits.
fn fit(head: &str, phrases: Vec<String>) -> String {
    let kind = head.split('(').next().unwrap_or(head);
    let both = phrases.join(" and ");
    let first = phrases.into_iter().next().unwrap_or_default();
    let tries = [format!("{head}: {both}"), format!("{head}: {first}"), format!("{kind}: {first}")];
    if let Some(fits) = tries.iter().find(|text| text.chars().count() <= WIDTH) {
        return fits.clone();
    }
    let mut text = String::new();
    for word in tries[2].split(' ') {
        let longer = text.chars().count() + word.chars().count() + 1;
        if longer > WIDTH && !text.is_empty() {
            break;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(word);
    }
    // A title must not end in the middle of a list.
    while let Some(shorter) = [" and", ",", " to", " in", " take"].iter().find_map(|end| text.strip_suffix(end)) {
        text = shorter.to_owned();
    }
    text.chars().take(WIDTH).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_file_names_in_words() {
        assert_eq!(plain("src/auth/passkey-routes.ts"), "passkey routes");
        assert_eq!(plain("src/views/SignInSheet.tsx"), "sign in sheet");
        assert_eq!(plain("src/mail/config.ts"), "mail config");
        assert_eq!(plain("crates/client/src/read/mod.rs"), "read");
        assert_eq!(plain("src/index.ts"), "index");
    }

    #[test]
    fn long_titles_lose_whole_parts_first() {
        let long = "add a very long list of things that together take up more than the line".to_owned();
        let text = fit("feat(auth)", vec![long.clone(), "remove b".into()]);
        assert_eq!(text, "feat: add a very long list of things that together take up more than the");
        assert!(text.chars().count() <= WIDTH);
        assert_eq!(fit("feat(auth)", vec!["add a".into(), "remove b".into()]), "feat(auth): add a and remove b");
    }
}
