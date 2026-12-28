//! Finds blocks of removed lines that come back as added lines somewhere else in the change.

use std::collections::{HashMap, HashSet};

use super::words::{Bag, blank};
use super::{At, Block, Class, Group, Names, Reader, Reading, Span, telling};
use crate::change::LineKind;

/// A block needs this many equal lines that are not empty.
const LINES: usize = 3;
/// And this many letters and digits in them, so a few closing brackets are not a move.
const LETTERS: usize = 20;
/// A line that comes back more often than this does not start a block.
const OFTEN: usize = 24;
/// Lines that may have changed in a row inside a block.
const EDITS: usize = 3;
/// An edited line inside a block shares at least this much with what it was.
const EDITED: f32 = 0.45;
/// Steps allowed for looking at every place a line could have gone.
const WORK: usize = 4_000_000;

/// All open lines of one side, in order.
struct Side {
    at: Vec<At>,
    /// The line without indentation, as a number.
    name: Vec<u32>,
    /// Lines with the same number stand together.
    run: Vec<usize>,
    empty: Vec<bool>,
    letters: Vec<usize>,
    telling: Vec<bool>,
    taken: Vec<bool>,
}

impl Side {
    fn new(reader: &Reader, lines: impl Iterator<Item = (usize, At)>, names: &mut Names) -> Self {
        let mut side = Side {
            at: Vec::new(),
            name: Vec::new(),
            run: Vec::new(),
            empty: Vec::new(),
            letters: Vec::new(),
            telling: Vec::new(),
            taken: Vec::new(),
        };
        for (run, at) in lines {
            let text = reader.text(at);
            side.at.push(at);
            side.name.push(names.of(text.trim().to_owned()));
            side.run.push(run);
            side.empty.push(blank(text));
            side.letters.push(text.chars().filter(|c| c.is_alphanumeric()).count());
            side.telling.push(telling(text));
            side.taken.push(reader.found.at(at).class != Class::Context);
        }
        side
    }

    /// Whether the line exists, is still open and stands together with `with`.
    fn open(&self, ix: usize, with: usize) -> bool {
        self.run.get(ix).is_some_and(|run| *run == self.run[with]) && !self.taken[ix]
    }
}

/// Equal lines on both sides, from `old` and `new` on.
#[derive(Clone, Copy)]
struct Run {
    old: usize,
    new: usize,
    len: usize,
}

pub(super) fn find(reader: &mut Reader, groups: &[Group]) {
    let mut names = Names::default();
    let lines = |pick: fn(&Group) -> &Vec<At>| {
        groups.iter().enumerate().flat_map(move |(run, group)| pick(group).iter().map(move |&at| (run, at)))
    };
    let mut old = Side::new(reader, lines(|group| &group.old), &mut names);
    let mut new = Side::new(reader, lines(|group| &group.new), &mut names);
    let mut runs = equal_runs(&old, &new);
    let weight = |run: &Run| (run.old..run.old + run.len).map(|ix| old.letters[ix]).sum::<usize>();
    // The longest first, and between equals the one closest to home.
    runs.sort_by_cached_key(|run| {
        let (from, to) = (old.at[run.old], new.at[run.new]);
        (std::cmp::Reverse(weight(run)), from.file != to.file, run.old, run.new)
    });
    for run in runs {
        take(reader, &mut old, &mut new, run);
    }
}

/// Every stretch of equal lines, as long as it goes.
fn equal_runs(old: &Side, new: &Side) -> Vec<Run> {
    let mut places: HashMap<u32, Vec<usize>> = HashMap::new();
    for ix in (0..new.at.len()).filter(|&ix| new.telling[ix] && !new.taken[ix]) {
        places.entry(new.name[ix]).or_default().push(ix);
    }
    let mut seen = HashSet::new();
    let mut runs = Vec::new();
    let mut work = 0;
    for from in (0..old.at.len()).filter(|&ix| old.telling[ix] && !old.taken[ix]) {
        let Some(to) = places.get(&old.name[from]).filter(|to| to.len() <= OFTEN) else { continue };
        for &to in to {
            let equal = |a: usize, b: usize| old.open(a, from) && new.open(b, to) && old.name[a] == new.name[b];
            let mut back = 0;
            while back < from && back < to && equal(from - back - 1, to - back - 1) {
                back += 1;
            }
            work += back + 1;
            if work > WORK {
                return runs;
            }
            let (start, target) = (from - back, to - back);
            if !seen.insert((start, target)) {
                continue;
            }
            let mut len = back + 1;
            while equal(start + len, target + len) {
                len += 1;
            }
            work += len;
            runs.push(Run { old: start, new: target, len });
        }
    }
    runs
}

/// One step of a block: a pair, or a line only one side has.
type Step = (Option<usize>, Option<usize>);

