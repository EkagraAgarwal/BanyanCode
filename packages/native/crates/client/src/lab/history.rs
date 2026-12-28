//! The project's git history, read with the `git` on this machine.
//!
//! The service has no call for it, so this only works for a folder the app can reach itself.

use std::collections::HashMap;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, bail};

use crate::model::{GraphFile, Millis};
use crate::runtime;

const TIMEOUT: Duration = Duration::from_secs(30);

/// Commits, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    pub commits: Vec<Commit>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Commit {
    pub hash: String,
    pub at: Millis,
    pub author: String,
    pub subject: String,
    pub changes: Vec<FileChange>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileChange {
    pub path: String,
    pub kind: ChangeKind,
    /// Lines. Zero for a binary file.
    pub added: u32,
    pub removed: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    /// Holds the old path.
    Renamed(String),
}

/// What the history says about one file that still exists.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub first: Millis,
    pub last: Millis,
    pub commits: u32,
    /// Lines added and removed over its whole life.
    pub churn: u32,
    /// Lines it has now, as far as these commits tell.
    pub lines: u32,
    pub last_author: String,
    /// Commits per author, most first.
    pub authors: Vec<(String, u32)>,
}

impl History {
    /// The newest `limit` commits of the branch checked out in `directory`, with paths relative to it.
    pub async fn load(directory: &str, limit: usize) -> anyhow::Result<Self> {
        let directory = directory.to_owned();
        runtime::spawn(async move {
            let mut command = tokio::process::Command::new("git");
            command
                .args(["-c", "core.quotepath=off", "-c", "log.showSignature=false", "log", "--no-merges"])
                .args(["--relative", "-M", "--raw", "--numstat", "--no-ext-diff", "--no-textconv", "--no-color"])
                .arg(format!("-n{limit}"))
                .arg("--format=%x1e%H%x1f%ct%x1f%an%x1f%s")
                .current_dir(&directory)
                .env("GIT_OPTIONAL_LOCKS", "0")
                .stdin(Stdio::null())
                .kill_on_drop(true);
            #[cfg(windows)]
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            let run = tokio::time::timeout(TIMEOUT, command.output());
            let output = run.await.context("git took too long to read the history")?.context("could not run git")?;
            if !output.status.success() {
                let reason = String::from_utf8_lossy(&output.stderr);
                bail!("{}", reason.lines().next().unwrap_or("git could not read the history").trim());
            }
            Ok(Self::parse(&String::from_utf8_lossy(&output.stdout)))
        })
        .await
    }

    /// Reads `git log --raw --numstat` in the format [`Self::load`] asks for.
    pub fn parse(log: &str) -> Self {
        let mut commits: Vec<Commit> = log.split('\u{1e}').filter_map(commit).collect();
        commits.reverse();
        Self { commits }
    }

    /// One record for every file alive after commit number `upto`, with renames followed.
    pub fn records(&self, upto: usize) -> HashMap<String, Record> {
        let mut records: HashMap<String, Record> = HashMap::new();
        for commit in self.commits.iter().take(upto) {
            for change in &commit.changes {
                let known = match &change.kind {
                    ChangeKind::Deleted => {
                        records.remove(&change.path);
                        continue;
                    }
                    ChangeKind::Renamed(from) => records.remove(from),
                    ChangeKind::Added | ChangeKind::Modified => records.remove(&change.path),
                };
                let mut record = known.unwrap_or_else(|| Record {
                    first: commit.at,
                    last: commit.at,
                    commits: 0,
                    churn: 0,
                    lines: 0,
                    last_author: String::new(),
                    authors: Vec::new(),
                });
                record.last = commit.at;
                record.commits += 1;
                record.churn += change.added + change.removed;
                record.lines = (record.lines + change.added).saturating_sub(change.removed);
                record.last_author = commit.author.clone();
                match record.authors.iter_mut().find(|(name, _)| *name == commit.author) {
                    Some((_, count)) => *count += 1,
                    None => record.authors.push((commit.author.clone(), 1)),
                }
                records.insert(change.path.clone(), record);
            }
        }
        for record in records.values_mut() {
            record.authors.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        }
        records
    }
}

