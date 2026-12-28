//! Who worked when, which chain of work set the finish time, and what could have run side by side.

use std::ops::Range;

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use crate::insight::case::{Case, Record, failure, started, touches};
use crate::model::*;

/// Shorter gaps than this are the server moving from one step to the next, not waiting.
const PAUSE: Millis = 500.0;
/// Times closer than this count as the same moment.
const EPS: Millis = 1.0;

/// Links in [`Chart::short`], when the chain does not change hands more often than that.
pub const SHORT: usize = 14;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Work {
    Think,
    /// Writing text, or waiting for the model: the server does not time text.
    Write,
    Tool(ToolKind),
    Wait,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: Id,
    pub agent: String,
    pub title: String,
    pub depth: usize,
    pub parent: Option<usize>,
    /// Time spent working, without waiting for other agents.
    pub busy: Millis,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub row: usize,
    /// Calls that overlap share the height of the row.
    pub lane: usize,
    pub lanes: usize,
    pub work: Work,
    pub from: Millis,
    pub to: Millis,
    /// When a call started to run. Before that the model was still writing it.
    pub ran: Option<Millis>,
    pub live: bool,
    pub failed: Option<String>,
    pub label: String,
}

impl Block {
    pub fn took(&self) -> Millis {
        self.to - self.from
    }
}

/// A call that started an agent, and the first thing that agent did.
#[derive(Clone, Debug, PartialEq)]
pub struct Handoff {
    pub from_row: usize,
    pub to_row: usize,
    pub at: Millis,
    /// When the call itself ended.
    pub done: Millis,
    pub first: Millis,
    pub last: Millis,
    pub finished: bool,
    pub title: String,
    pub on_chain: bool,
}

/// One request of the user and all the work it set off.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub from: Millis,
    pub to: Millis,
    pub text: String,
}

/// One stretch of the chain.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub row: usize,
    pub work: Work,
    pub from: Millis,
    pub to: Millis,
    pub label: String,
    pub block: Option<usize>,
    pub failed: bool,
    /// More than one when short steps were folded together.
    pub steps: usize,
}

impl Link {
    pub fn took(&self) -> Millis {
        self.to - self.from
    }
}

