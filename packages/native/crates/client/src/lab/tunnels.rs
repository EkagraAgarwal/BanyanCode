//! Files that keep changing in the same commit although neither uses the other in the code.

use std::collections::{HashMap, HashSet};

use super::atlas::{Atlas, is_test};
use super::history::{ChangeKind, Commit, FileChange, History};
use crate::model::Millis;

/// Larger commits are renames, formatting and imports. They tie everything to everything.
const MOST_FILES: usize = 30;
const LEAST_TOGETHER: u32 = 4;
/// Share of the changes of the rarer file that must have come with the other one.
const LEAST_SHARE: f32 = 0.6;
/// How much more often than by chance. Keeps out files that change in nearly every commit.
const LEAST_LIFT: f32 = 2.0;
/// Share of the changes of an edited file that must have come with the other one for a warning.
const WARN_SHARE: f32 = 0.5;

/// Two files of the atlas. `a` changed no more often than `b`, so it is the one that rarely changes alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pair {
    pub a: u32,
    pub b: u32,
    pub together: u32,
    /// How often each changed at all.
    pub changes: (u32, u32),
}

/// One end of a pair was edited and the other was not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap {
    pub pair: usize,
    pub edited: u32,
    pub missing: u32,
    pub together: u32,
    /// How often the edited file changed.
    pub of: u32,
}

/// What mining needs to know of the code graph.
#[derive(Clone, Debug, Default)]
pub struct Known {
    paths: Vec<String>,
    links: HashSet<(u32, u32)>,
}

impl Known {
    pub fn new(atlas: &Atlas) -> Self {
        Self {
            paths: atlas.files.iter().map(|file| file.path.clone()).collect(),
            links: atlas.links.iter().map(|link| ordered(link.from, link.to)).collect(),
        }
    }

    fn linked(&self, a: u32, b: u32) -> bool {
        self.links.contains(&ordered(a, b))
    }

    /// The file each test is about, by its name. The one in the most similar folder wins.
    fn subjects(&self) -> Vec<Option<u32>> {
        let mut by_stem: HashMap<&str, Vec<u32>> = HashMap::new();
        for (ix, path) in self.paths.iter().enumerate().filter(|(_, path)| !is_test(path)) {
            by_stem.entry(stem(path)).or_default().push(ix as u32);
        }
        let shared = |a: &str, b: &str| a.split('/').filter(|part| b.split('/').any(|other| other == *part)).count();
        let subject = |path: &String| {
            let found = by_stem.get(stem(path))?;
            found.iter().copied().max_by_key(|ix| shared(&self.paths[*ix as usize], path))
        };
        self.paths.iter().map(|path| is_test(path).then(|| subject(path)).flatten()).collect()
    }
}

impl Pair {
    fn strength(&self) -> f32 {
        // A few extra changes in the count, so 4 of 4 does not beat 18 of 20.
        self.together as f32 / (self.changes.0 as f32 + 3.0)
    }

    pub fn other(&self, file: u32) -> Option<u32> {
        if file == self.a { Some(self.b) } else { (file == self.b).then_some(self.a) }
    }
}