fn commit(text: &str) -> Option<Commit> {
    let mut lines = text.lines();
    let mut head = lines.next()?.splitn(4, '\u{1f}');
    let hash = head.next().filter(|hash| !hash.is_empty())?.to_owned();
    let at = head.next()?.parse::<f64>().ok()? * 1000.0;
    let author = head.next()?.to_owned();
    let subject = head.next().unwrap_or_default().to_owned();
    let mut changes = Vec::new();
    let mut counted = 0;
    for line in lines.filter(|line| !line.is_empty()) {
        if let Some(raw) = line.strip_prefix(':') {
            changes.extend(change(raw));
            continue;
        }
        // Both lists name the files in the same order, and only the raw one says what happened to them.
        let mut fields = line.split('\t');
        let mut count = || fields.next().and_then(|field| field.parse().ok()).unwrap_or(0);
        let (added, removed) = (count(), count());
        if let Some(change) = changes.get_mut(counted) {
            let change: &mut FileChange = change;
            (change.added, change.removed) = (added, removed);
        }
        counted += 1;
    }
    Some(Commit { hash, at, author, subject, changes })
}

fn change(raw: &str) -> Option<FileChange> {
    let mut fields = raw.split('\t');
    let status = fields.next()?.rsplit(' ').next()?;
    let first = fields.next()?.to_owned();
    let (path, kind) = match status.chars().next()? {
        'A' | 'C' => (fields.next().map_or(first, str::to_owned), ChangeKind::Added),
        'D' => (first, ChangeKind::Deleted),
        'R' => (fields.next()?.to_owned(), ChangeKind::Renamed(first)),
        _ => (first, ChangeKind::Modified),
    };
    Some(FileChange { path, kind, added: 0, removed: 0 })
}

const DAY: Millis = 86_400_000.0;
/// Files of the demo project that change together although neither uses the other.
pub const DEMO_PAIRS: [(&str, &str); 3] = [
    ("src/bookings/booking-prices.ts", "src/payments/tax-rates.ts"),
    ("src/mail/templates.ts", "src/notifications/notification-templates.ts"),
    ("src/db/schema.ts", "scripts/seed-berths.ts"),
];

