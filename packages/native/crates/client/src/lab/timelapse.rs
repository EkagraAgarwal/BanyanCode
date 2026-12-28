//! The git history folded into one lot per building, so any commit can be looked up without replaying the rest.

use std::collections::{BTreeSet, HashMap, VecDeque};

use super::history::{ChangeKind, History};
use crate::model::Millis;

const DAY: Millis = 86_400_000.0;
const MONTH: Millis = 30.0 * DAY;
const WEEK: Millis = 7.0 * DAY;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Growth {
    /// Every file that ever existed. A file renamed inside its folder keeps its lot.
    pub lots: Vec<Lot>,
    /// One per commit, oldest first.
    pub moments: Vec<Moment>,
    pub folders: Vec<String>,
    pub weeks: Vec<Week>,
    /// Commits per author, most first.
    pub authors: Vec<(String, u32)>,
    /// Lines of a long file. Only one file in fifty was ever longer, so a lock file does not flatten the rest.
    pub long: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lot {
    /// The last name it had.
    pub path: String,
    pub steps: Vec<Step>,
}

/// What one commit left of a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub commit: u32,
    pub alive: bool,
    pub lines: u32,
    pub author: u32,
    /// The name it had before this commit renamed it.
    pub was: Option<String>,
}

/// The whole project right after one commit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moment {
    /// Never smaller than the one before, though git dates sometimes are.
    pub at: Millis,
    pub files: u32,
    pub lines: u64,
    /// The folder changed most in the 30 days before, and how many file changes it had.
    pub busiest: Option<(u32, u32)>,
    /// The living file that went longest without a change.
    pub oldest: Option<u32>,
    /// Lots this commit changed.
    pub changed: Vec<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Week {
    pub from: Millis,
    pub added: u32,
    pub removed: u32,
}

impl Growth {
    pub fn new(history: &History) -> Self {
        let authors = authors(history);
        let author_ix: HashMap<&str, u32> =
            authors.iter().enumerate().map(|(ix, (name, _))| (name.as_str(), ix as u32)).collect();
        let mut growth = Self::default();
        let mut by_path: HashMap<String, u32> = HashMap::new();
        let mut folder_ix: HashMap<String, u32> = HashMap::new();
        // Living files by the commit that last changed them.
        let mut rest: BTreeSet<(u32, u32)> = BTreeSet::new();
        let mut recent: VecDeque<(Millis, u32)> = VecDeque::new();
        let mut busy: Vec<u32> = Vec::new();
        let (mut at, mut files, mut lines) = (0.0f64, 0u32, 0u64);
        for (ix, commit) in history.commits.iter().enumerate() {
            let ix = ix as u32;
            at = at.max(commit.at);
            let author = author_ix.get(commit.author.as_str()).copied().unwrap_or(0);
            let mut changed = Vec::new();
            // Two files can swap names in one commit, so every old name is given up first.
            let moved: Vec<Option<u32>> = commit
                .changes
                .iter()
                .map(|change| match &change.kind {
                    ChangeKind::Renamed(from) => by_path.remove(from),
                    _ => None,
                })
                .collect();
            for (change, moved) in commit.changes.iter().zip(moved) {
                let mut before = 0;
                let mut stays = None;
                let mut was = None;
                if let (ChangeKind::Renamed(from), Some(lot)) = (&change.kind, moved) {
                    before = growth.lots[lot as usize].now().map_or(0, |step| step.lines);
                    if folder(from) == folder(&change.path) {
                        (stays, was) = (Some(lot), Some(from.clone()));
                    } else {
                        by_path.entry(from.clone()).or_insert(lot);
                        let step = Step { commit: ix, alive: false, lines: 0, author, was: None };
                        growth.step(lot, step, &mut rest, &mut files, &mut lines);
                        changed.push(lot);
                    }
                }
                let lot = stays.or_else(|| by_path.get(&change.path).copied()).unwrap_or_else(|| {
                    growth.lots.push(Lot { path: change.path.clone(), steps: Vec::new() });
                    growth.lots.len() as u32 - 1
                });
                by_path.insert(change.path.clone(), lot);
                growth.lots[lot as usize].path.clone_from(&change.path);
                if moved.is_none() {
                    before = growth.lots[lot as usize].now().map_or(0, |step| step.lines);
                }
                let alive = change.kind != ChangeKind::Deleted;
                let have = if alive { before.saturating_add(change.added).saturating_sub(change.removed) } else { 0 };
                let step = Step { commit: ix, alive, lines: have, author, was };
                growth.step(lot, step, &mut rest, &mut files, &mut lines);
                changed.push(lot);
                let name = folder(&change.path);
                let folder = *folder_ix.entry(name.to_owned()).or_insert_with(|| {
                    growth.folders.push(name.to_owned());
                    busy.push(0);
                    busy.len() as u32 - 1
                });
                busy[folder as usize] += 1;
                recent.push_back((at, folder));
            }
            while let Some((_, folder)) = recent.pop_front_if(|(then, _)| at - *then > MONTH) {
                busy[folder as usize] -= 1;
            }
            let busiest = (0..busy.len()).max_by_key(|ix| (busy[*ix], std::cmp::Reverse(*ix)));
            changed.sort_unstable();
            changed.dedup();
            growth.moments.push(Moment {
                at,
                files,
                lines,
                busiest: busiest.map(|ix| (ix as u32, busy[ix])).filter(|(_, count)| *count > 0),
                oldest: rest.first().map(|(_, lot)| *lot),
                changed,
            });
        }
        let peak = |lot: &Lot| lot.steps.iter().map(|step| step.lines).max().unwrap_or(0);
        let mut peaks: Vec<u32> = growth.lots.iter().map(peak).collect();
        peaks.sort_unstable();
        growth.long = peaks.len().checked_sub(1 + peaks.len() / 50).map_or(0, |ix| peaks[ix]);
        growth.weeks = weeks(history, &growth.moments);
        growth.authors = authors;
        growth
    }

