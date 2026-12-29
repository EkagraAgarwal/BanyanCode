//! Which files keep getting touched across sessions, which of them change together, and which
//! lines did not last. Everything here counts what the sessions recorded; nothing is guessed.

use std::ops::Range;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use super::case::{Case, failure, field, touches};
use crate::model::*;

pub const DAY: Millis = 86_400_000.0;
/// A check counts against an edit when it starts within this time after it.
const SOON: Millis = 10.0 * 60_000.0;
/// Lines changed again within this time did not last.
const LASTED: Millis = 3.0 * DAY;
/// A session that changes more files than this is a sweep. It says nothing about pairs.
pub const SWEEP: usize = 40;
/// Below this many sessions a share would sound surer than it is.
pub const ENOUGH: usize = 5;
const LINES: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Read,
    Edit,
}

/// One read or change of one file.
#[derive(Clone, Debug, PartialEq)]
pub struct Visit {
    pub path: Arc<str>,
    /// The agent that did it.
    pub session: Id,
    pub at: Millis,
    /// When its result could first be seen.
    pub ready: Millis,
    pub act: Act,
    pub additions: u32,
    pub deletions: u32,
    /// The check that failed soon after this change: its call, and what it ran.
    pub failed: Option<(String, String)>,
    added: Vec<Box<str>>,
    removed: Vec<Box<str>>,
}

/// What one session did to files, worked out once per case.
#[derive(Clone, Debug, PartialEq)]
pub struct Trace {
    pub root: Id,
    pub title: String,
    pub project: String,
    /// Name of the project's folder.
    pub folder: String,
    pub updated: Millis,
    pub partial: bool,
    /// Oldest first.
    pub visits: Vec<Visit>,
}

impl Trace {
    /// None for a case without a lead.
    pub fn new(case: &Case) -> Option<Self> {
        let root = case.root()?;
        let mut names: FxHashSet<Arc<str>> = FxHashSet::default();
        let mut checks: Vec<(usize, Millis, bool, &ToolPart)> = Vec::new();
        let mut found: Vec<(usize, Visit)> = Vec::new();
        for call in case.calls() {
            let tool = call.tool;
            if !matches!(tool.state, ToolState::Completed { .. } | ToolState::Error { .. }) {
                continue;
            }
            let failed = failure(tool).is_some();
            if is_check(tool) {
                checks.push((call.record, tool.time.created, failed, tool));
                continue;
            }
            let act = match ToolKind::of(&tool.name) {
                ToolKind::Edit => Act::Edit,
                ToolKind::Read => Act::Read,
                _ => continue,
            };
            // A failed edit changed nothing and a failed read saw nothing.
            if failed {
                continue;
            }
            let info = &case.records[call.record].info;
            for touch in touches(tool, &info.location.directory) {
                if touch.path.is_empty() {
                    continue;
                }
                let path: Arc<str> = names.get(&*touch.path).cloned().unwrap_or_else(|| {
                    let path: Arc<str> = touch.path.as_str().into();
                    names.insert(path.clone());
                    path
                });
                let patch = if act == Act::Edit { touch.patch.as_deref().unwrap_or_default() } else { "" };
                let (added, removed) = changed_lines(patch);
                let visit = Visit {
                    path,
                    session: info.id.clone(),
                    at: tool.time.created,
                    ready: tool.time.completed.unwrap_or(tool.time.created),
                    act,
                    additions: touch.additions,
                    deletions: touch.deletions,
                    failed: None,
                    added,
                    removed,
                };
                found.push((call.record, visit));
            }
        }
        for (record, visit) in found.iter_mut().filter(|(_, visit)| visit.act == Act::Edit) {
            let after = |own: bool| {
                checks
                    .iter()
                    .find(|(by, at, ..)| (!own || by == record) && (visit.ready..=visit.ready + SOON).contains(at))
            };
            // The agent's own check says more than one another agent happened to run.
            if let Some((_, _, true, tool)) = after(true).or_else(|| after(false)) {
                visit.failed = Some((tool.id.clone(), ran(tool)));
            }
        }
        let info = &root.info;
        let directory = info.location.directory.as_str();
        let folder = directory.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or("No folder").to_owned();
        Some(Self {
            root: info.id.clone(),
            title: root.title().to_owned(),
            project: if info.project.is_empty() { directory.to_owned() } else { info.project.clone() },
            folder,
            updated: info.time.updated,
            partial: case.is_partial(),
            visits: found.into_iter().map(|(_, visit)| visit).collect(),
        })
    }