/// The hidden pairs in the commits up to `moment`, strongest first.
pub fn pairs(history: &History, known: &Known, moment: Option<Millis>) -> Vec<Pair> {
    // Every file keeps one number through its renames; only those alive at the end have a place in the atlas.
    let mut alive: HashMap<&str, u32> = HashMap::new();
    let mut named = 0;
    let mut commits: Vec<Vec<u32>> = Vec::new();
    for commit in history.commits.iter().filter(|commit| moment.is_none_or(|moment| commit.at <= moment)) {
        let mut files = Vec::new();
        for change in &commit.changes {
            let id = match &change.kind {
                ChangeKind::Renamed(from) => alive.remove(from.as_str()),
                ChangeKind::Deleted => {
                    alive.remove(change.path.as_str());
                    continue;
                }
                ChangeKind::Added | ChangeKind::Modified => alive.get(change.path.as_str()).copied(),
            };
            let id = id.unwrap_or_else(|| {
                named += 1;
                named - 1
            });
            alive.insert(&change.path, id);
            files.push(id);
        }
        if commit.changes.len() <= MOST_FILES && !files.is_empty() {
            commits.push(files);
        }
    }
    let mut place: Vec<Option<u32>> = vec![None; named as usize];
    for (ix, path) in known.paths.iter().enumerate() {
        if let Some(id) = alive.get(path.as_str()) {
            place[*id as usize] = Some(ix as u32);
        }
    }

    let total = commits.len() as f32;
    let mut changes = vec![0u32; known.paths.len()];
    let mut together: HashMap<(u32, u32), u32> = HashMap::new();
    for files in commits {
        let mut files: Vec<u32> = files.into_iter().filter_map(|id| place[id as usize]).collect();
        files.sort_unstable();
        files.dedup();
        for (ix, a) in files.iter().enumerate() {
            changes[*a as usize] += 1;
            files[ix + 1..].iter().for_each(|b| *together.entry((*a, *b)).or_default() += 1);
        }
    }
    let strong: HashMap<(u32, u32), u32> = together
        .into_iter()
        .filter(|((a, b), together)| {
            let (a, b) = (changes[*a as usize] as f32, changes[*b as usize] as f32);
            let both = *together as f32;
            *together >= LEAST_TOGETHER && both / a.min(b) >= LEAST_SHARE && both * total / (a * b) >= LEAST_LIFT
        })
        .collect();

    let subjects = known.subjects();
    let hidden = |a: u32, b: u32| {
        if known.linked(a, b) {
            return false;
        }
        // A test follows its subject. What the subject is already tied to is no news for the test.
        let (of_a, of_b) = (subjects[a as usize].unwrap_or(a), subjects[b as usize].unwrap_or(b));
        let told = of_a == of_b || known.linked(of_a, of_b) || strong.contains_key(&ordered(of_a, of_b));
        (of_a, of_b) == (a, b) || !told
    };
    let mut pairs: Vec<Pair> = strong
        .iter()
        .filter(|((a, b), _)| hidden(*a, *b))
        .map(|((a, b), together)| {
            let count = |file: u32| changes[file as usize];
            let (a, b) = if count(*b) < count(*a) { (*b, *a) } else { (*a, *b) };
            Pair { a, b, together: *together, changes: (count(a), count(b)) }
        })
        .collect();
    pairs.sort_by(|x, y| y.strength().total_cmp(&x.strength()).then((x.a, x.b).cmp(&(y.a, y.b))));
    pairs
}

/// The file name, with its folder where the name alone says little or `beside` has the same one.
pub fn short_name(path: &str, beside: &str) -> String {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let vague = matches!(stem(name), "index" | "mod" | "lib" | "main" | "__init__" | "page" | "route");
    let same = path != beside && beside.rsplit('/').next() == Some(name);
    match folder.rsplit('/').next().filter(|folder| !folder.is_empty() && (vague || same)) {
        Some(folder) => format!("{folder}/{name}"),
        None => name.to_owned(),
    }
}

/// Which partners of the edited files were left alone, most surprising first, each partner once.
pub fn gaps(pairs: &[Pair], edited: &HashSet<u32>) -> Vec<Gap> {
    let mut gaps: Vec<Gap> = Vec::new();
    for (ix, pair) in pairs.iter().enumerate() {
        for (file, of) in [(pair.a, pair.changes.0), (pair.b, pair.changes.1)] {
            let Some(missing) = pair.other(file) else { continue };
            let often = pair.together as f32 >= WARN_SHARE * of as f32;
            if often && edited.contains(&file) && !edited.contains(&missing) {
                gaps.push(Gap { pair: ix, edited: file, missing, together: pair.together, of });
            }
        }
    }
    let share = |gap: &Gap| gap.together as f32 / gap.of.max(1) as f32;
    gaps.sort_by(|a, b| share(b).total_cmp(&share(a)).then(b.together.cmp(&a.together)));
    let mut seen = HashSet::new();
    gaps.retain(|gap| seen.insert(gap.missing));
    gaps
}

/// More pairs for the demo project, where the shared demo history has only two that neither end explains.
/// The first two each have an end the demo session edits.
const DEMO_PAIRS: [(&str, &str, usize); 6] = [
    ("src/auth/password-login.ts", "src/users/email-verification.ts", 16),
    ("src/mail/mailer.ts", "src/notifications/push-service.ts", 13),
    ("src/payments/refunds.ts", "src/bookings/booking-archive.ts", 12),
    ("src/berths/marina-map.ts", "src/search/facets.ts", 19),
    ("src/lib/config.ts", "scripts/rotate-keys.ts", 9),
    ("src/admin/audit-log.ts", "src/reports/export-csv.ts", 10),
];

