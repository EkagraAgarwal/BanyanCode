//! Small matchers for paths, commands and hosts, all written as comma separated lists.

/// Splits on commas and line breaks that are not inside braces.
fn list(text: &str) -> Vec<&str> {
    let (mut parts, mut start, mut depth) = (Vec::new(), 0, 0_i32);
    for (at, letter) in text.char_indices() {
        match letter {
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' | '\n' if depth <= 0 => {
                parts.push(&text[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts.into_iter().map(str::trim).filter(|part| !part.is_empty()).collect()
}

/// The last entry that fits decides, so `src/**, !src/gen/**` leaves the generated files out.
/// A list that only leaves things out matches everything else.
fn decide(text: &str, fits: impl Fn(&str) -> bool) -> bool {
    let parts = list(text);
    let mut matched = !parts.is_empty() && parts.iter().all(|part| part.starts_with('!'));
    for part in parts {
        match part.strip_prefix('!') {
            Some(part) if fits(part.trim()) => matched = false,
            None if fits(part) => matched = true,
            _ => {}
        }
    }
    matched
}

pub fn path_matches(patterns: &str, path: &str) -> bool {
    decide(patterns, |pattern| expand(pattern).iter().any(|pattern| glob(pattern, path)))
}

/// Words match whole words of one command in order. With a star or question mark the whole command has to fit.
pub fn command_matches(patterns: &str, command: &str) -> bool {
    let parts = commands(command);
    decide(patterns, |pattern| {
        if pattern.contains(['*', '?']) {
            let whole = command.trim();
            return wild(pattern, whole) || parts.iter().any(|words| wild(pattern, &words.join(" ")));
        }
        let wanted: Vec<&str> = pattern.split_whitespace().collect();
        parts.iter().any(|words| {
            let mut words = words.iter();
            wanted.iter().all(|wanted| words.any(|word| word.eq_ignore_ascii_case(wanted)))
        })
    })
}

/// `example.com` also covers its subdomains.
pub fn host_listed(hosts: &str, host: &str) -> bool {
    list(hosts).into_iter().any(|known| {
        let known = known.trim_start_matches("*.");
        host.eq_ignore_ascii_case(known)
            || host.len() > known.len()
                && host.is_char_boundary(host.len() - known.len())
                && host[host.len() - known.len()..].eq_ignore_ascii_case(known)
                && host[..host.len() - known.len()].ends_with('.')
    })
}

/// Text as a pattern that fits only itself, or nearly: signs with a meaning become a question mark.
pub fn literal(text: &str) -> String {
    text.trim().replace([',', '*', '{', '}', '\n'], "?").trim_start_matches('!').to_owned()
}

pub fn add(list: &mut String, entry: &str) {
    if list.trim().is_empty() {
        *list = entry.to_owned();
        return;
    }
    if !self::list(list).contains(&entry) {
        list.push_str(", ");
        list.push_str(entry);
    }
}

const MOST_CHOICES: usize = 64;

fn expand(pattern: &str) -> Vec<String> {
    let (mut open, mut done) = (vec![pattern.to_owned()], Vec::new());
    while let Some(next) = open.pop() {
        let choice = next.rfind('{').and_then(|from| Some((from, from + next[from..].find('}')?)));
        match choice {
            Some((from, to)) if open.len() + done.len() < MOST_CHOICES => {
                let (head, tail) = (&next[..from], &next[to + 1..]);
                open.extend(next[from + 1..to].split(',').map(|part| format!("{head}{}{tail}", part.trim())));
            }
            _ => done.push(next),
        }
    }
    done
}

/// A leading slash ties the pattern to the project folder; without one it may start at any folder.
fn glob(pattern: &str, path: &str) -> bool {
    let pattern = pattern.replace('\\', "/");
    let anchored = pattern.starts_with('/');
    let folder = pattern.ends_with('/');
    let mut wanted: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
    let have: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if wanted.is_empty() {
        return false;
    }
    // A single name covers a file of that name and everything in a folder of that name.
    if folder || (wanted.len() == 1 && wanted[0] != "**") {
        let mut inside = wanted.clone();
        inside.extend(["**", "*"]);
        if !anchored {
            inside.insert(0, "**");
        }
        if segments(&inside, &have) {
            return true;
        }
        if folder {
            return false;
        }
    }
    if !anchored {
        wanted.insert(0, "**");
    }
    segments(&wanted, &have)
}

fn segments(wanted: &[&str], have: &[&str]) -> bool {
    matches(wanted, have, |wanted| *wanted == "**", |wanted, have| wild(wanted, have))
}

fn wild(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    matches(&pattern, &text, |sign| *sign == '*', |sign, letter| *sign == '?' || sign.eq_ignore_ascii_case(letter))
}

/// Wildcard matching that only ever goes back to the last star, so it cannot blow up.
fn matches<P, T>(pattern: &[P], text: &[T], star: impl Fn(&P) -> bool, fits: impl Fn(&P, &T) -> bool) -> bool {
    let (mut p, mut t, mut back) = (0, 0, None);
    while t < text.len() {
        if p < pattern.len() && star(&pattern[p]) {
            back = Some((p, t));
            p += 1;
        } else if p < pattern.len() && fits(&pattern[p], &text[t]) {
            p += 1;
            t += 1;
        } else if let Some((at, from)) = back {
            back = Some((at, from + 1));
            p = at + 1;
            t = from + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(star)
}

/// A shell line as its simple commands, each split into words without their quotes.
pub fn commands(line: &str) -> Vec<Vec<String>> {
    let (mut all, mut words, mut word) = (Vec::new(), Vec::new(), String::new());
    let (mut quote, mut open) = (None, false);
    let mut letters = line.chars().peekable();
    while let Some(letter) = letters.next() {
        if let Some(sign) = quote {
            if letter == sign {
                quote = None
            } else {
                word.push(letter)
            }
            continue;
        }
        let ends = matches!(letter, ';' | '\n' | '|') || (letter == '&' && letters.peek() == Some(&'&'));
        match letter {
            '"' | '\'' => {
                quote = Some(letter);
                open = true;
            }
            _ if ends || letter.is_whitespace() => {
                if open || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                open = false;
                if ends && !words.is_empty() {
                    all.push(std::mem::take(&mut words));
                }
            }
            '&' if words.is_empty() && word.is_empty() => {}
            _ => word.push(letter),
        }
    }
    if open || !word.is_empty() {
        words.push(word);
    }
    if !words.is_empty() {
        all.push(words);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_match_like_people_expect() {
        for (pattern, path, fits) in [
            ("migrations/**", "db/migrations/0042_addresses.sql", true),
            ("/migrations/**", "db/migrations/0042_addresses.sql", false),
            ("/db/**", "db/migrations/0042_addresses.sql", true),
            ("migrations/", "db/migrations/a/b.sql", true),
            ("migrations", "db/migrations/a.sql", true),
            ("*.sql", "db/migrations/a.sql", true),
            ("src/*.ts", "src/auth/session.ts", false),
            ("src/**/*.ts", "src/auth/session.ts", true),
            ("src/**/*.ts", "src/session.ts", true),
            ("src/**/test/**/x.ts", "src/a/test/b/test/c/x.ts", true),
            ("*.{ts,tsx}", "src/app.tsx", true),
            ("{src,test}/{auth,http}/*", "test/http/a.ts", true),
            ("sess?on.ts", "src/auth/Session.ts", true),
            ("src/**, !src/auth/**", "src/auth/session.ts", false),
            ("src/**, !src/auth/**, src/auth/tokens.ts", "src/auth/tokens.ts", true),
            ("!docs/**", "src/a.ts", true),
            ("!docs/**", "docs/a.md", false),
            ("", "src/a.ts", false),
            (", ,", "src/a.ts", false),
            ("/", "src/a.ts", false),
            ("src/{a", "src/{a", true),
            ("**", "a", true),
        ] {
            assert_eq!(path_matches(pattern, path), fits, "{pattern} on {path}");
        }
    }

    #[test]
    fn many_stars_and_choices_stay_quick() {
        let path = "a/".repeat(200) + "b";
        assert!(!path_matches(&("**/a/".repeat(30) + "c"), &path));
        assert!(!wild(&("*a".repeat(40) + "b"), &"a".repeat(2_000)));
        assert!(expand(&"{a,b,c,d}".repeat(12)).len() <= MOST_CHOICES * 4);
    }

    #[test]
    fn commands_match_on_whole_words() {
        for (pattern, command, fits) in [
            ("git push --force", "git push --force origin main", true),
            ("git push --force", "cd app && git push origin main --force", true),
            ("git push --force", "git push origin main", false),
            ("rm -rf", "farm -rf x", false),
            ("rm", "echo ok; rm x", true),
            ("git force", "git status && force", false),
            ("git push*main", "git push origin main", true),
            ("*prod*", "deploy --to 'prod eu'", true),
            ("rm -rf, !rm -rf dist", "rm -rf dist", false),
            ("rm -rf, !rm -rf dist", "rm -rf src", true),
        ] {
            assert_eq!(command_matches(pattern, command), fits, "{pattern} on {command}");
        }
    }

    #[test]
    fn hosts_cover_their_subdomains() {
        assert!(host_listed("github.com, *.npmjs.org", "api.github.com"));
        assert!(host_listed("github.com, *.npmjs.org", "registry.npmjs.org"));
        assert!(!host_listed("github.com", "notgithub.com"));
        assert!(!host_listed("", "github.com"));
    }

    #[test]
    fn a_literal_fits_its_own_text() {
        for text in ["src/{id},a.ts", "docs/plan*.md"] {
            assert!(path_matches(&format!("/{}", literal(text)), text), "{text}");
        }
        let command = "bun test {a,b} *";
        assert!(command_matches(&literal(command), command));
    }
}