/// Two agents that ran one after the other though the second shows no sign of using the first.
#[derive(Clone, Debug, PartialEq)]
pub struct Together {
    /// Indexes into [`Chart::handoffs`].
    pub first: usize,
    pub second: usize,
    /// How much sooner the work might have ended. Zero when the second was not on the chain.
    pub saved: Millis,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chart {
    pub root: Option<Id>,
    /// Requests of this session that led to work, oldest first, and the one on show.
    pub turns: Vec<Turn>,
    pub turn: usize,
    pub running: bool,
    pub partial: bool,
    /// The lead first, every agent right below the one that started it.
    pub rows: Vec<Row>,
    /// By row, then by start.
    pub blocks: Vec<Block>,
    pub handoffs: Vec<Handoff>,
    /// Oldest first.
    pub chain: Vec<Link>,
    /// The chain with its shortest steps joined, for a list that fits on a page.
    pub short: Vec<Link>,
    /// Work of all agents added up.
    pub agent_time: Millis,
    /// Time with two or more agents at work, and with none.
    pub together: Millis,
    pub nobody: Millis,
    /// Most agents at work in one moment.
    pub peak: usize,
    pub advice: Option<Together>,
}

impl Chart {
    /// `turn` picks a request, the latest one when it is None. `label` names a call.
    pub fn build(case: &Case, moment: Millis, turn: Option<usize>, label: impl Fn(&ToolPart) -> String) -> Self {
        let order = family_order(case);
        let mut rows: Vec<Row> = Vec::new();
        let mut blocks: Vec<Vec<Block>> = Vec::new();
        for &ix in &order {
            let record = &case.records[ix];
            let parent = record.info.parent.as_deref().and_then(|id| rows.iter().position(|row| &*row.id == id));
            rows.push(Row {
                id: record.info.id.clone(),
                agent: record.agent().to_owned(),
                title: record.title().to_owned(),
                depth: parent.map_or(0, |parent| rows[parent].depth + 1),
                parent,
                busy: 0.0,
            });
            blocks.push(steps(record, moment, &label));
        }
        let turns = turns(case, &blocks, moment);
        let mut chart = Self {
            root: case.root().map(|root| root.info.id.clone()),
            turn: turn.unwrap_or(usize::MAX).min(turns.len().saturating_sub(1)),
            turns,
            partial: case.is_partial(),
            ..Self::default()
        };
        let Some(span) = chart.turns.get(chart.turn).cloned() else { return chart };
        let until = chart.turns.get(chart.turn + 1).map_or(f64::INFINITY, |next| next.from);
        // Agents of other requests would only be empty rows.
        let mut places = vec![None; rows.len()];
        let mut records = Vec::new();
        for (old, mut row) in rows.into_iter().enumerate() {
            let own: Vec<Block> = std::mem::take(&mut blocks[old])
                .into_iter()
                .filter(|block| block.from >= span.from - EPS && block.from < until)
                .collect();
            if own.is_empty() && old != 0 {
                continue;
            }
            row.parent = row.parent.and_then(|parent| places[parent]);
            let place = chart.rows.len();
            places[old] = Some(place);
            chart.blocks.extend(own.into_iter().map(|block| Block { row: place, ..block }));
            chart.rows.push(row);
            records.push(&case.records[order[old]]);
        }
        chart.running = chart.turn + 1 == chart.turns.len() && chart.blocks.iter().any(|block| block.live);
        chart.handoffs = handoffs(&records, &chart, until);
        chart.measure(&span);
        chart.chain = chart.walk(&span);
        for handoff in &mut chart.handoffs {
            handoff.on_chain = chart.chain.iter().any(|link| link.row == handoff.to_row && link.from <= handoff.first);
        }
        chart.short = fold(&chart.chain, SHORT);
        chart.advice = chart.advise(&records, &span);
        chart.fill_waits(&span);
        chart
    }

    pub fn span(&self) -> Option<&Turn> {
        self.turns.get(self.turn)
    }

    pub fn total(&self) -> Millis {
        self.span().map_or(0.0, |turn| turn.to - turn.from)
    }

    /// The chain without the time nobody on it worked.
    pub fn chain_work(&self) -> Millis {
        self.chain.iter().filter(|link| link.work != Work::Wait).map(Link::took).sum()
    }

    /// Failed calls on the chain: how many, and the time they took.
    pub fn chain_failures(&self) -> (usize, Millis) {
        self.chain
            .iter()
            .filter(|link| link.failed)
            .fold((0, 0.0), |(count, took), link| (count + link.steps, took + link.took()))
    }

    /// Range of a row's blocks in [`Self::blocks`].
    pub fn blocks_of(&self, row: usize) -> Range<usize> {
        let from = self.blocks.partition_point(|block| block.row < row);
        from..self.blocks.partition_point(|block| block.row <= row)
    }

    fn measure(&mut self, span: &Turn) {
        let mut edges: Vec<(Millis, i32)> = Vec::new();
        for row in 0..self.rows.len() {
            let mut own = Vec::new();
            for block in &self.blocks[self.blocks_of(row)] {
                let calls = self.handoffs.iter().filter(|handoff| {
                    block.work == Work::Tool(ToolKind::Agent)
                        && handoff.from_row == row
                        && (handoff.at - block.from).abs() <= EPS
                });
                // A call that waits for its agent is that agent's work, not the caller's.
                let end = calls.map(|handoff| handoff.first).fold(block.to, f64::min).max(block.from);
                own.push((block.from, end));
            }
            let own = union(own);
            self.rows[row].busy = own.iter().map(|(from, to)| to - from).sum();
            edges.extend(own.iter().flat_map(|&(from, to)| [(from, 1), (to, -1)]));
        }
        self.agent_time = self.rows.iter().map(|row| row.busy).sum();
        edges.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let (mut busy, mut last) = (0, span.from);
        for (at, step) in edges {
            match busy {
                0 => self.nobody += at - last,
                1 => {}
                _ => self.together += at - last,
            }
            (busy, last) = (busy + step, at);
            self.peak = self.peak.max(busy.max(0) as usize);
        }
        self.nobody = (self.nobody + (span.to - last).max(0.0)).max(0.0);
    }

