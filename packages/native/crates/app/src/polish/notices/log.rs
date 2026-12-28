//! What was said this session, with repeats and bursts folded into one entry.

use std::collections::VecDeque;

use banyan_client::Millis;

use crate::state;

const KEPT: usize = 100;
/// Reads that fail for one reason this close together are one problem.
const BURST: Millis = 1500.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: u64,
    pub text: String,
    pub tone: Tone,
    pub times: u32,
    pub at: Millis,
    /// What the app tried to read, when that is what failed. Reading again changes nothing.
    pub reads: Vec<String>,
}

/// The action and the reason in "Could not list sessions: no answer."
fn failure(text: &str) -> Option<(&str, &str)> {
    text.strip_prefix("Could not ")?.split_once(": ")
}

fn summary(reads: &[String], reason: &str) -> String {
    let first = reads.first().map(String::as_str).unwrap_or_default();
    match reads.len() {
        0 | 1 => format!("Could not {first}: {reason}"),
        2 => format!("Could not {first} and 1 more thing: {reason}"),
        many => format!("Could not {first} and {} more things: {reason}", many - 1),
    }
}

#[derive(Default)]
pub struct Log {
    /// Oldest first.
    entries: VecDeque<Entry>,
    last: u64,
}

impl Log {
    /// Files a notice and answers which entry holds it. `showing` tells whether an entry is on screen.
    pub fn add(&mut self, text: &str, now: Millis, showing: impl Fn(u64) -> bool) -> u64 {
        let failed = failure(text);
        let read = failed.filter(|(what, _)| state::is_read(what));
        let newest = self.entries.back().map(|entry| entry.id);
        if let Some(known) = self
            .entries
            .iter_mut()
            .rev()
            .find(|entry| entry.text == text && (Some(entry.id) == newest || showing(entry.id)))
        {
            known.times += 1;
            known.at = now;
            return known.id;
        }
        if let Some((what, reason)) = read
            && let Some(newest) = self.entries.back_mut()
            && now - newest.at < BURST
            && !newest.reads.is_empty()
            && failure(&newest.text).is_some_and(|(_, known)| known == reason)
        {
            if !newest.reads.iter().any(|known| known == what) {
                newest.reads.push(what.to_owned());
                newest.text = summary(&newest.reads, reason);
            }
            return newest.id;
        }
        self.last += 1;
        self.entries.push_back(Entry {
            id: self.last,
            text: text.to_owned(),
            tone: if failed.is_some() { Tone::Error } else { Tone::Plain },
            times: 1,
            at: now,
            reads: read.map(|(what, _)| what.to_owned()).into_iter().collect(),
        });
        if self.entries.len() > KEPT {
            self.entries.pop_front();
        }
        self.last
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AWAY: &str = "Could not reach the BanyanCode service.";

    fn text(log: &Log, id: u64) -> (&str, u32) {
        log.get(id).map(|entry| (entry.text.as_str(), entry.times)).unwrap_or_default()
    }

    #[test]
    fn the_same_text_counts_while_it_shows_or_is_the_newest() {
        let mut log = Log::default();
        let first = log.add("Could not stop the agent: no.", 0.0, |_| false);
        assert_eq!(log.add("Could not stop the agent: no.", 60_000.0, |_| false), first);
        assert_eq!(text(&log, first), ("Could not stop the agent: no.", 2));
        let other = log.add("Copied.", 60_001.0, |_| false);
        assert_ne!(first, other);
        assert_eq!(log.add("Could not stop the agent: no.", 60_002.0, |id| id == first), first);
        assert_ne!(log.add("Could not stop the agent: no.", 60_003.0, |_| false), first);
    }

    #[test]
    fn reads_that_fail_together_are_one_entry() {
        let mut log = Log::default();
        let id = log.add(&format!("Could not list sessions: {AWAY}"), 0.0, |_| true);
        assert_eq!(log.add(&format!("Could not list projects: {AWAY}"), 10.0, |_| true), id);
        assert_eq!(text(&log, id).0, format!("Could not list sessions and 1 more thing: {AWAY}"));
        assert_eq!(log.add(&format!("Could not list models: {AWAY}"), 20.0, |_| true), id);
        assert_eq!(log.add(&format!("Could not list models: {AWAY}"), 30.0, |_| true), id);
        assert_eq!(text(&log, id), (format!("Could not list sessions and 2 more things: {AWAY}").as_str(), 1));
        assert_eq!(log.get(id).map(|entry| entry.reads.len()), Some(3));
    }

    #[test]
    fn another_reason_a_later_time_or_an_action_stands_alone() {
        let mut log = Log::default();
        let id = log.add("Could not list sessions: one.", 0.0, |_| true);
        assert_ne!(log.add("Could not list projects: two.", 10.0, |_| true), id);
        let next = log.add("Could not list models: two.", 5000.0, |_| true);
        assert_eq!(text(&log, next).0, "Could not list models: two.");
        let action = log.add("Could not delete the session: two.", 5001.0, |_| true);
        assert_ne!(action, next);
        assert!(log.get(action).is_some_and(|entry| entry.reads.is_empty() && entry.tone == Tone::Error));
    }

    #[test]
    fn only_failures_are_errors() {
        let mut log = Log::default();
        let id = log.add("Checks are not available in the demo.", 0.0, |_| false);
        assert_eq!(log.get(id).map(|entry| entry.tone), Some(Tone::Plain));
    }

    #[test]
    fn old_entries_make_room() {
        let mut log = Log::default();
        for n in 0..150 {
            log.add(&format!("Notice {n}"), n as Millis, |_| false);
        }
        assert_eq!(log.entries.len(), KEPT);
        assert_eq!(log.entries.front().map(|entry| entry.text.as_str()), Some("Notice 50"));
    }
}
