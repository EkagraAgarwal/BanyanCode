//! Time-machine model: a whole session as lanes of marks on a squeezed
//! timeline that can be scrubbed, searched and played back.
//!
//! Conventions used throughout:
//! - Times are epoch milliseconds. A mark covers the half-open interval
//!   `[start, end)`; a zero-duration mark covers exactly its instant. A
//!   mark with `end == None` is still running and covers everything from
//!   its start onward.
//! - `LaneInput.parent` and `MarkInput.lane` are indices into the input
//!   slices given to [`Timeline::build`]. Output `Lane.parent` and
//!   `Mark.lane` are indices into the built timeline's `lanes`.
//! - [`Timeline::extend`] is the live path, so its `mark.lane` is an
//!   index into the already-built `Timeline.lanes`.
//! - Idle stretches longer than 20 s with no mark are squeezed to a
//!   fixed short share of the strip, so an overnight pause stays
//!   readable next to seconds of work.
//! - All functions are total: NaN, infinite and out-of-order times are
//!   sanitised instead of panicking.

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap};

pub type Millis = f64;

/// Longest idle stretch (with no mark in any lane) shown at full scale.
const GAP_THRESHOLD_MS: Millis = 20_000.0;
/// Share of the whole strip given to one squeezed gap when there are few.
const GAP_SHARE: f64 = 0.02;
/// Together squeezed gaps never take more than this share of the strip.
const GAP_SHARE_MAX: f64 = 0.5;
/// A zero-duration mark counts as this much activity in [`Timeline::density`].
const ZERO_MARK_MS: Millis = 1_000.0;
/// Minimum distance between tick labels, in pixels.
const TICK_MIN_PX: f64 = 70.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MarkKind {
    Prompt,
    Thinking,
    Writing,
    Read,
    Search,
    Edit,
    Shell,
    Verify,
    Web,
    Agent,
    Permission,
    Compaction,
    Error,
    Finished,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MarkInput {
    pub lane: u32,
    pub kind: MarkKind,
    pub start: Millis,
    pub end: Option<Millis>,
    pub label: String,
    pub key: String,
    pub lines_added: u32,
    pub lines_removed: u32,
    pub failed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LaneInput {
    pub id: String,
    pub title: String,
    pub parent: Option<u32>,
    pub started: Millis,
    pub ended: Option<Millis>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub lane: u32,
    pub row: u32,
    pub kind: MarkKind,
    pub start: Millis,
    pub end: Option<Millis>,
    pub label: String,
    pub key: String,
    pub lines_added: u32,
    pub lines_removed: u32,
    pub failed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    pub id: String,
    pub title: String,
    pub parent: Option<u32>,
    pub depth: u32,
    pub order: u32,
    pub started: Millis,
    pub ended: Option<Millis>,
    pub rows: u32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap {
    pub from: Millis,
    pub to: Millis,
    pub x0: f32,
    pub x1: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moment {
    pub active: Vec<u32>,
    pub last: Option<u32>,
    pub lanes_alive: Vec<u32>,
    pub added: u32,
    pub removed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub lane: u32,
    pub row: u32,
    pub kind: MarkKind,
    pub x0: f32,
    pub x1: f32,
    pub count: u32,
    pub failed: bool,
    pub mark: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tick {
    pub x: f32,
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Segment {
    t0: Millis,
    t1: Millis,
    x0: f64,
    x1: f64,
    dx_dt: f64,
    dt_dx: f64,
    squeezed: bool,
}
/// Maps time to x in 0..1. Built by [`Timeline`]; rebuilt whenever the
/// marks change, in the same pass that builds the search index below
/// (prefix line sums and a max-end segment tree), so every timeline
/// mutation stays consistent without extra fields on `Timeline`.
#[derive(Clone, Debug, PartialEq)]
pub struct Scale {
    segments: Vec<Segment>,
    gaps: Vec<Gap>,
    start: Millis,
    end: Millis,
    prefix_added: Vec<u64>,
    prefix_removed: Vec<u64>,
    segtree: Vec<Millis>,
    seg_size: usize,
}

impl Scale {
    pub fn to_x(&self, at: Millis) -> f32 {
        if self.end <= self.start || self.segments.is_empty() {
            return 0.0;
        }
        if !at.is_finite() {
            return if at == f64::INFINITY { 1.0 } else { 0.0 };
        }
        if at <= self.start {
            return 0.0;
        }
        if at >= self.end {
            return 1.0;
        }
        let idx = self.segments.partition_point(|seg| seg.t1 <= at);
        let Some(seg) = self.segments.get(idx) else { return 1.0 };
        if seg.t1 <= seg.t0 {
            return (seg.x0 as f32).clamp(0.0, 1.0);
        }
        let x = seg.x0 + (at - seg.t0) * seg.dx_dt;
        (x as f32).clamp(0.0, 1.0)
    }
    /// `to_x` for callers walking times in increasing order: the hint
    /// segment only moves forward, avoiding a fresh binary search
    /// (and its cache misses over many segments) per mark.
    #[inline]
    fn to_x_hint(&self, at: Millis, hint: &mut usize) -> f32 {
        if self.end <= self.start || self.segments.is_empty() {
            return 0.0;
        }
        if !at.is_finite() {
            return if at == f64::INFINITY { 1.0 } else { 0.0 };
        }
        if at <= self.start {
            return 0.0;
        }
        if at >= self.end {
            return 1.0;
        }
        let last = self.segments.len() - 1;
        if *hint > last {
            *hint = last;
        }
        if self.segments[*hint].t0 > at {
            *hint = self.segments.partition_point(|seg| seg.t1 <= at);
            if *hint > last {
                return 1.0;
            }
        }
        while *hint < last && self.segments[*hint].t1 <= at {
            *hint += 1;
        }
        let seg = &self.segments[*hint];
        (seg.x0 + (at - seg.t0) * seg.dx_dt).clamp(0.0, 1.0) as f32
    }
    pub fn to_time(&self, x: f32) -> Millis {
        if self.end <= self.start || self.segments.is_empty() {
            return self.start;
        }
        if !x.is_finite() {
            return if x == f32::INFINITY { self.end } else { self.start };
        }
        let xc = x.clamp(0.0, 1.0) as f64;
        if xc <= 0.0 {
            return self.start;
        }
        if xc >= 1.0 {
            return self.end;
        }
        let idx = self.segments.partition_point(|seg| seg.x1 <= xc);
        let Some(seg) = self.segments.get(idx) else { return self.end };
        if seg.x1 <= seg.x0 {
            return seg.t0.clamp(self.start, self.end);
        }
        let t = seg.t0 + (xc - seg.x0) * seg.dt_dx;
        t.clamp(self.start, self.end)
    }

    pub fn gaps(&self) -> &[Gap] {
        &self.gaps
    }
}

fn clean_time(t: Millis, fallback: Millis) -> Millis {
    if t.is_finite() { t } else { fallback }
}

fn next_up(x: Millis) -> Millis {
    if !x.is_finite() || x == f64::INFINITY {
        return x;
    }
    if x >= 0.0 { f64::from_bits(x.to_bits().wrapping_add(1)) } else { f64::from_bits(x.to_bits().wrapping_sub(1)) }
}
/// Marks sort by start only; the sort is stable, so marks sharing a
/// start keep their input order (and `extend` inserts after equals,
/// matching a rebuild from the same stream).
fn mark_cmp(a: &Mark, b: &Mark) -> Ordering {
    a.start.total_cmp(&b.start)
}

#[inline]
fn eff_end(start: Millis, end: Option<Millis>, tl_end: Millis) -> Millis {
    end.unwrap_or(tl_end).max(start)
}

/// End used only for "is it active at t" tests: running marks never end,
/// a zero-duration mark ends just after its instant.
fn active_end(mark: &Mark) -> Millis {
    match mark.end {
        None => f64::INFINITY,
        Some(e) if e > mark.start => e,
        Some(_) => next_up(mark.start),
    }
}

fn normalize_mark(input: MarkInput, lane: u32, now: Millis) -> Mark {
    let start = clean_time(input.start, now);
    let end = input.end.map(|e| clean_time(e, start).max(start));
    Mark {
        lane,
        row: 0,
        kind: input.kind,
        start,
        end,
        label: input.label,
        key: input.key,
        lines_added: input.lines_added,
        lines_removed: input.lines_removed,
        failed: input.failed,
    }
}
fn collect_visit(
    scale: &Scale,
    node: usize,
    lo: usize,
    hi: usize,
    limit: usize,
    threshold: Millis,
    out: &mut Vec<u32>,
) {
    // partial_cmp, not `<=`: a NaN threshold must prune, not traverse.
    if lo >= limit || scale.segtree[node].partial_cmp(&threshold) != Some(Ordering::Greater) {
        return;
    }
    if hi - lo <= 1 {
        if lo < scale.prefix_added.len().saturating_sub(1) {
            out.push(lo as u32);
        }
        return;
    }
    let mid = lo + (hi - lo) / 2;
    collect_visit(scale, node * 2, lo, mid, limit, threshold, out);
    collect_visit(scale, node * 2 + 1, mid, hi, limit, threshold, out);
}

/// Indices below `limit`, in order, whose active end is after `threshold`.
fn collect_above(scale: &Scale, limit: usize, threshold: Millis, out: &mut Vec<u32>) {
    if limit == 0 || scale.seg_size == 0 {
        return;
    }
    let n = scale.prefix_added.len().saturating_sub(1);
    collect_visit(scale, 1, 0, scale.seg_size, limit.min(n), threshold, out);
}

impl Scale {
    fn from_marks(start: Millis, end: Millis, marks: &[Mark]) -> Scale {
        let start = clean_time(start, 0.0);
        let end = clean_time(end, start).max(start);
        Scale::build_pieces(start, end, marks)
    }
    fn build_pieces(start: Millis, end: Millis, marks: &[Mark]) -> Scale {
        // Merge mark coverage; idle pieces between busy pieces are gaps.
        let mut busy: Vec<(Millis, Millis)> = Vec::new();
        for mark in marks {
            let s = mark.start.clamp(start, end);
            let e = eff_end(mark.start, mark.end, end).clamp(start, end).max(s);
            match busy.last_mut() {
                Some(last) if s <= last.1 => {
                    if e > last.1 {
                        last.1 = e;
                    }
                }
                _ => busy.push((s, e)),
            }
        }
        let mut pieces: Vec<(Millis, Millis, bool)> = Vec::new();
        let mut cur = start;
        for (bs, be) in busy {
            if bs > cur {
                pieces.push((cur, bs, bs - cur > GAP_THRESHOLD_MS && !marks.is_empty()));
            }
            if be > bs {
                pieces.push((bs, be, false));
            }
            cur = cur.max(be);
        }
        if cur < end {
            pieces.push((cur, end, end - cur > GAP_THRESHOLD_MS && !marks.is_empty()));
        }
        let plain: Millis = pieces.iter().filter(|p| !p.2).map(|p| p.1 - p.0).sum();
        let n_gaps = pieces.iter().filter(|p| p.2).count();
        let gap_each = if n_gaps == 0 {
            0.0
        } else if plain > 0.0 {
            (GAP_SHARE * n_gaps as f64).min(GAP_SHARE_MAX) / n_gaps as f64
        } else {
            1.0 / n_gaps as f64
        };
        let plain_share = if plain > 0.0 { 1.0 - gap_each * n_gaps as f64 } else { 0.0 };
        let mut segments = Vec::with_capacity(pieces.len());
        let mut gaps = Vec::new();
        let mut x = 0.0f64;
        let last_idx = pieces.len().saturating_sub(1);
        for (i, (t0, t1, squeezed)) in pieces.iter().enumerate() {
            let width = if *squeezed {
                gap_each
            } else if plain > 0.0 {
                plain_share * (t1 - t0) / plain
            } else {
                0.0
            };
            let x1 = if i == last_idx { 1.0 } else { x + width };
            let (dt, dx) = (*t1 - *t0, x1 - x);
            segments.push(Segment {
                t0: *t0,
                t1: *t1,
                x0: x,
                x1,
                dx_dt: if dt > 0.0 { dx / dt } else { 0.0 },
                dt_dx: if dx > 0.0 { dt / dx } else { 0.0 },
                squeezed: *squeezed,
            });
            if *squeezed {
                gaps.push(Gap { from: *t0, to: *t1, x0: x as f32, x1: x1 as f32 });
            }
            x = x1;
        }
        let mut prefix_added = Vec::with_capacity(marks.len() + 1);
        let mut prefix_removed = Vec::with_capacity(marks.len() + 1);
        let (mut added, mut removed) = (0u64, 0u64);
        prefix_added.push(0);
        prefix_removed.push(0);
        for mark in marks {
            added = added.saturating_add(u64::from(mark.lines_added));
            removed = removed.saturating_add(u64::from(mark.lines_removed));
            prefix_added.push(added);
            prefix_removed.push(removed);
        }
        let seg_size = marks.len().max(1).next_power_of_two();
        let mut segtree = vec![f64::NEG_INFINITY; 2 * seg_size];
        for (i, mark) in marks.iter().enumerate() {
            segtree[seg_size + i] = active_end(mark);
        }
        for i in (1..seg_size).rev() {
            segtree[i] = segtree[2 * i].max(segtree[2 * i + 1]);
        }
        Scale { segments, gaps, start, end, prefix_added, prefix_removed, segtree, seg_size }
    }
}
fn compute_range(lanes: &[Lane], marks: &[Mark], now: Millis) -> (Millis, Millis) {
    fn low(slot: &mut Option<Millis>, v: Millis) {
        if v.is_finite() {
            *slot = Some(slot.map_or(v, |c| c.min(v)));
        }
    }
    fn high(slot: &mut Option<Millis>, v: Millis) {
        if v.is_finite() {
            *slot = Some(slot.map_or(v, |c| c.max(v)));
        }
    }
    let now = clean_time(now, 0.0);
    let (mut start_opt, mut end_opt) = (None, None);
    for lane in lanes {
        low(&mut start_opt, lane.started);
        high(&mut end_opt, lane.started);
        if let Some(e) = lane.ended {
            high(&mut end_opt, e);
        }
    }
    for mark in marks {
        low(&mut start_opt, mark.start);
        high(&mut end_opt, mark.start);
        if let Some(e) = mark.end {
            high(&mut end_opt, e);
        }
    }
    let running = marks.iter().any(|m| m.end.is_none()) || lanes.iter().any(|l| l.ended.is_none());
    let start = start_opt.unwrap_or(now);
    let mut end = end_opt.unwrap_or(start);
    if running {
        end = end.max(now);
    }
    (start, end.max(start))
}

/// Parents first, then each subtree in pre-order; siblings by start.
fn order_lanes(inputs: &[LaneInput]) -> (Vec<Lane>, Vec<u32>) {
    let n = inputs.len();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut roots: Vec<usize> = Vec::new();
    for (i, input) in inputs.iter().enumerate() {
        match input.parent.filter(|p| (*p as usize) < n && *p as usize != i) {
            Some(p) => children[p as usize].push(i),
            None => roots.push(i),
        }
    }
    let by_start = |a: &usize, b: &usize| inputs[*a].started.total_cmp(&inputs[*b].started).then_with(|| a.cmp(b));
    roots.sort_by(by_start);
    for list in &mut children {
        list.sort_by(by_start);
    }
    let mut out: Vec<Lane> = Vec::with_capacity(n);
    let mut map = vec![u32::MAX; n];
    let mut visited = vec![false; n];
    let mut stack: Vec<(usize, Option<u32>, u32)> = roots.iter().rev().map(|&i| (i, None, 0)).collect();
    loop {
        while let Some((idx, parent, depth)) = stack.pop() {
            if visited[idx] {
                continue;
            }
            visited[idx] = true;
            let order = out.len() as u32;
            map[idx] = order;
            let input = &inputs[idx];
            out.push(Lane {
                id: input.id.clone(),
                title: input.title.clone(),
                parent,
                depth,
                order,
                started: input.started,
                ended: input.ended,
                rows: 0,
            });
            for &child in children[idx].iter().rev() {
                if !visited[child] {
                    stack.push((child, Some(order), depth + 1));
                }
            }
        }
        // Only a parent cycle can leave nodes unvisited; break it at
        // the earliest such lane rather than dropping the subtree.
        let leftover = (0..n).filter(|&i| !visited[i]).min_by(|&a, &b| by_start(&a, &b));
        let Some(next) = leftover else { break };
        stack.push((next, None, 0));
    }
    (out, map)
}
#[derive(Clone, Copy)]
struct HeapEntry {
    end: Millis,
    start: Millis,
    row: u32,
}

impl PartialEq for HeapEntry {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for HeapEntry {}
impl PartialOrd for HeapEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for HeapEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.end
            .total_cmp(&other.end)
            .then_with(|| self.row.cmp(&other.row))
            .then_with(|| self.start.total_cmp(&other.start))
    }
}

#[derive(Default)]
struct LaneRows {
    heap: BinaryHeap<Reverse<HeapEntry>>,
    last: Vec<(Millis, Millis)>,
}

fn reusable(last_start: Millis, last_end: Millis, start: Millis, eff: Millis) -> bool {
    // Touching intervals share a row, except two zero-duration marks at
    // the same instant, which would draw exactly on top of each other.
    last_end < start || (last_end == start && !(last_start == last_end && eff == start))
}
fn pick_row(state: &mut LaneRows, start: Millis, eff: Millis) -> u32 {
    while let Some(top) = state.heap.peek() {
        let e = top.0;
        let current = state.last.get(e.row as usize).is_some_and(|&(s, en)| s == e.start && en == e.end);
        if current {
            break;
        }
        state.heap.pop();
    }
    if let Some(top) = state.heap.peek().map(|r| r.0) {
        let &(ls, le) = &state.last[top.row as usize];
        if reusable(ls, le, start, eff) {
            state.heap.pop();
            return top.row;
        }
        // Otherwise no row is free: the earliest end is past the
        // start, or it is a zero-duration mark at this instant.
        // (Reusing a different row that merely touches here would
        // also be valid, but a fresh row keeps this O(log rows).)
    }
    state.last.len() as u32
}

fn assign_rows(marks: &mut [Mark], lanes: &mut [Lane], tl_end: Millis) {
    let mut states: Vec<LaneRows> = (0..lanes.len()).map(|_| LaneRows::default()).collect();
    for mark in marks.iter_mut() {
        let eff = eff_end(mark.start, mark.end, tl_end);
        let Some(state) = states.get_mut(mark.lane as usize) else {
            mark.row = 0;
            continue;
        };
        let row = pick_row(state, mark.start, eff);
        mark.row = row;
        if row as usize == state.last.len() {
            state.last.push((mark.start, eff));
        } else {
            state.last[row as usize] = (mark.start, eff);
        }
        state.heap.push(Reverse(HeapEntry { end: eff, start: mark.start, row }));
    }
    for (lane, state) in lanes.iter_mut().zip(states) {
        lane.rows = state.last.len() as u32;
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    pub lanes: Vec<Lane>,
    pub marks: Vec<Mark>,
    pub scale: Scale,
    pub start: Millis,
    pub end: Millis,
}

impl Timeline {
    pub fn build(lanes: Vec<LaneInput>, marks: Vec<MarkInput>, now: Millis) -> Timeline {
        let now = clean_time(now, 0.0);
        let original = lanes.len();
        let mut lane_inputs = lanes;
        for input in &mut lane_inputs {
            let started = clean_time(input.started, now);
            input.started = started;
            input.ended = input.ended.map(|e| clean_time(e, started).max(started));
        }
        // Marks naming a lane outside the input get one synthetic lane
        // per distinct value, so no mark is silently dropped.
        let mut synthetic: HashMap<u32, usize> = HashMap::new();
        for mark in &marks {
            let lane = mark.lane as usize;
            if lane >= original && !synthetic.contains_key(&mark.lane) {
                let started = clean_time(mark.start, now);
                synthetic.insert(mark.lane, lane_inputs.len());
                lane_inputs.push(LaneInput {
                    id: format!("lane-{}", mark.lane),
                    title: String::new(),
                    parent: None,
                    started,
                    ended: mark.end.map(|e| clean_time(e, started).max(started)),
                });
            }
        }
        let (mut out_lanes, lane_map) = order_lanes(&lane_inputs);
        let mut out_marks: Vec<Mark> = marks
            .into_iter()
            .map(|m| {
                let input_lane = if (m.lane as usize) < original {
                    m.lane as usize
                } else {
                    synthetic.get(&m.lane).copied().unwrap_or(0)
                };
                let lane = lane_map.get(input_lane).copied().unwrap_or(0);
                normalize_mark(m, lane, now)
            })
            .collect();
        out_marks.sort_by(mark_cmp);
        let (start, end) = compute_range(&out_lanes, &out_marks, now);
        assign_rows(&mut out_marks, &mut out_lanes, end);
        let scale = Scale::from_marks(start, end, &out_marks);
        Timeline { lanes: out_lanes, marks: out_marks, scale, start, end }
    }
    fn refresh(&mut self, now: Millis) {
        let (start, end) = compute_range(&self.lanes, &self.marks, now);
        self.start = start;
        self.end = end;
        assign_rows(&mut self.marks, &mut self.lanes, end);
        self.scale = Scale::from_marks(start, end, &self.marks);
    }

    fn any_running(&self) -> bool {
        self.marks.iter().any(|m| m.end.is_none()) || self.lanes.iter().any(|l| l.ended.is_none())
    }

    /// Live append. `mark.lane` indexes the current `lanes`; an
    /// out-of-range lane gets a fresh synthetic lane appended.
    pub fn extend(&mut self, mark: MarkInput, now: Millis) {
        let now = clean_time(now, 0.0);
        let lane = if (mark.lane as usize) < self.lanes.len() {
            mark.lane
        } else {
            let started = clean_time(mark.start, now);
            let ended = mark.end.map(|e| clean_time(e, started).max(started));
            let idx = self.lanes.len() as u32;
            self.lanes.push(Lane {
                id: format!("lane-{}", mark.lane),
                title: String::new(),
                parent: None,
                depth: 0,
                order: idx,
                started,
                ended,
                rows: 0,
            });
            idx
        };
        let mark = normalize_mark(mark, lane, now);
        let pos = self.marks.partition_point(|m| m.start <= mark.start);
        self.marks.insert(pos, mark);
        self.refresh(now);
    }
    pub fn finish(&mut self, key: &str, end: Millis, failed: bool) {
        // Prefer a still-running mark with this key; keys are expected
        // unique, so the first running match is the live one.
        let found = self
            .marks
            .iter()
            .position(|m| m.key == key && m.end.is_none())
            .or_else(|| self.marks.iter().position(|m| m.key == key));
        let Some(idx) = found else { return };
        let proxy_now = clean_time(self.end, end);
        let start = self.marks[idx].start;
        self.marks[idx].end = Some(clean_time(end, start).max(start));
        self.marks[idx].failed = failed;
        self.marks.sort_by(mark_cmp);
        self.refresh(proxy_now);
    }

    /// Moves the right edge to `now` while something is still running.
    pub fn tick(&mut self, now: Millis) {
        if !now.is_finite() || !self.any_running() {
            return;
        }
        self.refresh(now);
    }

    pub fn at(&self, time: Millis) -> Moment {
        let hi = self.marks.partition_point(|m| m.start <= time);
        let mut active = Vec::new();
        // A running mark ends at infinity, and is still running even there.
        collect_above(&self.scale, hi, time.min(f64::MAX), &mut active);
        let mut lanes_alive: Vec<u32> = self
            .lanes
            .iter()
            .enumerate()
            .filter(|(_, lane)| {
                lane.started <= time
                    && match lane.ended {
                        None => true,
                        Some(e) => time < e || (time == e && e == lane.started),
                    }
            })
            .map(|(i, _)| i as u32)
            .collect();
        for &idx in &active {
            if let Some(mark) = self.marks.get(idx as usize)
                && !lanes_alive.contains(&mark.lane)
            {
                lanes_alive.push(mark.lane);
            }
        }
        lanes_alive.sort_unstable();
        lanes_alive.dedup();
        let sat = |v: u64| v.min(u64::from(u32::MAX)) as u32;
        Moment {
            active,
            last: if hi == 0 { None } else { Some((hi - 1) as u32) },
            lanes_alive,
            added: self.scale.prefix_added.get(hi).map_or(0, |&v| sat(v)),
            removed: self.scale.prefix_removed.get(hi).map_or(0, |&v| sat(v)),
        }
    }
    pub fn next(&self, time: Millis, wanted: &[MarkKind]) -> Option<u32> {
        if time.is_nan() {
            return None;
        }
        let idx = self.marks.partition_point(|m| m.start <= time);
        (idx..self.marks.len()).find(|&i| wanted.is_empty() || wanted.contains(&self.marks[i].kind)).map(|i| i as u32)
    }

    pub fn previous(&self, time: Millis, wanted: &[MarkKind]) -> Option<u32> {
        if time.is_nan() {
            return None;
        }
        let hi = self.marks.partition_point(|m| m.start < time);
        (0..hi).rev().find(|&i| wanted.is_empty() || wanted.contains(&self.marks[i].kind)).map(|i| i as u32)
    }

    pub fn hit(&self, x: f32, lane: u32, reach: f32) -> Option<u32> {
        if x.is_nan() || reach.is_nan() {
            return None;
        }
        let reach = reach.max(0.0);
        let x = x.clamp(0.0, 1.0);
        let t_lo = self.scale.to_time((x - reach).clamp(0.0, 1.0));
        let t_hi = self.scale.to_time((x + reach).clamp(0.0, 1.0));
        let mut best: Option<(f32, Reverse<u32>, Reverse<u32>, u32)> = None;
        for (i, mark) in self.marks.iter().enumerate() {
            if mark.lane != lane {
                continue;
            }
            let eff = eff_end(mark.start, mark.end, self.end);
            if mark.start > t_hi || eff < t_lo {
                continue;
            }
            let mx0 = self.scale.to_x(mark.start);
            let mx1 = self.scale.to_x(eff);
            let dist = if x < mx0 {
                mx0 - x
            } else if x > mx1 {
                x - mx1
            } else {
                0.0
            };
            if dist > reach {
                continue;
            }
            // Nearest wins; ties go to the higher row, then the later mark.
            let cand = (dist, Reverse(mark.row), Reverse(i as u32), i as u32);
            if best.is_none_or(|b| (cand.0, cand.1, cand.2) < (b.0, b.1, b.2)) {
                best = Some(cand);
            }
        }
        best.map(|b| b.3)
    }
    /// Snaps to a nearby mark boundary. Kind preference (Prompt, then
    /// Edit, then Error, then anything) outranks distance; within a
    /// tier the nearest boundary wins.
    pub fn snap(&self, x: f32, reach: f32) -> Millis {
        if x.is_nan() {
            return self.scale.to_time(0.0);
        }
        let reach = if reach.is_nan() { 0.0 } else { reach.max(0.0) };
        let x = x.clamp(0.0, 1.0);
        let t_lo = self.scale.to_time((x - reach).clamp(0.0, 1.0));
        let t_hi = self.scale.to_time((x + reach).clamp(0.0, 1.0));
        let tier = |kind: MarkKind| match kind {
            MarkKind::Prompt => 0,
            MarkKind::Edit => 1,
            MarkKind::Error => 2,
            _ => 3,
        };
        let mut best: Option<(u32, f32, Millis)> = None;
        let consider = |at: Millis, kind: MarkKind, best: &mut Option<(u32, f32, Millis)>| {
            if at < t_lo || at > t_hi {
                return;
            }
            let dist = (self.scale.to_x(at) - x).abs();
            if dist > reach && (dist - reach) > 1e-6 {
                return;
            }
            let cand = (tier(kind), dist, at);
            if best.is_none_or(|b| (cand.0, cand.1, cand.2) < (b.0, b.1, b.2)) {
                *best = Some(cand);
            }
        };
        let lo_idx = self.marks.partition_point(|m| m.start < t_lo);
        let hi_idx = self.marks.partition_point(|m| m.start <= t_hi);
        for mark in &self.marks[lo_idx..hi_idx] {
            consider(mark.start, mark.kind, &mut best);
        }
        // Ends are not sorted by start, so long marks that began before
        // the window are found with a plain scan over their end times.
        for mark in &self.marks {
            if let Some(e) = mark.end {
                consider(e, mark.kind, &mut best);
            }
        }
        best.map_or_else(|| self.scale.to_time(x), |b| b.2)
    }
    /// Activity per bucket over equal x slices of the strip: edits,
    /// tools and text, each as the fraction of the bucket's time the
    /// marks cover, clamped to 0..1.
    pub fn density(&self, buckets: usize) -> Vec<[f32; 3]> {
        if buckets == 0 {
            return Vec::new();
        }
        let channel = |kind: MarkKind| match kind {
            MarkKind::Edit => 0usize,
            MarkKind::Read
            | MarkKind::Search
            | MarkKind::Shell
            | MarkKind::Verify
            | MarkKind::Web
            | MarkKind::Agent
            | MarkKind::Permission
            | MarkKind::Error => 1usize,
            _ => 2usize,
        };
        let edges: Vec<Millis> = (0..=buckets).map(|i| self.scale.to_time(i as f32 / buckets as f32)).collect();
        let mut sums = vec![[0.0f64; 3]; buckets];
        // Marks come in start order, and one never reaches past the busy stretch it starts in.
        let mut starts = 0;
        for mark in &self.marks {
            let ch = channel(mark.kind);
            let s = mark.start;
            let e = eff_end(mark.start, mark.end, self.end);
            let fx0 = f64::from(self.scale.to_x_hint(s, &mut starts)) * buckets as f64;
            let mut ends = starts;
            let fx1 = f64::from(self.scale.to_x_hint(e, &mut ends)) * buckets as f64;
            let b0 = (fx0 as i64).clamp(0, buckets as i64 - 1) as usize;
            let b1 = (fx1 as i64).clamp(0, buckets as i64 - 1) as usize;
            for b in b0..=b1 {
                if e > s {
                    let overlap = e.min(edges[b + 1]) - s.max(edges[b]);
                    if overlap > 0.0 {
                        sums[b][ch] += overlap;
                    }
                } else if s >= edges[b] && (s < edges[b + 1] || (b + 1 == buckets && s <= edges[b + 1])) {
                    sums[b][ch] += ZERO_MARK_MS;
                }
            }
        }
        (0..buckets)
            .map(|b| {
                let dur = edges[b + 1] - edges[b];
                let mut out = [0.0f32; 3];
                for ch in 0..3 {
                    out[ch] = if dur > 0.0 {
                        (sums[b][ch] / dur).clamp(0.0, 1.0) as f32
                    } else if sums[b][ch] > 0.0 {
                        1.0
                    } else {
                        0.0
                    };
                }
                out
            })
            .collect()
    }
    /// Bars to draw for the x window, clipped to it and sorted by
    /// lane, row, then x. Neighbours in the same row and kind closer
    /// than 2 px merge into one bar (the first mark is its `mark`).
    pub fn visible(&self, x0: f32, x1: f32, width_px: f32) -> Vec<Bar> {
        let clean = |x: f32| if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) };
        let lo = clean(x0).min(clean(x1));
        let hi = clean(x0).max(clean(x1));
        if hi <= lo {
            return Vec::new();
        }
        let t_lo = self.scale.to_time(lo);
        let t_hi = self.scale.to_time(hi);
        let lo_idx = self.marks.partition_point(|m| m.start < t_lo);
        let hi_idx = self.marks.partition_point(|m| m.start < t_hi || (hi >= 1.0 && m.start <= t_hi));
        // Marks starting in the window are a plain slice; only marks
        // that started earlier and reach into it need the segtree.
        let mut crossing = Vec::new();
        collect_above(&self.scale, lo_idx, t_lo, &mut crossing);
        let gap_x = if width_px.is_finite() && width_px > 0.0 { 2.0 / width_px } else { 0.0 };
        // One open bar per (lane, row) slot.
        let mut offsets = Vec::with_capacity(self.lanes.len() + 1);
        let mut total = 0usize;
        for lane in &self.lanes {
            offsets.push(total);
            total = total.saturating_add(lane.rows as usize);
        }
        offsets.push(total);
        #[derive(Clone)]
        struct Open {
            lane: u32,
            row: u32,
            kind: MarkKind,
            x0: f32,
            x1: f32,
            count: u32,
            failed: bool,
            mark: u32,
        }
        let mut open: Vec<Option<Open>> = vec![None; total];
        let mut bars: Vec<Bar> = Vec::new();
        let push_open = |slot: &mut Option<Open>, bars: &mut Vec<Bar>| {
            if let Some(o) = slot.take() {
                bars.push(Bar {
                    lane: o.lane,
                    row: o.row,
                    kind: o.kind,
                    x0: o.x0.clamp(lo, hi),
                    x1: o.x1.clamp(lo, hi),
                    count: o.count,
                    failed: o.failed,
                    mark: o.mark,
                });
            }
        };
        // One hint for both ends: it streams the segments once.
        // A long mark can push it past the next mark's start; the
        // hint falls back to a binary search then.
        let mut hint = 0usize;
        for idx in crossing.into_iter().chain(lo_idx as u32..hi_idx as u32) {
            let Some(mark) = self.marks.get(idx as usize) else { continue };
            let mx0 = self.scale.to_x_hint(mark.start, &mut hint);
            let mx1 = self.scale.to_x_hint(eff_end(mark.start, mark.end, self.end), &mut hint);
            let slot =
                offsets.get(mark.lane as usize).map(|off| off.saturating_add(mark.row as usize)).filter(|&s| s < total);
            let Some(slot) = slot else {
                bars.push(Bar {
                    lane: mark.lane,
                    row: mark.row,
                    kind: mark.kind,
                    x0: mx0.clamp(lo, hi),
                    x1: mx1.clamp(lo, hi),
                    count: 1,
                    failed: mark.failed,
                    mark: idx,
                });
                continue;
            };
            let merge = open[slot].as_ref().is_some_and(|o| o.kind == mark.kind && mx0 - o.x1 < gap_x);
            if merge {
                if let Some(o) = &mut open[slot] {
                    o.x1 = o.x1.max(mx1);
                    o.count = o.count.saturating_add(1);
                    o.failed |= mark.failed;
                }
                continue;
            }
            push_open(&mut open[slot], &mut bars);
            open[slot] = Some(Open {
                lane: mark.lane,
                row: mark.row,
                kind: mark.kind,
                x0: mx0,
                x1: mx1,
                count: 1,
                failed: mark.failed,
                mark: idx,
            });
        }
        for slot in &mut open {
            push_open(slot, &mut bars);
        }
        // A row closes its bars in x order, so gathering them row by row sorts them.
        let slot_of =
            |bar: &Bar| offsets.get(bar.lane as usize).map_or(total, |off| off.saturating_add(bar.row as usize));
        if bars.iter().all(|bar| slot_of(bar) < total) {
            let mut next = vec![0usize; total + 1];
            bars.iter().for_each(|bar| next[slot_of(bar) + 1] += 1);
            for slot in 1..next.len() {
                next[slot] += next[slot - 1];
            }
            let mut sorted = bars.clone();
            for bar in &bars {
                let place = &mut next[slot_of(bar)];
                sorted[*place] = *bar;
                *place += 1;
            }
            bars = sorted;
        }
        let bar_cmp = |a: &Bar, b: &Bar| {
            (a.lane, a.row).cmp(&(b.lane, b.row)).then_with(|| a.x0.total_cmp(&b.x0)).then_with(|| a.mark.cmp(&b.mark))
        };
        // Only marks in a lane or row that does not exist are still out of place.
        if bars.windows(2).any(|w| bar_cmp(&w[0], &w[1]) == Ordering::Greater) {
            bars.sort_unstable_by(bar_cmp);
        }
        bars
    }
    /// Tick labels from the session start, at least 70 px apart.
    /// Labels are `M:SS` under an hour and `Hh MMm` from an hour up.
    pub fn ticks(&self, x0: f32, x1: f32, width_px: f32) -> Vec<Tick> {
        if !width_px.is_finite() || width_px <= 0.0 {
            return Vec::new();
        }
        let clean = |x: f32| if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) };
        let lo = clean(x0).min(clean(x1));
        let hi = clean(x0).max(clean(x1));
        let t_lo = self.scale.to_time(lo);
        let t_hi = self.scale.to_time(hi);
        // Aim the step at 70 px inside unsqueezed stretches, where
        // ticks are not compressed by a gap.
        let (mut active_t, mut active_x) = (0.0f64, 0.0f64);
        for seg in &self.scale.segments {
            if seg.squeezed {
                continue;
            }
            let ot = seg.t1.min(t_hi) - seg.t0.max(t_lo);
            if ot > 0.0 {
                active_t += ot;
            }
            let ox = seg.x1.min(f64::from(hi)) - seg.x0.max(f64::from(lo));
            if ox > 0.0 {
                active_x += ox;
            }
        }
        let needed = if active_t > 0.0 && active_x > 0.0 {
            active_t * TICK_MIN_PX / (f64::from(width_px) * active_x)
        } else if t_hi > t_lo && hi > lo {
            (t_hi - t_lo) * TICK_MIN_PX / (f64::from(width_px) * f64::from(hi - lo))
        } else {
            1_000.0
        };
        let mut interval = tick_interval(needed);
        while (t_hi - t_lo) / interval > 20_000.0 {
            interval = next_tick_interval(interval);
        }
        let rel_lo = t_lo - self.start;
        let mut k: i64 = if rel_lo <= 0.0 { 0 } else { (rel_lo / interval).ceil() as i64 };
        let mut out: Vec<Tick> = Vec::new();
        let mut last_x: Option<f64> = None;
        loop {
            let t = self.start + k as f64 * interval;
            if t > t_hi && t - t_hi > 1e-6 {
                break;
            }
            if out.len() > 20_000 {
                break;
            }
            k += 1;
            if t < t_lo && t_lo - t > 1e-6 {
                continue;
            }
            let x = f64::from(self.scale.to_x(t));
            if x < f64::from(lo) - 1e-9 || x > f64::from(hi) + 1e-9 {
                continue;
            }
            if let Some(lx) = last_x
                && (x - lx) * f64::from(width_px) < TICK_MIN_PX - 1e-4
            {
                continue;
            }
            last_x = Some(x);
            out.push(Tick { x: x as f32, label: tick_label(t - self.start) });
        }
        out
    }
}
fn tick_interval(needed_ms: Millis) -> Millis {
    const LADDER: [Millis; 19] = [
        1_000.0,
        2_000.0,
        5_000.0,
        10_000.0,
        15_000.0,
        30_000.0,
        60_000.0,
        120_000.0,
        300_000.0,
        600_000.0,
        900_000.0,
        1_800_000.0,
        3_600_000.0,
        7_200_000.0,
        21_600_000.0,
        43_200_000.0,
        86_400_000.0,
        172_800_000.0,
        604_800_000.0,
    ];
    for step in LADDER {
        if step >= needed_ms {
            return step;
        }
    }
    let mut step = LADDER[LADDER.len() - 1];
    while step < needed_ms {
        step *= 2.0;
    }
    step
}

fn next_tick_interval(interval: Millis) -> Millis {
    // The ladder top is a week; doubling past it stays well-defined.
    if interval < 604_800_000.0 { tick_interval(interval + 1.0) } else { interval * 2.0 }
}

fn tick_label(offset_ms: Millis) -> String {
    let secs = if offset_ms.is_finite() && offset_ms > 0.0 { (offset_ms / 1_000.0).floor() as u64 } else { 0 };
    if secs < 3_600 {
        format!("{}:{:02}", secs / 60, secs % 60)
    } else {
        format!("{}h {:02}m", secs / 3_600, (secs % 3_600) / 60)
    }
}
/// Playback head. Pure: the caller passes the frame time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playhead {
    position: Option<Millis>,
    playing: bool,
    speed: f32,
}

fn clean_speed(speed: f32) -> f32 {
    if speed.is_finite() && speed > 0.0 { speed } else { 1.0 }
}

impl Playhead {
    pub fn live() -> Self {
        Self { position: None, playing: true, speed: 1.0 }
    }

    pub fn is_live(&self) -> bool {
        self.position.is_none()
    }

    pub fn position(&self) -> Option<Millis> {
        self.position
    }

    pub fn seek(&mut self, at: Millis) {
        self.position = Some(clean_time(at, 0.0));
    }

    pub fn go_live(&mut self) {
        self.position = None;
        self.playing = true;
    }

    pub fn play(&mut self, speed: f32) {
        self.playing = true;
        self.speed = clean_speed(speed);
    }

    pub fn pause(&mut self) {
        self.playing = false;
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }
    /// Advances by `dt` seconds of real time. A squeezed gap is
    /// crossed in at most 0.4 s of that time (faster at higher speeds):
    /// the gap is traversed at a rate that would cross it in
    /// `0.4 / max(speed, 1)` seconds. Reaching the end goes live.
    /// Returns true while still moving after this step.
    pub fn step(&mut self, dt: f32, timeline: &Timeline) -> bool {
        if !dt.is_finite() || dt <= 0.0 || !self.playing {
            return false;
        }
        let Some(mut pos) = self.position else { return false };
        if pos >= timeline.end {
            self.go_live();
            return false;
        }
        let mut remaining = f64::from(dt);
        let normal = f64::from(clean_speed(self.speed)) * 1_000.0;
        let gap_time = 0.4 / f64::from(clean_speed(self.speed)).max(1.0);
        let gaps = timeline.scale.gaps();
        let mut advanced = false;
        while remaining > 1e-12 && pos < timeline.end {
            let gi = gaps.partition_point(|g| g.to <= pos);
            let gap = gaps.get(gi).filter(|g| g.to > g.from);
            match gap {
                Some(g) if pos >= g.from && pos < g.to => {
                    let rate = (g.to - g.from) / gap_time;
                    let need = (g.to - pos) / rate;
                    if remaining < need {
                        pos += remaining * rate;
                        remaining = 0.0;
                    } else {
                        remaining -= need;
                        pos = g.to;
                    }
                    advanced = true;
                }
                Some(g) if pos < g.from => {
                    let seg_end = g.from.min(timeline.end);
                    let need = (seg_end - pos) / normal;
                    if remaining < need {
                        pos += remaining * normal;
                        remaining = 0.0;
                    } else {
                        remaining -= need;
                        pos = seg_end;
                    }
                    advanced = true;
                }
                _ => {
                    let need = (timeline.end - pos) / normal;
                    if remaining < need {
                        pos += remaining * normal;
                        remaining = 0.0;
                    } else {
                        pos = timeline.end;
                        remaining = 0.0;
                    }
                    advanced = true;
                }
            }
        }
        if pos >= timeline.end {
            self.go_live();
            return false;
        }
        self.position = Some(pos);
        advanced && pos < timeline.end
    }
}