/// A made-up history for the demo project: about 18 months in which folders are founded one after
/// another, some files are removed again, and a few change far more often than the rest.
pub fn demo(files: &[GraphFile], now: Millis) -> History {
    const DAYS: usize = 540;
    const AUTHORS: [&str; 5] = ["Mira Okafor", "Jonas Weber", "Priya Nair", "banyan-coder", "Tomas Lind"];
    const HOT: [&str; 6] = [
        "src/auth/session.ts",
        "src/http/router.ts",
        "src/bookings/booking-service.ts",
        "src/payments/stripe-webhooks.ts",
        "src/db/schema.ts",
        "src/bookings/booking-prices.ts",
    ];
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let mut folders: Vec<(&str, Vec<&str>)> = Vec::new();
    for file in files {
        let folder = file.path.rsplit_once('/').map_or("", |(folder, _)| folder);
        match folders.iter_mut().find(|(known, _)| *known == folder) {
            Some((_, members)) => members.push(&file.path),
            None => folders.push((folder, vec![&file.path])),
        }
    }
    // Shared code first, then features, then the tests and scripts that came late.
    let rank = |folder: &str| match folder {
        "src/lib" => 0,
        "src/db" => 1,
        "src/http" => 2,
        "src/users" | "src/berths" => 3,
        "src/auth" | "src/bookings" => 4,
        folder if folder.starts_with("test") => 6,
        "scripts" => 7,
        _ => 5,
    };
    folders.sort_by_key(|(folder, _)| rank(folder));
    let mut waiting: Vec<&str> = folders.into_iter().flat_map(|(_, members)| members).collect();
    waiting.reverse();
    let total = waiting.len().max(1);
    let mut lost = vec!["src/auth/legacy-login.ts", "src/payments/paypal.ts", "src/http/soap-bridge.ts"];
    let mut alive: Vec<String> = Vec::new();
    let mut lines: HashMap<String, u32> = HashMap::new();
    let mut commits = Vec::new();
    for day in 0..DAYS {
        for _ in 0..rng.below(3) {
            let mut changes = Vec::new();
            let due = (total as f64 * (day as f64 / (DAYS as f64 * 0.86)).min(1.0).powf(0.8)).ceil() as usize;
            let mut subject = String::new();
            while total - waiting.len() < due && changes.len() < 4 {
                let Some(path) = waiting.pop() else { break };
                let added = 40 + rng.below(160) as u32;
                changes.push(FileChange { path: path.into(), kind: ChangeKind::Added, added, removed: 0 });
                subject = format!("feat: add {}", stem(path));
            }
            if day == 60 + (3 - lost.len()) * 25
                && day < 120
                && let Some(path) = lost.pop()
            {
                changes.push(FileChange { path: path.into(), kind: ChangeKind::Added, added: 120, removed: 0 });
            }
            if !alive.is_empty() {
                for _ in 0..1 + rng.below(3) {
                    let hot = HOT[rng.below(HOT.len())];
                    let path = if rng.below(100) < 34 && alive.iter().any(|known| known == hot) {
                        hot.to_owned()
                    } else {
                        alive[rng.below(alive.len())].clone()
                    };
                    let partner = DEMO_PAIRS
                        .iter()
                        .find_map(|(a, b)| if *a == path { Some(*b) } else { (*b == path).then_some(*a) })
                        .filter(|partner| alive.iter().any(|known| known == partner));
                    let test =
                        path.strip_prefix("src/").map(|rest| format!("test/{}", rest.replace(".ts", ".spec.ts")));
                    let test = test.filter(|test| alive.contains(test) && rng.below(10) < 6);
                    for path in [Some(path), partner.map(str::to_owned), test].into_iter().flatten() {
                        if changes.iter().any(|change| change.path == path) {
                            continue;
                        }
                        let have = lines.get(&path).copied().unwrap_or(80);
                        let added = 2 + rng.below(48) as u32;
                        let removed = (rng.below(30) as u32).min(have / 3);
                        if subject.is_empty() {
                            subject = format!("fix: {} handles edge cases", stem(&path));
                        }
                        changes.push(FileChange { path, kind: ChangeKind::Modified, added, removed });
                    }
                }
            }
            if day > 300
                && day % 40 == 0
                && let Some(old) = alive.iter().find(|path| !files.iter().any(|file| file.path == **path)).cloned()
            {
                let removed = lines.get(&old).copied().unwrap_or(120);
                subject = format!("refactor: remove {}", stem(&old));
                changes.retain(|change| change.path != old);
                changes.push(FileChange { path: old, kind: ChangeKind::Deleted, added: 0, removed });
            }
            for change in &changes {
                let have = lines.entry(change.path.clone()).or_default();
                *have = (*have + change.added).saturating_sub(change.removed);
                match change.kind {
                    ChangeKind::Added => alive.push(change.path.clone()),
                    ChangeKind::Deleted => alive.retain(|path| *path != change.path),
                    _ => {}
                }
            }
            if changes.is_empty() {
                continue;
            }
            let at = now - (DAYS - day) as f64 * DAY + (8.0 + rng.below(10) as f64) * DAY / 24.0;
            commits.push(Commit {
                hash: format!("{:040x}", (commits.len() as u128 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15_f39c_c060)),
                at,
                author: AUTHORS[rng.below(AUTHORS.len())].into(),
                subject,
                changes,
            });
        }
    }
    commits.sort_by(|a, b| a.at.total_cmp(&b.at));
    History { commits }
}