    /// Adds what an older copy of the same session knows and this one does not.
    pub fn with(mut self, older: &Self) -> Self {
        let key = |visit: &Visit| (visit.session.clone(), visit.at.to_bits(), visit.path.clone());
        let here: FxHashSet<_> = self.visits.iter().map(key).collect();
        self.visits.extend(older.visits.iter().filter(|visit| !here.contains(&key(visit))).cloned());
        self.visits.sort_by(|a, b| a.at.total_cmp(&b.at));
        self
    }

    fn changed(&self, folders: bool) -> FxHashSet<&str> {
        self.visits.iter().filter(|visit| visit.act == Act::Edit).map(|visit| place(&visit.path, folders)).collect()
    }
}

/// A type check, test, lint or build, whether the agent used a tool for it or a command.
pub fn is_check(tool: &ToolPart) -> bool {
    match ToolKind::of(&tool.name) {
        ToolKind::Verify => true,
        ToolKind::Shell => {
            const NAMES: &[&str] = &[
                "test",
                "tests",
                "check",
                "typecheck",
                "lint",
                "build",
                "tsc",
                "clippy",
                "pytest",
                "jest",
                "vitest",
                "eslint",
                "mypy",
                "ruff",
                "biome",
                "spec",
            ];
            let command = field(tool.state.input(), &["command", "code"]).unwrap_or_default().to_lowercase();
            // These take folders and files called "test" or "build", and `test -f` asks about a file.
            const OTHER: &[&str] = &[
                "cat", "cd", "cp", "echo", "find", "git", "grep", "head", "ls", "mkdir", "mv", "rg", "rm", "sed",
                "tail", "test",
            ];
            // Only the program and its first words: a path with "test" in it is no check.
            command.split(['&', ';', '|', '\n']).any(|part| {
                let program = part.split_whitespace().next().unwrap_or_default();
                !OTHER.contains(&program)
                    && part.split_whitespace().take(4).any(|word| {
                        let word = word.trim_start_matches('-');
                        word.split(':').any(|word| NAMES.contains(&word))
                    })
            })
        }
        _ => false,
    }
}

fn ran(tool: &ToolPart) -> String {
    let what = field(tool.state.input(), &["command", "code", "kind", "check"]).unwrap_or(&tool.name);
    what.lines().next().unwrap_or_default().to_owned()
}

/// The lines a diff adds and removes, without the ones that say nothing, such as a lone bracket.
fn changed_lines(patch: &str) -> (Vec<Box<str>>, Vec<Box<str>>) {
    let (mut added, mut removed): (Vec<Box<str>>, Vec<Box<str>>) = (Vec::new(), Vec::new());
    for line in patch.lines().filter(|line| !line.starts_with("+++") && !line.starts_with("---")) {
        let (list, text) = match (line.strip_prefix('+'), line.strip_prefix('-')) {
            (Some(text), _) => (&mut added, text.trim()),
            (_, Some(text)) => (&mut removed, text.trim()),
            _ => continue,
        };
        if list.len() < LINES && text.chars().filter(|c| c.is_alphanumeric()).nth(5).is_some() {
            list.push(text.into());
        }
    }
    // A line that only moved was not changed.
    let gone: FxHashSet<&str> = removed.iter().map(|line| &**line).collect();
    let moved: FxHashSet<String> =
        added.iter().map(|line| &**line).filter(|line| gone.contains(line)).map(str::to_owned).collect();
    added.retain(|line| !moved.contains(&**line));
    removed.retain(|line| !moved.contains(&**line));
    (added, removed)
}

/// The path itself, or the folder it is in.
fn place(path: &str, folders: bool) -> &str {
    if !folders {
        return path;
    }
    path.rsplit_once('/').map_or("(top folder)", |(folder, _)| folder)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub now: Millis,
    /// Local time minus UTC, so a column is the user's day.
    pub offset: Millis,
    pub columns: usize,
    /// Days per column.
    pub days: usize,
    pub folders: bool,
}

impl View {
    fn first_day(&self) -> f64 {
        let today = ((self.now + self.offset) / DAY).floor();
        today + 1.0 - (self.columns * self.days) as f64
    }

    fn column(&self, at: Millis) -> Option<usize> {
        let day = ((at + self.offset) / DAY).floor() - self.first_day();
        let column = (day.max(-1.0) / self.days as f64).floor();
        (column >= 0.0).then_some(column as usize).filter(|column| *column < self.columns)
    }