    /// Walks back from the last thing that ended. Work that had to end first comes before it:
    /// the step before in the same agent, or the agent that was being waited for.
    fn walk(&self, span: &Turn) -> Vec<Link> {
        let last = self.blocks.iter().max_by(|a, b| a.to.total_cmp(&b.to).then(b.row.cmp(&a.row)));
        let Some(mut row) = last.map(|block| block.row) else { return Vec::new() };
        let mut at = span.to;
        let mut links: Vec<Link> = Vec::new();
        let wait = |row: usize, from: Millis, to: Millis, label: &str| Link {
            row,
            work: Work::Wait,
            from,
            to,
            label: label.to_owned(),
            block: None,
            failed: false,
            steps: 1,
        };
        for _ in 0..self.blocks.len() * 4 + 8 {
            if at <= span.from + EPS {
                break;
            }
            let before = self.blocks_of(row).filter(|&ix| self.blocks[ix].from < at - EPS).max_by(|&a, &b| {
                let (a, b) = (&self.blocks[a], &self.blocks[b]);
                a.to.min(at).total_cmp(&b.to.min(at)).then(b.from.total_cmp(&a.from))
            });
            let free = before.map_or(f64::NEG_INFINITY, |ix| self.blocks[ix].to);
            let sent = self
                .handoffs
                .iter()
                .filter(|handoff| handoff.to_row == row && handoff.at <= at + EPS && handoff.at > free)
                .max_by(|a, b| a.at.total_cmp(&b.at));
            if let Some(sent) = sent {
                let from = if sent.done <= at { sent.done } else { at };
                if at - from > EPS {
                    links.push(wait(row, from, at, "Starting"));
                }
                (row, at) = (sent.from_row, from);
                continue;
            }
            let Some(ix) = before else {
                match self.rows[row].parent {
                    Some(parent) => row = parent,
                    None => {
                        links.push(wait(row, span.from, at, "Before the first step"));
                        at = span.from;
                    }
                }
                continue;
            };
            let block = &self.blocks[ix];
            if at - block.to > PAUSE {
                let children = || (0..self.rows.len()).filter(|&child| self.rows[child].parent == Some(row));
                let helper = children()
                    .filter_map(|child| Some((child, self.ended(child, at)?)))
                    .filter(|(_, end)| *end > block.to)
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    // Nobody reported back, but the time went to an agent that was still at it.
                    .or_else(|| children().find(|&child| self.busy_at(child, at)).map(|child| (child, at)));
                let (next, from, label) = match helper {
                    Some((child, end)) => (child, end, "Picking up the result"),
                    None => (row, block.to, "Nothing on record"),
                };
                if at - from > EPS {
                    links.push(wait(row, from, at, label));
                }
                (row, at) = (next, from);
                continue;
            }
            at = at.min(block.to);
            let link = |from: Millis, to: Millis| Link {
                row,
                work: block.work,
                from,
                to,
                label: block.label.clone(),
                block: Some(ix),
                failed: block.failed.is_some(),
                steps: 1,
            };
            let inside = self
                .handoffs
                .iter()
                .filter(|handoff| {
                    handoff.from_row == row
                        && block.work == Work::Tool(ToolKind::Agent)
                        && (handoff.at - block.from).abs() <= EPS
                })
                .filter_map(|handoff| Some((handoff.to_row, self.ended(handoff.to_row, at)?)))
                .find(|(_, end)| *end > block.from + EPS);
            if let Some((child, end)) = inside {
                if at - end > EPS {
                    links.push(link(end, at));
                }
                (row, at) = (child, end);
                continue;
            }
            links.push(link(block.from, at));
            at = block.from;
        }
        links.reverse();
        links
    }

