//! Who was at work when, on a line where long silences are squeezed.

use super::Actor;
use crate::insight::case::{Case, failure};
use crate::model::{Millis, Part};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Strip {
    pub lanes: Vec<Lane>,
    /// Places where a long silence was cut short, 0 to 1.
    pub cuts: Vec<f32>,
    scale: Vec<(Millis, Millis, f64)>,
    total: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    /// Place in the story's cast.
    pub who: usize,
    pub name: String,
    /// Stretches of work, 0 to 1.
    pub spans: Vec<(f32, f32)>,
    /// Calls that failed, 0 to 1.
    pub failures: Vec<f32>,
}

/// A silence longer than this share of the work is drawn as this share.
const SILENCE: f64 = 0.06;

impl Strip {
    pub(super) fn new(case: &Case, cast: &[Actor], moment: Millis) -> Self {
        let mut work: Vec<Vec<(Millis, Millis)>> = Vec::new();
        for record in &case.records {
            let mut spans: Vec<(Millis, Millis)> = Vec::new();
            for (message, assistant) in record.assistants() {
                let last = assistant.content.iter().filter_map(|part| match part {
                    Part::Tool(tool) => Some(tool.time.completed.unwrap_or(tool.time.created)),
                    _ => None,
                });
                let from = message.time.created;
                let to = message.time.completed.unwrap_or_else(|| last.fold(from, f64::max)).min(moment).max(from);
                match spans.last_mut().filter(|span| from - span.1 < 3_000.0) {
                    Some(span) => span.1 = span.1.max(to),
                    None => spans.push((from, to)),
                }
            }
            work.push(spans);
        }
        let mut all: Vec<(Millis, Millis)> = work.iter().flatten().copied().collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut busy: Vec<(Millis, Millis)> = Vec::new();
        for (from, to) in all {
            match busy.last_mut().filter(|last| from <= last.1) {
                Some(last) => last.1 = last.1.max(to),
                None => busy.push((from, to)),
            }
        }
        let worked: f64 = busy.iter().map(|(from, to)| to - from).sum::<f64>().max(1.0);
        let mut strip = Self::default();
        let mut cuts = Vec::new();
        for (ix, &(from, to)) in busy.iter().enumerate() {
            if let Some(&(_, before)) = ix.checked_sub(1).and_then(|ix| busy.get(ix)) {
                let gap = from - before;
                if gap > worked * SILENCE {
                    cuts.push(strip.total + worked * SILENCE / 2.0);
                }
                strip.total += gap.min(worked * SILENCE);
            }
            strip.scale.push((from, to, strip.total));
            strip.total += to - from;
        }
        strip.total = strip.total.max(1.0);
        strip.cuts = cuts.into_iter().map(|at| (at / strip.total) as f32).collect();
        for (who, record) in case.records.iter().enumerate() {
            let failed = record.calls().filter(|(_, tool)| failure(tool).is_some());
            strip.lanes.push(Lane {
                who,
                name: cast.get(who).map(|actor| actor.name.clone()).unwrap_or_default(),
                spans: work[who].iter().map(|&(from, to)| (strip.place(from), strip.place(to))).collect(),
                failures: failed
                    .map(|(_, tool)| strip.place(tool.time.completed.unwrap_or(tool.time.created)))
                    .collect(),
            });
        }
        strip.lanes.retain(|lane| !lane.spans.is_empty());
        strip
    }

    /// Where a time stands on the strip, 0 to 1.
    pub fn place(&self, at: Millis) -> f32 {
        let Some(&(from, to, start)) = self.scale.iter().rev().find(|(from, ..)| *from <= at) else { return 0.0 };
        ((start + (at.min(to) - from)) / self.total) as f32
    }
}