    /// Start of a column in epoch time.
    pub fn start(&self, column: usize) -> Millis {
        (self.first_day() + (column * self.days) as f64) * DAY - self.offset
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    pub edits: u32,
    pub reads: u32,
    pub failed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trend {
    Rising,
    Steady,
    Falling,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub path: String,
    /// Sessions that changed it, and sessions that only read it.
    pub changed_by: usize,
    pub read_by: usize,
    pub edits: u32,
    pub additions: u32,
    pub deletions: u32,
    /// Checks that failed soon after a change to it.
    pub failed: u32,
    /// Reads in sessions that then left it as it was.
    pub idle_reads: u32,
    pub cells: Vec<Cell>,
    pub last: Millis,
    /// None with too few changes to tell.
    pub trend: Option<Trend>,
}

/// Every file touched in the time shown, the busiest first.
pub fn heat(traces: &[Arc<Trace>], view: View) -> Vec<Spot> {
    let mut spots: FxHashMap<&str, Spot> = FxHashMap::default();
    for trace in traces {
        let shown: Vec<(usize, &Visit)> =
            trace.visits.iter().filter_map(|visit| Some((view.column(visit.at)?, visit))).collect();
        let changed: FxHashSet<&str> = shown
            .iter()
            .filter(|(_, visit)| visit.act == Act::Edit)
            .map(|(_, visit)| place(&visit.path, view.folders))
            .collect();
        let mut met: FxHashSet<&str> = FxHashSet::default();
        let mut failures: FxHashSet<(&str, &str)> = FxHashSet::default();
        for (column, visit) in shown {
            let path = place(&visit.path, view.folders);
            let spot = spots.entry(path).or_insert_with(|| Spot {
                path: path.to_owned(),
                changed_by: 0,
                read_by: 0,
                edits: 0,
                additions: 0,
                deletions: 0,
                failed: 0,
                idle_reads: 0,
                cells: vec![Cell::default(); view.columns],
                last: 0.0,
                trend: None,
            });
            let cell = &mut spot.cells[column];
            let changed = changed.contains(path);
            if met.insert(path) {
                *(if changed { &mut spot.changed_by } else { &mut spot.read_by }) += 1;
            }
            spot.last = spot.last.max(visit.at);
            match visit.act {
                Act::Read => {
                    cell.reads += 1;
                    spot.idle_reads += u32::from(!changed);
                }
                Act::Edit => {
                    cell.edits += 1;
                    spot.edits += 1;
                    spot.additions += visit.additions;
                    spot.deletions += visit.deletions;
                }
            }
            // Several changes before one failed check are one failure.
            if let Some((check, _)) = &visit.failed
                && failures.insert((path, check))
            {
                cell.failed += 1;
                spot.failed += 1;
            }
        }
    }
    let mut spots: Vec<Spot> = spots.into_values().collect();
    for spot in &mut spots {
        spot.trend = trend(&spot.cells);
    }
    spots.sort_by(|a, b| {
        let heat = |spot: &Spot| (spot.changed_by, spot.edits, spot.idle_reads);
        heat(b).cmp(&heat(a)).then_with(|| a.path.cmp(&b.path))
    });
    spots
}

/// Later half against earlier half.
fn trend(cells: &[Cell]) -> Option<Trend> {
    let edits = |cells: &[Cell]| cells.iter().map(|cell| cell.edits).sum::<u32>();
    let (early, late) = cells.split_at(cells.len() / 2);
    let (early, late) = (edits(early), edits(late));
    if early + late < ENOUGH as u32 {
        return None;
    }
    Some(match (early, late) {
        (early, late) if late >= early * 2 => Trend::Rising,
        (early, late) if early >= late * 2 => Trend::Falling,
        _ => Trend::Steady,
    })
}

/// 0 for nothing, then 1 to 4. Grows slower than the count, so one wild day does not hide the rest.
pub fn level(count: u32, most: u32) -> usize {
    if count == 0 || most == 0 {
        return 0;
    }
    ((f64::from(count) / f64::from(most)).sqrt() * 4.0).ceil().clamp(1.0, 4.0) as usize
}

/// One session's part in a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    pub trace: usize,
    /// Its visits of the file, oldest first.
    pub visits: Vec<usize>,
    pub edits: usize,
    pub additions: u32,
    pub deletions: u32,
}

/// The sessions that touched a file or folder, newest first.
pub fn stops(traces: &[Arc<Trace>], path: &str, folders: bool) -> Vec<Stop> {
    let last = |stop: &Stop| stop.visits.last().map_or(0.0, |&visit| traces[stop.trace].visits[visit].at);
    let mut stops: Vec<Stop> = traces
        .iter()
        .enumerate()
        .filter_map(|(ix, trace)| {
            let visits: Vec<usize> =
                (0..trace.visits.len()).filter(|&visit| place(&trace.visits[visit].path, folders) == path).collect();
            let edits = || visits.iter().map(|&visit| &trace.visits[visit]).filter(|visit| visit.act == Act::Edit);
            (!visits.is_empty()).then(|| Stop {
                trace: ix,
                edits: edits().count(),
                additions: edits().map(|visit| visit.additions).sum(),
                deletions: edits().map(|visit| visit.deletions).sum(),
                visits: visits.clone(),
            })
        })
        .collect();
    stops.sort_by(|a, b| last(b).total_cmp(&last(a)));
    stops
}

/// Two files that were changed in the same sessions more often than chance would have it.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub a: String,
    pub b: String,
    /// Sessions that changed both, and either.
    pub both: usize,
    pub a_total: usize,
    pub b_total: usize,
    /// The sessions with both, newest first.
    pub traces: Vec<usize>,
}