    /// When an agent last finished something by `at`, unless it was in the middle of a step then.
    fn ended(&self, row: usize, at: Millis) -> Option<Millis> {
        if self.busy_at(row, at) {
            return None;
        }
        self.blocks[self.blocks_of(row)]
            .iter()
            .map(|block| block.to)
            .filter(|to| *to <= at + EPS)
            .max_by(f64::total_cmp)
    }

    fn busy_at(&self, row: usize, at: Millis) -> bool {
        self.blocks[self.blocks_of(row)].iter().any(|block| block.from < at - EPS && block.to > at + EPS)
    }

    fn advise(&self, records: &[&Record], span: &Turn) -> Option<Together> {
        let asked = names(&span.text);
        let used: Vec<Names> = self.handoffs.iter().map(|handoff| handled(records[handoff.to_row], handoff)).collect();
        let mut best: Option<Together> = None;
        for (second, late) in self.handoffs.iter().enumerate().filter(|(_, late)| late.finished) {
            let mut earliest = f64::NEG_INFINITY;
            let mut spare = Vec::new();
            for (first, early) in self.handoffs.iter().enumerate() {
                if early.last > late.at || early.from_row != late.from_row || early.to_row == late.to_row {
                    continue;
                }
                let gave = &used[first];
                let needs = |name: &String| used[second].touched.contains(name) || used[second].told.contains(name);
                let builds = gave.changed.iter().any(needs)
                    || gave.reported.iter().any(|name| !asked.contains(name) && needs(name));
                match builds {
                    true => earliest = earliest.max(early.last),
                    false => spare.push(first),
                }
            }
            // The caller may have prepared the ground itself.
            for (_, tool) in records[late.from_row].calls() {
                let done = tool.time.completed.unwrap_or(f64::INFINITY);
                if ToolKind::of(&tool.name) == ToolKind::Edit
                    && done <= late.at
                    && done >= span.from
                    && touches(tool, "").iter().any(|touch| used[second].touched.contains(&base(&touch.path)))
                {
                    earliest = earliest.max(done);
                }
            }
            let first = spare
                .into_iter()
                .filter(|&first| self.handoffs[first].at >= earliest)
                .min_by(|&a, &b| self.handoffs[a].at.total_cmp(&self.handoffs[b].at));
            let Some(first) = first else { continue };
            let on_chain: Millis = self
                .chain
                .iter()
                .filter(|link| self.below(link.row, late.to_row) && link.from >= late.at && link.to <= late.last + EPS)
                .map(Link::took)
                .sum();
            let saved = on_chain.min(late.at - self.handoffs[first].at);
            if best.as_ref().is_none_or(|best| saved > best.saved) {
                best = Some(Together { first, second, saved });
            }
        }
        best
    }

    fn below(&self, row: usize, top: usize) -> bool {
        let mut current = Some(row);
        while let Some(ix) = current {
            if ix == top {
                return true;
            }
            current = self.rows[ix].parent;
        }
        false
    }