fn take(reader: &mut Reader, old: &mut Side, new: &mut Side, run: Run) {
    let free = |ix: &usize| !old.taken[run.old + ix] && !new.taken[run.new + ix];
    // A longer block may have taken some of these lines.
    let Some(from) = (0..run.len).find(free) else { return };
    let len = (from..run.len).take_while(free).count();
    let mut steps: Vec<Step> = (from..from + len).map(|ix| (Some(run.old + ix), Some(run.new + ix))).collect();
    grow(reader, old, new, &mut steps, true);
    grow(reader, old, new, &mut steps, false);
    while steps.first().is_some_and(|step| lone_empty(old, new, *step)) {
        steps.remove(0);
    }
    while steps.last().is_some_and(|step| lone_empty(old, new, *step)) {
        steps.pop();
    }
    let same = |step: &Step| matches!(step, (Some(a), Some(b)) if old.name[*a] == new.name[*b]);
    let equal: Vec<usize> = steps.iter().filter(|step| same(step)).filter_map(|step| step.0).collect();
    let said = equal.iter().filter(|&&ix| !old.empty[ix]).count();
    let letters: usize = equal.iter().map(|&ix| old.letters[ix]).sum();
    if said < LINES || letters < LETTERS || equal.len() * 2 < steps.len() {
        return;
    }
    let block = reader.found.blocks.len();
    let mut edited = 0;
    for step in &steps {
        match *step {
            (Some(a), Some(b)) => {
                let class = if same(step) {
                    Class::Moved
                } else if reader.same_form(old.at[a], new.at[b]) {
                    Class::Spacing
                } else {
                    edited += 2;
                    Class::Edit
                };
                reader.pair(old.at[a], new.at[b], class, Some(block));
            }
            (a, b) => {
                let Some(at) = a.map(|ix| old.at[ix]).or(b.map(|ix| new.at[ix])) else { continue };
                let class = if blank(reader.text(at)) { Class::Spacing } else { Class::Edit };
                edited += usize::from(class == Class::Edit);
                reader.set(at, Reading { class, pair: None, block: Some(block) });
            }
        }
    }
    let from = span(reader, steps.iter().filter_map(|step| step.0).map(|ix| old.at[ix]), LineKind::Removed);
    let to = span(reader, steps.iter().filter_map(|step| step.1).map(|ix| new.at[ix]), LineKind::Added);
    for step in steps {
        step.0.into_iter().for_each(|ix| old.taken[ix] = true);
        step.1.into_iter().for_each(|ix| new.taken[ix] = true);
    }
    reader.found.blocks.push(Block { from, to, same: equal.len(), edited });
}

fn lone_empty(old: &Side, new: &Side, step: Step) -> bool {
    match step {
        (Some(ix), None) => old.empty[ix],
        (None, Some(ix)) => new.empty[ix],
        _ => false,
    }
}

fn span(reader: &Reader, lines: impl Iterator<Item = At>, kind: LineKind) -> Span {
    let mut span = Span { file: 0, start: u32::MAX, end: 0 };
    for at in lines {
        let Some(line) = super::line(reader.files, at) else { continue };
        let number = if kind == LineKind::Removed { line.old } else { line.new };
        let Some(number) = number else { continue };
        span = Span { file: at.file, start: span.start.min(number), end: span.end.max(number) };
    }
    span
}

/// Follows a block past a few edited lines, down or up.
fn grow(reader: &Reader, old: &Side, new: &Side, steps: &mut Vec<Step>, down: bool) {
    loop {
        let ends = |pick: fn(&Step) -> Option<usize>| {
            let mut found = steps.iter().filter_map(pick);
            if down { found.next_back() } else { found.next() }
        };
        let (Some(a), Some(b)) = (ends(|step| step.0), ends(|step| step.1)) else { return };
        let away = |from: usize, by: usize| if down { from.checked_add(by) } else { from.checked_sub(by) };
        let line_a = |by: usize| away(a, by).filter(|&ix| old.open(ix, a));
        let line_b = |by: usize| away(b, by).filter(|&ix| new.open(ix, b));
        let equal =
            |x: usize, y: usize| matches!((line_a(x), line_b(y)), (Some(x), Some(y)) if old.name[x] == new.name[y]);
        let alike = |x: usize, y: usize| {
            let (Some(x), Some(y)) = (line_a(x), line_b(y)) else { return false };
            Bag::of(reader.text(old.at[x])).alike(&Bag::of(reader.text(new.at[y]))) >= EDITED
        };
        let mut gaps: Vec<(usize, usize)> =
            (0..=EDITS).flat_map(|x| (0..=EDITS).map(move |y| (x, y))).filter(|gap| *gap != (0, 0)).collect();
        gaps.sort_by_key(|(x, y)| (x + y, x.abs_diff(*y)));
        let goes_on = |&(x, y): &(usize, usize)| {
            let whole = (1..=x).all(|by| line_a(by).is_some()) && (1..=y).all(|by| line_b(by).is_some());
            if !whole || !equal(x + 1, y + 1) {
                return false;
            }
            let landed = line_a(x + 1).is_some_and(|ix| old.telling[ix]) || equal(x + 2, y + 2);
            let edited = x == y && (1..=x).all(|by| alike(by, by));
            edited || landed
        };
        let found = gaps.iter().find(|gap| goes_on(gap)).copied();
        // The last line of a block can be the edited one, and then nothing equal follows.
        let (gap, on) = match found {
            Some(gap) => (gap, true),
            None if alike(1, 1) => ((1, 1), false),
            None => return,
        };
        let mut next: Vec<Step> = (1..=gap.0.max(gap.1))
            .map(|by| (line_a(by).filter(|_| by <= gap.0), line_b(by).filter(|_| by <= gap.1)))
            .collect();
        if gap.0 != gap.1 {
            // Lines that do not correspond stand on their own.
            let olds = next.iter().filter_map(|step| step.0).map(|ix| (Some(ix), None));
            let news = next.iter().filter_map(|step| step.1).map(|ix| (None, Some(ix)));
            next = olds.chain(news).collect();
        }
        if on {
            let mut by = 1;
            while equal(gap.0 + by, gap.1 + by) {
                next.push((line_a(gap.0 + by), line_b(gap.1 + by)));
                by += 1;
            }
        }
        if down {
            steps.extend(next);
        } else {
            next.reverse();
            steps.splice(0..0, next);
        }
        if !on {
            return;
        }
    }
}