/// Pairs that hold in most sessions of the rarer file, the strongest first.
pub fn pairs(traces: &[Arc<Trace>], folders: bool) -> Vec<Pair> {
    let changed: Vec<FxHashSet<&str>> = traces.iter().map(|trace| trace.changed(folders)).collect();
    let useful = |changed: &&FxHashSet<&str>| !changed.is_empty() && changed.len() <= SWEEP;
    let sessions = changed.iter().filter(useful).count();
    let mut totals: FxHashMap<&str, usize> = FxHashMap::default();
    let mut together: FxHashMap<(&str, &str), Vec<usize>> = FxHashMap::default();
    for (ix, changed) in changed.iter().enumerate().filter(|(_, changed)| useful(changed)) {
        let mut paths: Vec<&str> = changed.iter().copied().collect();
        paths.sort_unstable();
        for (at, a) in paths.iter().enumerate() {
            *totals.entry(a).or_default() += 1;
            paths[at + 1..].iter().for_each(|b| together.entry((a, b)).or_default().push(ix));
        }
    }
    let mut pairs: Vec<Pair> = together
        .into_iter()
        .filter_map(|((a, b), mut at)| {
            let (both, a_total, b_total) = (at.len(), totals[a], totals[b]);
            let usual = both >= 2 && both * 2 > a_total.min(b_total) && both * sessions > a_total * b_total;
            at.sort_by(|a, b| traces[*b].updated.total_cmp(&traces[*a].updated));
            usual.then(|| Pair { a: a.to_owned(), b: b.to_owned(), both, a_total, b_total, traces: at })
        })
        .collect();
    let strength = |pair: &Pair| pair.both as f64 * pair.both as f64 / (pair.a_total * pair.b_total) as f64;
    pairs.sort_by(|a, b| {
        b.both.cmp(&a.both).then(strength(b).total_cmp(&strength(a))).then_with(|| (&a.a, &a.b).cmp(&(&b.a, &b.b)))
    });
    pairs
}

/// The open session changed one file and left alone another that usually goes with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Missing {
    pub changed: String,
    pub absent: String,
    /// Earlier sessions that changed `changed`, and how many of them changed `absent` too.
    pub both: usize,
    pub of: usize,
}