    /// Draws the time between two steps of an agent as waiting.
    fn fill_waits(&mut self, span: &Turn) {
        let mut all = Vec::with_capacity(self.blocks.len());
        let mut places = vec![0; self.blocks.len()];
        for row in 0..self.rows.len() {
            let range = self.blocks_of(row);
            let start = self.handoffs.iter().filter(|handoff| handoff.to_row == row).map(|handoff| handoff.done);
            let mut free = if row == 0 { span.from } else { start.fold(f64::INFINITY, f64::min) };
            let wait = |from: Millis, to: Millis, live: bool, first: bool| {
                let helped = self
                    .blocks
                    .iter()
                    .any(|block| block.row != row && self.below(block.row, row) && block.from < to && block.to > from);
                Block {
                    row,
                    lane: 0,
                    lanes: 1,
                    work: Work::Wait,
                    from,
                    to,
                    ran: None,
                    live,
                    failed: None,
                    label: match (first, helped) {
                        (true, _) => "Starting",
                        (_, true) => "Waiting for its agents",
                        _ => "Nothing on record",
                    }
                    .to_owned(),
                }
            };
            for ix in range.clone() {
                let block = &self.blocks[ix];
                if block.from - free > PAUSE {
                    all.push(wait(free, block.from, false, ix == range.start));
                }
                free = if free.is_finite() { free.max(block.to) } else { block.to };
                places[ix] = all.len();
                all.push(block.clone());
            }
            let below = self.blocks.iter().any(|block| block.live && block.row != row && self.below(block.row, row));
            if self.running && below && span.to - free > PAUSE {
                all.push(wait(free, span.to, true, false));
            }
        }
        for link in &mut self.chain {
            link.block = link.block.map(|ix| places[ix]);
        }
        self.blocks = all;
    }
}

/// Joins the shortest neighbouring steps of one agent until at most `most` links are left. Agents
/// never join, so more can remain. A joined link takes the kind of work that filled most of it.
pub fn fold(chain: &[Link], most: usize) -> Vec<Link> {
    let mut runs: Vec<Range<usize>> = (0..chain.len()).map(|ix| ix..ix + 1).collect();
    while runs.len() > most {
        let took = |run: &Range<usize>| chain[run.end - 1].to - chain[run.start].from;
        let pair = (1..runs.len()).filter(|&ix| chain[runs[ix].start].row == chain[runs[ix - 1].start].row).min_by(
            |&a, &b| {
                let joined = |ix: usize| took(&runs[ix - 1]) + took(&runs[ix]);
                joined(a).total_cmp(&joined(b))
            },
        );
        let Some(ix) = pair else { break };
        runs[ix - 1].end = runs[ix].end;
        runs.remove(ix);
    }
    runs.into_iter().map(|run| join(&chain[run])).collect()
}

fn join(run: &[Link]) -> Link {
    let mut link = run[0].clone();
    if run.len() == 1 {
        return link;
    }
    let mut sums: FxHashMap<Work, Millis> = FxHashMap::default();
    run.iter().for_each(|step| *sums.entry(step.work).or_default() += step.took());
    let main = sums.into_iter().filter(|(work, _)| *work != Work::Wait).max_by(|a, b| a.1.total_cmp(&b.1));
    link.work = main.map_or(Work::Wait, |(work, _)| work);
    link.to = run[run.len() - 1].to;
    link.steps = run.iter().map(|step| step.steps).sum();
    link.failed = run.iter().any(|step| step.failed);
    link.block = None;
    link
}

/// Rows with every agent right below the one that started it, siblings by start.
fn family_order(case: &Case) -> Vec<usize> {
    let mut order = Vec::new();
    let mut stack: Vec<usize> = (!case.records.is_empty()).then_some(0).into_iter().collect();
    while let Some(ix) = stack.pop() {
        order.push(ix);
        let id = &case.records[ix].info.id;
        let mut children: Vec<usize> = (1..case.records.len())
            .filter(|&child| case.records[child].info.parent.as_ref() == Some(id) && !order.contains(&child))
            .collect();
        children.sort_by(|&a, &b| {
            let created = |ix: usize| case.records[ix].info.time.created;
            created(b).total_cmp(&created(a))
        });
        stack.extend(children);
    }
    order
}

/// What one agent did, step by step, without the waiting in between.
fn steps(record: &Record, moment: Millis, label: &impl Fn(&ToolPart) -> String) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for (ix, message) in record.messages.iter().enumerate() {
        let from = message.time.created;
        if from <= 0.0 {
            continue;
        }
        let ended = message.time.completed.or_else(|| {
            let next = record.messages[ix + 1..]
                .iter()
                .find(|next| matches!(next.body, MessageBody::Assistant(_) | MessageBody::Idle { .. }));
            let idle = record.info.time.idle.filter(|at| *at >= from && *at <= moment);
            next.map(|next| next.time.created).or(idle)
        });
        let live = ended.is_none();
        let to = ended.unwrap_or(moment).max(from);
        let block = |work, from, to, live, label: String| Block {
            row: 0,
            lane: 0,
            lanes: 1,
            work,
            from,
            to,
            ran: None,
            live,
            failed: None,
            label,
        };
        let assistant = match &message.body {
            MessageBody::Assistant(assistant) => assistant,
            MessageBody::Compaction { .. } => {
                blocks.push(block(Work::Write, from, to, live, "Shortened the conversation".into()));
                continue;
            }
            _ => continue,
        };
        let first = blocks.len();
        for part in &assistant.content {
            match part {
                Part::Reasoning { time: Some(time), .. } if time.created > 0.0 => {
                    // A look back at the middle of a thought still carries its later end.
                    let completed = time.completed.filter(|at| *at <= moment);
                    let end = completed.unwrap_or(to).max(time.created);
                    let live = live && completed.is_none();
                    blocks.push(block(Work::Think, time.created, end, live, "Thinking".into()));
                }
                Part::Tool(tool) if tool.time.created > 0.0 => {
                    let time = &tool.time;
                    let running = time.completed.is_none() && tool.state.is_live() && live;
                    let end = time.completed.unwrap_or(to).max(time.created);
                    let work = Work::Tool(ToolKind::of(&tool.name));
                    blocks.push(Block {
                        ran: time.ran.filter(|ran| *ran > time.created && *ran <= end),
                        failed: failure(tool),
                        ..block(work, time.created, end, running, label(tool))
                    });
                }
                _ => {}
            }
        }
        let known = union(blocks[first..].iter().map(|block| (block.from, block.to)).collect());
        let mut free = from;
        for (start, end) in known.into_iter().chain([(to, to)]) {
            let start = start.min(to);
            if start - free > EPS {
                let now = live && start >= to;
                blocks.push(block(Work::Write, free, start, now, "Writing".into()));
            }
            free = free.max(end);
        }
    }
    blocks.sort_by(|a, b| a.from.total_cmp(&b.from).then(b.to.total_cmp(&a.to)));
    share_lanes(&mut blocks);
    blocks
}