/// The demo history with those pairs worked in, as commits of their own spread over the later months.
pub fn demo(history: &History) -> History {
    let mut commits = history.commits.clone();
    let end = commits.last().map_or(0.0, |commit| commit.at);
    let founded = |path: &str| {
        let has = |commit: &&Commit| commit.changes.iter().any(|change| change.path == path);
        history.commits.iter().find(has).map(|commit| commit.at)
    };
    for (a, b, times) in DEMO_PAIRS {
        let (Some(first), Some(second)) = (founded(a), founded(b)) else { continue };
        let start = first.max(second);
        commits.extend((0..times).map(|ix| {
            let line = |path: &str, added| FileChange {
                path: path.into(),
                kind: ChangeKind::Modified,
                added,
                removed: added / 2,
            };
            Commit {
                hash: format!("{a}{ix}"),
                at: start + (end - start) * (ix as f64 + 0.5) / times as f64,
                author: history.commits[ix % history.commits.len()].author.clone(),
                subject: format!("fix: keep {} and {} in step", stem(a), stem(b)),
                changes: vec![line(a, 4 + ix as u32 % 9), line(b, 3 + ix as u32 % 7)],
            }
        }));
    }
    commits.sort_by(|a, b| a.at.total_cmp(&b.at));
    History { commits }
}