    fn step(&mut self, lot: u32, step: Step, rest: &mut BTreeSet<(u32, u32)>, files: &mut u32, lines: &mut u64) {
        let steps = &mut self.lots[lot as usize].steps;
        if let Some(last) = steps.last().filter(|last| last.alive) {
            rest.remove(&(last.commit, lot));
            *files -= 1;
            *lines -= u64::from(last.lines);
        }
        if step.alive {
            rest.insert((step.commit, lot));
            *files += 1;
            *lines += u64::from(step.lines);
        }
        if steps.last().is_some_and(|last| last.commit == step.commit) {
            steps.pop();
        }
        steps.push(step);
    }

    /// The last commit at or before a time.
    pub fn commit_at(&self, at: Millis) -> usize {
        self.moments.partition_point(|moment| moment.at <= at).saturating_sub(1)
    }
}

impl Lot {
    fn now(&self) -> Option<&Step> {
        self.steps.last().filter(|step| step.alive)
    }

    /// What the last change up to this commit left, or None when the file had not been added yet.
    pub fn at(&self, commit: usize) -> Option<&Step> {
        let known = self.steps.partition_point(|step| step.commit as usize <= commit);
        known.checked_sub(1).map(|ix| &self.steps[ix])
    }

    /// The name it had at this commit.
    pub fn name(&self, commit: usize) -> &str {
        let later = self.steps.partition_point(|step| step.commit as usize <= commit);
        self.steps[later..].iter().find_map(|step| step.was.as_deref()).unwrap_or(&self.path)
    }
}

pub fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn authors(history: &History) -> Vec<(String, u32)> {
    let mut counts: HashMap<&str, u32> = HashMap::new();
    history.commits.iter().for_each(|commit| *counts.entry(&commit.author).or_default() += 1);
    let mut authors: Vec<_> = counts.into_iter().map(|(name, count)| (name.to_owned(), count)).collect();
    authors.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    authors
}

fn weeks(history: &History, moments: &[Moment]) -> Vec<Week> {
    let (Some(first), Some(last)) = (moments.first(), moments.last()) else { return Vec::new() };
    // A commit without a date would stretch the strip to 1970.
    let count = (((last.at - first.at) / WEEK) as usize).min(5_000) + 1;
    let mut weeks: Vec<Week> =
        (0..count).map(|ix| Week { from: first.at + ix as f64 * WEEK, ..Default::default() }).collect();
    for (commit, moment) in history.commits.iter().zip(moments) {
        let week = &mut weeks[(((moment.at - first.at) / WEEK) as usize).min(count - 1)];
        for change in &commit.changes {
            week.added = week.added.saturating_add(change.added);
            week.removed = week.removed.saturating_add(change.removed);
        }
    }
    weeks
}