/// Gives overlapping blocks a lane each. A group of overlapping blocks shares one lane count.
fn share_lanes(blocks: &mut [Block]) {
    let mut start = 0;
    while start < blocks.len() {
        let mut ends: Vec<Millis> = Vec::new();
        let mut until = f64::NEG_INFINITY;
        let mut ix = start;
        while ix < blocks.len() && (ix == start || blocks[ix].from < until - EPS) {
            let block = &mut blocks[ix];
            let lane = ends.iter().position(|end| *end <= block.from + EPS).unwrap_or(ends.len());
            if lane == ends.len() {
                ends.push(block.to);
            }
            ends[lane] = block.to;
            block.lane = lane;
            until = until.max(block.to);
            ix += 1;
        }
        blocks[start..ix].iter_mut().for_each(|block| block.lanes = ends.len());
        start = ix;
    }
}

/// Requests that led to work. A message sent while agents work belongs to the running request.
fn turns(case: &Case, blocks: &[Vec<Block>], moment: Millis) -> Vec<Turn> {
    let Some(root) = case.root() else { return Vec::new() };
    let all = || blocks.iter().flatten();
    let Some(first) = all().map(|block| block.from).min_by(f64::total_cmp) else { return Vec::new() };
    let mut starts: Vec<(Millis, String)> = Vec::new();
    for message in &root.messages {
        let MessageBody::User { text, .. } = &message.body else { continue };
        let at = message.time.created;
        if starts.is_empty() || !all().any(|block| block.from < at - EPS && block.to > at + EPS) {
            starts.push((at, text.clone()));
        }
    }
    if starts.first().is_none_or(|start| start.0 > first) {
        starts.insert(0, (first, String::new()));
    }
    let mut turns = Vec::new();
    for (ix, (from, text)) in starts.iter().enumerate() {
        let until = starts.get(ix + 1).map_or(f64::INFINITY, |next| next.0);
        let end = all().filter(|block| block.from >= from - EPS && block.from < until).map(|block| block.to);
        if let Some(to) = end.max_by(f64::total_cmp) {
            turns.push(Turn { from: *from, to: to.min(moment.max(*from)), text: text.clone() });
        }
    }
    turns
}

