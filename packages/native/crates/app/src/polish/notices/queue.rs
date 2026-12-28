//! Which notices show now and for how much longer. Time is a parameter, in milliseconds.

/// More than this at once is a wall of text nobody reads.
pub const MOST: usize = 3;
/// What a notice still gets when the mouse leaves it, so it does not vanish under the hand.
const LINGER: u64 = 1500;

struct Shown<K> {
    key: K,
    /// None stays until it is closed.
    left: Option<u64>,
}

pub struct Queue<K> {
    shown: Vec<Shown<K>>,
    at: u64,
    held: bool,
}

impl<K> Default for Queue<K> {
    fn default() -> Self {
        Self { shown: Vec::new(), at: 0, held: false }
    }
}

impl<K: PartialEq> Queue<K> {
    /// Shows a notice for `stay`, or until closed. One that already shows keeps its place and starts over.
    pub fn show(&mut self, key: K, stay: Option<u64>, now: u64) {
        self.advance(now);
        if let Some(known) = self.shown.iter_mut().find(|shown| shown.key == key) {
            known.left = stay;
            return;
        }
        while self.shown.len() >= MOST {
            let oldest = self.shown.iter().position(|shown| shown.left.is_some()).unwrap_or(0);
            self.shown.remove(oldest);
        }
        self.shown.push(Shown { key, left: stay });
    }

    pub fn close(&mut self, key: &K, now: u64) {
        self.advance(now);
        self.shown.retain(|shown| shown.key != *key);
        self.settle();
    }

    /// Stops the clock while the user reads, and starts it again.
    pub fn hold(&mut self, held: bool, now: u64) {
        self.advance(now);
        if self.held && !held {
            for left in self.shown.iter_mut().filter_map(|shown| shown.left.as_mut()) {
                *left = (*left).max(LINGER);
            }
        }
        self.held = held;
        self.settle();
    }

    /// Lets time pass, and drops what has had its time.
    pub fn advance(&mut self, now: u64) {
        let passed = now.saturating_sub(self.at);
        self.at = self.at.max(now);
        if self.held {
            return;
        }
        self.shown.retain_mut(|shown| {
            let Some(left) = &mut shown.left else { return true };
            *left = left.saturating_sub(passed);
            *left > 0
        });
    }

    /// Time until the next notice leaves by itself.
    pub fn wait(&self) -> Option<u64> {
        if self.held {
            return None;
        }
        self.shown.iter().filter_map(|shown| shown.left).min()
    }

    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &K> {
        self.shown.iter().map(|shown| &shown.key)
    }

    pub fn shows(&self, key: &K) -> bool {
        self.keys().any(|known| known == key)
    }

    /// The mouse cannot leave a notice that is gone, so an empty corner never stays held.
    fn settle(&mut self) {
        self.held &= !self.shown.is_empty();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(queue: &Queue<&'static str>) -> Vec<&'static str> {
        queue.keys().copied().collect()
    }

    #[test]
    fn a_plain_notice_leaves_and_an_error_stays() {
        let mut queue = Queue::default();
        queue.show("saved", Some(6000), 100);
        queue.show("failed", None, 100);
        assert_eq!(queue.wait(), Some(6000));
        queue.advance(6099);
        assert_eq!(keys(&queue), ["saved", "failed"]);
        queue.advance(6100);
        assert_eq!(keys(&queue), ["failed"]);
        assert_eq!(queue.wait(), None);
        queue.close(&"failed", 9_000_000);
        assert!(keys(&queue).is_empty());
    }

    #[test]
    fn the_same_notice_keeps_its_place_and_starts_over() {
        let mut queue = Queue::default();
        queue.show("a", Some(6000), 0);
        queue.show("b", Some(6000), 1000);
        queue.show("a", Some(6000), 5000);
        assert_eq!(keys(&queue), ["a", "b"]);
        queue.advance(7000);
        assert_eq!(keys(&queue), ["a"]);
    }

    #[test]
    fn a_full_corner_gives_up_the_oldest_that_would_leave_anyway() {
        let mut queue = Queue::default();
        queue.show("error one", None, 0);
        queue.show("plain", Some(6000), 0);
        queue.show("error two", None, 0);
        queue.show("error three", None, 1);
        assert_eq!(keys(&queue), ["error one", "error two", "error three"]);
        queue.show("error four", None, 2);
        assert_eq!(keys(&queue), ["error two", "error three", "error four"]);
        queue.show("plain", Some(6000), 3);
        assert_eq!(keys(&queue), ["error three", "error four", "plain"]);
    }

    #[test]
    fn time_stands_still_under_the_mouse() {
        let mut queue = Queue::default();
        queue.show("a", Some(6000), 0);
        queue.hold(true, 5900);
        assert_eq!(queue.wait(), None);
        queue.show("b", Some(6000), 50_000);
        queue.advance(60_000);
        assert_eq!(keys(&queue), ["a", "b"]);
        queue.hold(false, 60_000);
        assert_eq!(queue.wait(), Some(1500));
        queue.advance(61_500);
        assert_eq!(keys(&queue), ["b"]);
    }

    #[test]
    fn closing_the_last_one_lets_go() {
        let mut queue = Queue::default();
        queue.show("a", None, 0);
        queue.hold(true, 10);
        queue.close(&"a", 20);
        queue.show("b", Some(6000), 30);
        assert_eq!(queue.wait(), Some(6000));
    }
}