/// A date like "3 Mar 2026", in universal time.
pub fn date(at: Millis) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    // Counts from 1 March of the year 0, so a leap day comes last in its year.
    let days = (at / DAY).floor() as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let rest = day - (365 * year + year / 4 - year / 100);
    let month = (5 * rest + 2) / 153;
    let date = rest - (153 * month + 2) / 5 + 1;
    let year = era * 400 + year + i64::from(month >= 10);
    format!("{date} {} {year}", MONTHS[((month + 2) % 12) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::history::{Commit, FileChange};

    fn change(path: &str, kind: ChangeKind, added: u32, removed: u32) -> FileChange {
        FileChange { path: path.into(), kind, added, removed }
    }

    fn history(commits: Vec<(f64, &str, Vec<FileChange>)>) -> History {
        let commits = commits.into_iter().map(|(day, author, changes)| Commit {
            at: day * DAY,
            author: author.into(),
            changes,
            ..Default::default()
        });
        History { commits: commits.collect() }
    }

    fn small() -> History {
        use ChangeKind::*;
        history(vec![
            (1.0, "Ann", vec![change("src/a.ts", Added, 10, 0), change("src/b.ts", Added, 4, 0)]),
            (2.0, "Bo", vec![change("src/a2.ts", Renamed("src/a.ts".into()), 5, 1)]),
            (50.0, "Ann", vec![change("lib/b.ts", Renamed("src/b.ts".into()), 1, 0)]),
            (51.0, "Ann", vec![change("src/a2.ts", Deleted, 0, 14)]),
        ])
    }

    #[test]
    fn a_rename_keeps_its_lot_in_the_folder_and_moves_house_otherwise() {
        let growth = Growth::new(&small());
        let paths: Vec<_> = growth.lots.iter().map(|lot| lot.path.as_str()).collect();
        assert_eq!(paths, ["src/a2.ts", "src/b.ts", "lib/b.ts"]);
        assert_eq!((growth.lots[0].name(0), growth.lots[0].name(1)), ("src/a.ts", "src/a2.ts"));
        let lines = |lot: usize, commit: usize| growth.lots[lot].at(commit).filter(|s| s.alive).map(|s| s.lines);
        assert_eq!([lines(0, 0), lines(0, 2), lines(0, 3)], [Some(10), Some(14), None]);
        assert_eq!([lines(1, 1), lines(1, 2)], [Some(4), None]);
        assert_eq!([lines(2, 1), lines(2, 2)], [None, Some(5)]);
        assert!(growth.lots[0].at(3).is_some(), "a deleted file leaves its lot");
        assert!(growth.lots[2].at(1).is_none(), "a later file has none yet");
    }

    #[test]
    fn moments_say_what_is_true_right_after_the_commit() {
        let growth = Growth::new(&small());
        let facts: Vec<_> = growth.moments.iter().map(|moment| (moment.files, moment.lines)).collect();
        assert_eq!(facts, [(2, 14), (2, 18), (2, 19), (1, 5)]);
        assert_eq!(growth.moments[1].oldest, Some(1));
        assert_eq!(growth.moments[2].oldest, Some(0));
        let busiest =
            |commit: usize| growth.moments[commit].busiest.map(|(ix, n)| (growth.folders[ix as usize].as_str(), n));
        assert_eq!(busiest(1), Some(("src", 3)));
        assert_eq!(busiest(2), Some(("lib", 1)), "older changes no longer count");
        assert_eq!((growth.weeks.len(), growth.weeks[0].added, growth.weeks[7].removed), (8, 19, 14));
        assert_eq!(growth.authors[0], ("Ann".into(), 3));
        assert_eq!([0.0, 2.5, 50.0, 90.0].map(|day| growth.commit_at(day * DAY)), [0, 1, 2, 3]);
    }

    #[test]
    fn one_giant_does_not_set_the_scale() {
        let files =
            (0..100).map(|ix| change(&format!("{ix}.ts"), ChangeKind::Added, if ix == 7 { 90_000 } else { ix }, 0));
        assert_eq!(Growth::new(&history(vec![(1.0, "Ann", files.collect())])).long, 98);
        assert_eq!(Growth::new(&small()).long, 14);
        assert_eq!(Growth::new(&History::default()), Growth::default());
    }

    #[test]
    fn two_files_can_swap_names() {
        use ChangeKind::*;
        let growth = Growth::new(&history(vec![
            (1.0, "Ann", vec![change("a", Added, 1, 0), change("b", Added, 2, 0)]),
            (2.0, "Ann", vec![change("b", Renamed("a".into()), 0, 0), change("a", Renamed("b".into()), 0, 0)]),
        ]));
        let ends: Vec<_> = growth.lots.iter().map(|lot| (lot.path.as_str(), lot.steps[1].lines)).collect();
        assert_eq!(ends, [("b", 1), ("a", 2)]);
        assert_eq!(growth.moments[1].files, 2);
    }

    #[test]
    fn every_moment_matches_a_replay_of_the_history() {
        let seed = crate::demo::seed(0.0);
        let history = crate::lab::history::demo(&seed.files, 0.0);
        let growth = Growth::new(&history);
        for commit in (0..history.commits.len()).step_by(37).chain([history.commits.len() - 1]) {
            let records = history.records(commit + 1);
            let alive: HashMap<&str, u32> = growth
                .lots
                .iter()
                .filter_map(|lot| Some((lot.name(commit), lot.at(commit).filter(|step| step.alive)?.lines)))
                .collect();
            assert_eq!(alive.len(), records.len(), "commit {commit}");
            assert!(records.iter().all(|(path, record)| alive[path.as_str()] == record.lines));
            let moment = &growth.moments[commit];
            assert_eq!(moment.files as usize, records.len());
            assert_eq!(moment.lines, records.values().map(|record| u64::from(record.lines)).sum::<u64>());
        }
    }

    #[test]
    fn dates_are_right_around_leap_days() {
        let dates = [0.0, 951_782_400.0, 951_868_800.0, 1_767_139_200.0, 1_798_416_000.0].map(|at| date(at * 1000.0));
        assert_eq!(dates, ["1 Jan 1970", "29 Feb 2000", "1 Mar 2000", "31 Dec 2025", "28 Dec 2026"]);
    }
}