fn handoffs(records: &[&Record], chart: &Chart, until: Millis) -> Vec<Handoff> {
    let Some(span) = chart.span() else { return Vec::new() };
    let mut found = Vec::new();
    for (from_row, record) in records.iter().enumerate() {
        for (_, tool) in record.calls() {
            let at = tool.time.created;
            let Some(to_row) = started(tool).and_then(|id| chart.rows.iter().position(|row| &*row.id == id)) else {
                continue;
            };
            if at < span.from - EPS || at >= until || to_row == from_row {
                continue;
            }
            found.push(Handoff {
                from_row,
                to_row,
                at,
                done: tool.time.completed.unwrap_or(span.to).max(at),
                first: at,
                last: at,
                finished: false,
                title: chart.rows[to_row].title.clone(),
                on_chain: false,
            });
        }
    }
    found.sort_by(|a, b| a.at.total_cmp(&b.at));
    for ix in 0..found.len() {
        let (row, at) = (found[ix].to_row, found[ix].at);
        // An agent can be sent back to work later, so each call only owns what came before the next one.
        let next = found[ix + 1..].iter().find(|later| later.to_row == row).map_or(f64::INFINITY, |later| later.at);
        let own: Vec<&Block> = chart.blocks[chart.blocks_of(row)]
            .iter()
            .filter(|block| block.from >= at - EPS && block.from < next)
            .collect();
        let handoff = &mut found[ix];
        handoff.first = own.first().map_or(handoff.done, |block| block.from);
        handoff.last = own.iter().map(|block| block.to).fold(handoff.first, f64::max);
        handoff.finished = !own.is_empty() && own.iter().all(|block| !block.live);
    }
    found
}

/// File names an agent was told about, opened, changed and wrote about at the end.
#[derive(Default)]
struct Names {
    told: FxHashSet<String>,
    touched: FxHashSet<String>,
    changed: FxHashSet<String>,
    reported: FxHashSet<String>,
}