/// At most one line per file left out, the surest first.
pub fn missing(open: &Trace, traces: &[Arc<Trace>]) -> Vec<Missing> {
    let own = open.changed(false);
    let others: Vec<FxHashSet<&str>> = traces
        .iter()
        .filter(|trace| trace.root != open.root && trace.project == open.project)
        .map(|trace| trace.changed(false))
        .filter(|changed| !changed.is_empty() && changed.len() <= SWEEP)
        .collect();
    let mut totals: FxHashMap<&str, usize> = FxHashMap::default();
    others.iter().flatten().for_each(|path| *totals.entry(path).or_default() += 1);
    let mut found: Vec<Missing> = Vec::new();
    for changed in &own {
        let with: Vec<_> = others.iter().filter(|other| other.contains(changed)).collect();
        let mut beside: FxHashMap<&str, usize> = FxHashMap::default();
        with.iter().flat_map(|other| other.iter()).for_each(|path| *beside.entry(path).or_default() += 1);
        for (absent, both) in beside.into_iter().filter(|(path, _)| !own.contains(path)) {
            // A file that every session changes goes with everything, and so says nothing.
            if both >= 2 && both * 3 >= with.len() * 2 && both * others.len() > with.len() * totals[absent] {
                let (changed, absent) = ((*changed).to_owned(), absent.to_owned());
                found.push(Missing { changed, absent, both, of: with.len() });
            }
        }
    }
    let sure = |one: &Missing| (one.both as f64 / one.of as f64, one.both);
    found.sort_by(|a, b| {
        let ((a_share, a_both), (b_share, b_both)) = (sure(a), sure(b));
        b_both
            .cmp(&a_both)
            .then(b_share.total_cmp(&a_share))
            .then_with(|| (&a.absent, &a.changed).cmp(&(&b.absent, &b.changed)))
    });
    let mut named = FxHashSet::default();
    found.retain(|one| named.insert(one.absent.clone()));
    found
}

/// Lines one session wrote and a later one changed or removed within three days.
#[derive(Clone, Debug, PartialEq)]
pub struct Rewrite {
    pub path: String,
    pub lines: usize,
    /// One of the lines, as it was first written.
    pub sample: String,
    /// Trace and visit that wrote them, and that changed them first.
    pub before: (usize, usize),
    pub after: (usize, usize),
    pub gap: Millis,
}

/// Newest first. Lines are matched by their text, so a line that merely moved does not count.
pub fn rewrites(traces: &[Arc<Trace>]) -> Vec<Rewrite> {
    let mut edits: FxHashMap<(&str, &str), Vec<(usize, usize)>> = FxHashMap::default();
    for (ix, trace) in traces.iter().enumerate() {
        for (at, visit) in trace.visits.iter().enumerate().filter(|(_, visit)| visit.act == Act::Edit) {
            edits.entry((&trace.project, &visit.path)).or_default().push((ix, at));
        }
    }
    let visit = |(trace, visit): (usize, usize)| &traces[trace].visits[visit];
    let mut found: Vec<Rewrite> = Vec::new();
    for ((_, path), mut edits) in edits {
        edits.sort_by(|a, b| visit(*a).at.total_cmp(&visit(*b).at));
        let mut written: FxHashMap<&str, (usize, usize)> = FxHashMap::default();
        let mut here: Vec<Rewrite> = Vec::new();
        for at in edits {
            let edit = visit(at);
            for line in &edit.removed {
                let Some(before) = written.remove(&**line) else { continue };
                let gap = edit.at - visit(before).at;
                if before.0 == at.0 || gap > LASTED {
                    continue;
                }
                match here.iter_mut().find(|one| (one.before.0, one.after.0) == (before.0, at.0)) {
                    Some(known) => known.lines += 1,
                    None => here.push(Rewrite {
                        path: path.to_owned(),
                        lines: 1,
                        sample: line.to_string(),
                        before,
                        after: at,
                        gap,
                    }),
                }
            }
            written.extend(edit.added.iter().map(|line| (&**line, at)));
        }
        found.extend(here);
    }
    found.sort_by(|a, b| visit(b.after).at.total_cmp(&visit(a.after).at).then_with(|| a.path.cmp(&b.path)));
    found
}

/// "3 of 4 sessions", with a share only when there are enough sessions for one.
pub fn share(part: usize, whole: usize) -> String {
    let sessions = if whole == 1 { "session" } else { "sessions" };
    if whole < ENOUGH {
        return format!("{part} of {whole} {sessions}");
    }
    format!("{part} of {whole} {sessions}, {:.0}%", part as f64 / whole as f64 * 100.0)
}

/// Columns whose start is worth a label, about every `every` columns, counted back from today.
pub fn labels(columns: usize, every: usize) -> impl Iterator<Item = Range<usize>> {
    let every = every.max(1);
    let first = columns % every;
    (first > 0).then_some(0..first).into_iter().chain((first..columns).step_by(every).map(move |at| at..at + every))
}

/// Day and month of a moment, for labels: (24, 12).
pub fn day_and_month(at: Millis, offset: Millis) -> (u32, u32) {
    // Counted in years that start in March, so the leap day comes last.
    let days = ((at + offset) / DAY).floor() as i64 + 719_468;
    let of_era = days.rem_euclid(146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    (day as u32, if month < 10 { month + 3 } else { month - 9 } as u32)
}