fn ordered(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

/// The name of a file without endings and test marks.
fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    let name = name.split('.').next().unwrap_or(name);
    let name = name.strip_prefix("test_").unwrap_or(name);
    ["_test", "_tests", "-test"].iter().find_map(|mark| name.strip_suffix(mark)).unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: [&str; 7] = [
        "src/price.ts",
        "src/tax.ts",
        "src/cart.ts",
        "test/price.spec.ts",
        "CHANGELOG.md",
        "src/other.ts",
        "test/flow.spec.ts",
    ];

    fn known(links: &[(u32, u32)]) -> Known {
        Known { paths: FILES.map(str::to_owned).to_vec(), links: links.iter().map(|(a, b)| ordered(*a, *b)).collect() }
    }

    fn commit(paths: &[&str]) -> Commit {
        let change =
            |path: &&str| FileChange { path: (*path).into(), kind: ChangeKind::Modified, added: 1, removed: 0 };
        Commit { changes: paths.iter().map(change).collect(), ..Default::default() }
    }

    /// `count` commits of these files, among enough commits of others for chance to mean something.
    fn history(groups: &[(usize, &[&str])]) -> History {
        let groups = groups.iter().flat_map(|(count, paths)| std::iter::repeat_n(commit(paths), *count));
        History { commits: groups.chain(std::iter::repeat_n(commit(&["src/other.ts"]), 60)).collect() }
    }

    fn found(history: &History, known: &Known) -> Vec<(u32, u32, u32, u32)> {
        pairs(history, known, None).iter().map(|pair| (pair.a, pair.b, pair.together, pair.changes.0)).collect()
    }

    #[test]
    fn counts_changes_together_and_alone() {
        let history = history(&[(9, &["src/price.ts", "src/tax.ts"]), (1, &["src/tax.ts"]), (4, &["src/price.ts"])]);
        assert_eq!(found(&history, &known(&[])), [(1, 0, 9, 10)]);
    }

    #[test]
    fn a_use_in_either_direction_is_no_secret() {
        let history = history(&[(9, &["src/price.ts", "src/tax.ts"])]);
        assert!(found(&history, &known(&[(0, 1)])).is_empty());
        assert!(found(&history, &known(&[(1, 0)])).is_empty());
    }

    #[test]
    fn rare_weak_and_huge_ones_do_not_count() {
        let both: &[&str] = &["src/price.ts", "src/tax.ts"];
        assert!(found(&history(&[(3, both)]), &known(&[])).is_empty(), "too rare");
        let weak = history(&[(4, both), (6, &["src/price.ts"]), (6, &["src/tax.ts"])]);
        assert!(found(&weak, &known(&[])).is_empty(), "mostly apart");
        let mut many: Vec<String> = (0..40).map(|ix| format!("gen/{ix}.ts")).collect();
        many.extend(both.iter().map(|path| (*path).to_owned()));
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(found(&history(&[(9, &many)]), &known(&[])).is_empty(), "a sweep over everything");
    }

    #[test]
    fn a_file_in_every_commit_is_no_partner() {
        let mut history = history(&[(9, &["src/price.ts"])]);
        history.commits.iter_mut().for_each(|commit| commit.changes.extend(self::commit(&["CHANGELOG.md"]).changes));
        assert!(found(&history, &known(&[])).is_empty());
    }

    #[test]
    fn tests_do_not_repeat_what_their_subject_says() {
        let all = &["src/price.ts", "src/tax.ts", "test/price.spec.ts", "test/flow.spec.ts"];
        let found = found(&history(&[(9, all)]), &known(&[]));
        let ends: Vec<_> = found.iter().map(|pair| ordered(pair.0, pair.1)).collect();
        assert!(ends.contains(&(0, 1)), "{ends:?}");
        assert!(ends.contains(&(1, 6)), "a test without a subject stands for itself: {ends:?}");
        assert!(!ends.contains(&(0, 3)) && !ends.contains(&(1, 3)), "{ends:?}");
    }

    #[test]
    fn renames_keep_the_count_and_later_commits_wait() {
        let mut history = history(&[(5, &["src/old.ts", "src/tax.ts"])]);
        let mut moved = commit(&["src/price.ts", "src/tax.ts"]);
        moved.changes[0].kind = ChangeKind::Renamed("src/old.ts".into());
        history.commits.push(moved);
        history.commits.push(Commit { at: 100.0, ..commit(&["src/price.ts", "src/tax.ts"]) });
        assert_eq!(found(&history, &known(&[])), [(0, 1, 7, 7)]);
        assert_eq!(pairs(&history, &known(&[]), Some(50.0))[0].together, 6);
    }

    #[test]
    fn a_warning_needs_one_end_edited_and_the_other_not() {
        let pair = Pair { a: 1, b: 0, together: 9, changes: (10, 30) };
        let edited = |files: &[u32]| gaps(&[pair], &files.iter().copied().collect());
        assert_eq!(edited(&[1]), [Gap { pair: 0, edited: 1, missing: 0, together: 9, of: 10 }]);
        assert!(edited(&[0]).is_empty(), "the busy file mostly changes without the other");
        assert!(edited(&[0, 1]).is_empty() && edited(&[4]).is_empty());
    }

    #[test]
    fn vague_or_equal_names_carry_their_folder() {
        assert_eq!(short_name("src/auth/session.ts", "src/lib/ids.ts"), "session.ts");
        assert_eq!(short_name("src/auth/index.ts", "src/lib/ids.ts"), "auth/index.ts");
        assert_eq!(short_name("src/auth/types.ts", "src/lib/types.ts"), "auth/types.ts");
        assert_eq!(short_name("index.ts", ""), "index.ts");
    }

    #[test]
    fn the_demo_has_tunnels_and_a_partner_its_session_left_alone() {
        let seed = crate::demo::seed(0.0);
        let history = demo(&crate::lab::history::demo(&seed.files, 0.0));
        let atlas = Atlas::from_wire(seed.files, seed.nodes, seed.edges);
        let found = pairs(&history, &Known::new(&atlas), None);
        let name = |ix: u32| atlas.files[ix as usize].path.as_str();
        let names: Vec<_> =
            found.iter().map(|pair| (name(pair.a), name(pair.b), pair.together, pair.changes)).collect();
        let made = DEMO_PAIRS.map(|(a, b, _)| (a, b));
        let shared = [crate::lab::history::DEMO_PAIRS[0], crate::lab::history::DEMO_PAIRS[2]];
        for (a, b) in made.into_iter().chain(shared) {
            let known = names.iter().any(|(x, y, ..)| (*x, *y) == (a, b) || (*x, *y) == (b, a));
            assert!(known, "{a} and {b} in {names:#?}");
        }
        assert!(found.len() < 16, "{names:#?}");
        let edited = seed.diffs.iter().filter_map(|diff| atlas.find(&diff.file)).collect();
        let missing: Vec<_> = gaps(&found, &edited).iter().map(|gap| name(gap.missing)).collect();
        assert!(missing.contains(&"src/users/email-verification.ts"), "{missing:?}");
    }
}