fn handled(record: &Record, handoff: &Handoff) -> Names {
    let mut found = Names { told: names(&handoff.title), ..Names::default() };
    for message in &record.messages {
        match &message.body {
            MessageBody::User { text, .. } | MessageBody::Synthetic { text, .. } => found.told.extend(names(text)),
            MessageBody::Assistant(assistant) => {
                for part in &assistant.content {
                    match part {
                        Part::Text { text } => found.reported = names(text),
                        Part::Tool(tool) => {
                            let command = tool.state.input().and_then(|input| input.get("command"));
                            found.touched.extend(names(command.and_then(Value::as_str).unwrap_or_default()));
                            let files = touches(tool, "").into_iter().map(|touch| base(&touch.path));
                            if ToolKind::of(&tool.name) == ToolKind::Edit {
                                let files: Vec<String> = files.collect();
                                found.changed.extend(files.iter().cloned());
                                found.touched.extend(files);
                            } else {
                                found.touched.extend(files);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    found
}

fn base(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_lowercase()
}

/// File names in a text: words with a dot in the middle and a short ending.
fn names(text: &str) -> FxHashSet<String> {
    text.split(|c: char| c.is_whitespace() || "`'\"()[]{}<>,;|*".contains(c))
        .filter_map(|word| {
            let word = word.split(':').next()?.trim_matches(['.', '!', '?']);
            let (name, ending) = word.rsplit_once('.')?;
            let short = (1..=8).contains(&ending.len()) && ending.chars().all(|c| c.is_ascii_alphanumeric());
            (short && !name.is_empty() && ending.chars().any(|c| c.is_ascii_alphabetic())).then(|| base(word))
        })
        .collect()
}

/// Joins overlapping stretches. The result is in order.
fn union(mut spans: Vec<(Millis, Millis)>) -> Vec<(Millis, Millis)> {
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut joined: Vec<(Millis, Millis)> = Vec::new();
    for (from, to) in spans {
        match joined.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => joined.push((from, to)),
        }
    }
    joined
}

/// The stretch of time on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub from: Millis,
    pub to: Millis,
}

impl View {
    /// Closest look: this much time across the whole width.
    const CLOSEST: Millis = 2_000.0;

    pub fn new(from: Millis, to: Millis) -> Self {
        Self { from, to: to.max(from + Self::CLOSEST) }
    }

    pub fn length(&self) -> Millis {
        self.to - self.from
    }

    pub fn x(&self, at: Millis, width: f32) -> f32 {
        ((at - self.from) / self.length() * f64::from(width)) as f32
    }

    pub fn time(&self, x: f32, width: f32) -> Millis {
        self.from + f64::from(x / width.max(1.0)) * self.length()
    }

    /// Looks closer (`by` above 1) or further away, and keeps `at` in its place. Never leaves `all`.
    pub fn zoom(self, at: Millis, by: f64, all: Self) -> Self {
        let length = (self.length() / by.max(0.01)).clamp(Self::CLOSEST.min(all.length()), all.length());
        let share = ((at - self.from) / self.length()).clamp(0.0, 1.0);
        Self { from: at - share * length, to: at + (1.0 - share) * length }.inside(all)
    }

    pub fn shift(self, by: Millis, all: Self) -> Self {
        Self { from: self.from + by, to: self.to + by }.inside(all)
    }

    fn inside(self, all: Self) -> Self {
        let length = self.length().min(all.length());
        let from = self.from.clamp(all.from, (all.to - length).max(all.from));
        Self { from, to: from + length }
    }

    /// Round times to mark, counted from `zero`, at least `apart` pixels from each other.
    pub fn ticks(&self, zero: Millis, width: f32, apart: f32) -> Vec<(f32, String)> {
        const SECONDS: [f64; 17] =
            [1., 2., 5., 10., 15., 30., 60., 120., 300., 600., 900., 1_800., 3_600., 7_200., 14_400., 28_800., 86_400.];
        let least = self.length() / f64::from(width.max(1.0)) * f64::from(apart);
        let step = SECONDS.iter().map(|seconds| seconds * 1_000.0).find(|step| *step >= least);
        let step = step.unwrap_or_else(|| (least / 86_400_000.0).ceil().max(1.0) * 86_400_000.0);
        let mut ticks = Vec::new();
        let mut count = ((self.from - zero) / step).ceil();
        while zero + count * step <= self.to && ticks.len() < 500 {
            ticks.push((self.x(zero + count * step, width), clock(count * step)));
            count += 1.0;
        }
        ticks
    }

    /// The block under a point of one row. `y` runs from 0 to 1 over the height of the bars.
    pub fn hit(&self, blocks: &[Block], x: f32, y: f32, width: f32, reach: f32) -> Option<usize> {
        let score = |block: &Block| {
            let (from, to) = (self.x(block.from, width), self.x(block.to, width));
            let aside = (from - x).max(x - to).max(0.0);
            let lane = (y * block.lanes as f32).floor().clamp(0.0, (block.lanes - 1) as f32) as usize;
            // Work wins over the waiting beside it, and the right lane over its neighbours.
            let wait = if block.work == Work::Wait { reach } else { 0.0 };
            (aside <= reach).then_some(aside + wait + lane.abs_diff(block.lane) as f32 * 2.0)
        };
        blocks
            .iter()
            .enumerate()
            .filter_map(|(ix, block)| Some((ix, score(block)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(ix, _)| ix)
    }
}

/// "0s", "45s", "1m 30s", "2h 05m": time since the start, for an axis.
pub fn clock(ms: Millis) -> String {
    let seconds = (ms / 1000.0).round().max(0.0) as u64;
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m {s:02}s"),
        (h, 0, _) => format!("{h}h"),
        (h, m, _) => format!("{h}h {m:02}m"),
    }
}

/// Time per kind of work of one row, most first, for a legend or a hover.
pub fn split(blocks: &[Block]) -> Vec<(Work, Millis)> {
    let mut sums: FxHashMap<Work, Millis> = FxHashMap::default();
    for block in blocks {
        *sums.entry(block.work).or_default() += block.took();
    }
    let mut sums: Vec<_> = sums.into_iter().collect();
    sums.sort_by(|a, b| b.1.total_cmp(&a.1));
    sums
}