fn stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.split('.').next().unwrap_or(name).replace('-', " ")
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % limit.max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "\u{1e}bbb\u{1f}200\u{1f}Ann\u{1f}Move it\n\n:100644 100644 1 2 R090\tsrc/a.ts\tsrc/b.ts\n:100644 000000 3 0 D\told.ts\n1\t2\tsrc/{a.ts => b.ts}\n0\t9\told.ts\n\u{1e}aaa\u{1f}100\u{1f}Bo\u{1f}Start: a \u{e9}\n\n:000000 100644 0 1 A\tsrc/a.ts\n:000000 100644 0 3 A\told.ts\n:000000 100644 0 4 A\tlogo.png\n10\t0\tsrc/a.ts\n9\t0\told.ts\n-\t-\tlogo.png\n";

    #[test]
    fn reads_status_and_counts_oldest_first() {
        let history = History::parse(LOG);
        assert_eq!(history.commits.len(), 2);
        assert_eq!((history.commits[0].hash.as_str(), history.commits[0].at), ("aaa", 100_000.0));
        let moved = &history.commits[1].changes[0];
        assert_eq!(moved.kind, ChangeKind::Renamed("src/a.ts".into()));
        assert_eq!((moved.path.as_str(), moved.added, moved.removed), ("src/b.ts", 1, 2));
    }

    #[test]
    fn records_follow_renames_and_forget_deleted_files() {
        let history = History::parse(LOG);
        assert_eq!(history.records(1).len(), 3);
        let records = history.records(usize::MAX);
        assert!(!records.contains_key("src/a.ts") && !records.contains_key("old.ts"));
        let moved = &records["src/b.ts"];
        assert_eq!((moved.first, moved.last, moved.commits), (100_000.0, 200_000.0, 2));
        assert_eq!((moved.churn, moved.lines), (13, 9));
        assert_eq!((moved.last_author.as_str(), records["logo.png"].lines), ("Ann", 0));
    }

    #[test]
    fn a_real_repository_can_be_read() {
        let folder = tempfile::tempdir().expect("a folder");
        let git = |arguments: &[&str]| {
            let run = std::process::Command::new("git")
                .args(["-c", "user.name=Ann", "-c", "user.email=ann@example.com", "-c", "commit.gpgsign=false"])
                .args(arguments)
                .current_dir(folder.path())
                .output()
                .expect("git runs");
            assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        };
        git(&["init", "-q"]);
        std::fs::write(folder.path().join("one.txt"), "a\nb\n").expect("written");
        git(&["add", "."]);
        git(&["commit", "-qm", "first"]);
        git(&["mv", "one.txt", "two.txt"]);
        git(&["commit", "-qm", "second"]);
        let path = folder.path().display().to_string();
        let history = futures::executor::block_on(History::load(&path, 100)).expect("a history");
        assert_eq!(
            history.commits.iter().map(|commit| commit.subject.as_str()).collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert_eq!(history.records(usize::MAX)["two.txt"].lines, 2);
    }

    #[test]
    fn a_folder_without_history_says_why() {
        let folder = tempfile::tempdir().expect("a folder");
        let failed = futures::executor::block_on(History::load(&folder.path().display().to_string(), 10));
        assert!(!failed.expect_err("no repository").to_string().is_empty());
    }

    #[test]
    fn the_demo_history_ends_with_the_demo_files() {
        let seed = crate::demo::seed(0.0);
        let history = demo(&seed.files, 0.0);
        assert!(history.commits.len() > 200);
        assert!(history.commits.windows(2).all(|pair| pair[0].at <= pair[1].at));
        let records = history.records(usize::MAX);
        let missing: Vec<_> = seed.files.iter().filter(|file| !records.contains_key(&file.path)).collect();
        assert!(missing.is_empty(), "{missing:?}");
        assert_eq!(records.len(), seed.files.len(), "removed files must be gone");
    }
}
