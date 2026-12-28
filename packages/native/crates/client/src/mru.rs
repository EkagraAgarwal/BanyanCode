//! Which sessions to flip through, most recently used first.

use crate::model::Id;
use crate::store::Store;

/// The sessions the user opened, newest first.
#[derive(Default)]
pub struct Mru {
    opened: Vec<Id>,
}

impl Mru {
    pub fn touch(&mut self, id: &Id) {
        self.opened.retain(|known| known != id);
        self.opened.insert(0, id.clone());
    }

    /// Up to `most` sessions: the open one, those opened before it, then the rest by their last change.
    pub fn order(&self, store: &Store, open: Option<&Id>, most: usize) -> Vec<Id> {
        let roots: Vec<&Id> = store.roots().into_iter().map(|session| &session.info.id).collect();
        let mut order: Vec<Id> = Vec::new();
        for id in open.into_iter().chain(&self.opened).chain(roots.iter().copied()) {
            // Deleted and archived sessions are no roots any more. The open one always shows.
            let there = Some(id) == open && store.session(id).is_some() || roots.contains(&id);
            if there && !order.contains(id) {
                order.push(id.clone());
            }
        }
        order.truncate(most);
        order
    }
}

/// One flip through the sessions, from the first tap until the key is let go.
#[derive(Clone, Debug, PartialEq)]
pub struct Flip {
    pub ids: Vec<Id>,
    pub at: usize,
}

impl Flip {
    /// The first tap goes to the session before the open one, or the other way to the oldest.
    pub fn new(ids: Vec<Id>, open: Option<&Id>, back: bool) -> Option<Self> {
        if ids.is_empty() {
            return None;
        }
        let last = ids.len() - 1;
        let at = match (back, ids.first() == open) {
            (true, _) => last,
            (false, true) => 1.min(last),
            (false, false) => 0,
        };
        Some(Self { ids, at })
    }

    pub fn step(&mut self, back: bool) {
        let count = self.ids.len();
        self.at = (self.at + if back { count - 1 } else { 1 }) % count;
    }

    pub fn picked(&self) -> &Id {
        &self.ids[self.at]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Location, Millis, SessionInfo, SessionTime, Tokens};

    fn store(sessions: &[(&str, Option<&str>, Millis)]) -> Store {
        let mut store = Store::default();
        for &(id, parent, updated) in sessions {
            store.put_session(SessionInfo {
                id: id.into(),
                parent: parent.map(Id::from),
                project: String::new(),
                agent: None,
                model: None,
                cost: 0.0,
                tokens: Tokens::default(),
                outcome: None,
                time: SessionTime { updated, ..SessionTime::default() },
                title: None,
                metadata: Default::default(),
                revert: None,
                location: Location::default(),
            });
        }
        store
    }

    fn names(ids: &[Id]) -> Vec<&str> {
        ids.iter().map(|id| &**id).collect()
    }

    #[test]
    fn opened_sessions_come_before_changed_ones() {
        let mut store = store(&[("a", None, 1.0), ("b", None, 2.0), ("c", None, 3.0), ("d", None, 4.0)]);
        let mut mru = Mru::default();
        for id in ["b", "a", "b"] {
            mru.touch(&id.into());
        }
        let open = Id::from("b");
        assert_eq!(names(&mru.order(&store, Some(&open), 8)), ["b", "a", "d", "c"]);
        assert_eq!(names(&mru.order(&store, Some(&open), 2)), ["b", "a"]);
        assert_eq!(names(&mru.order(&store, None, 8)), ["b", "a", "d", "c"]);
        store.sessions.shift_remove("a");
        store.sessions.get_mut("d").unwrap().info.time.archived = Some(1.0);
        assert_eq!(names(&mru.order(&store, Some(&open), 8)), ["b", "c"]);
    }

    #[test]
    fn subagents_never_show() {
        let store = store(&[("a", None, 1.0), ("child", Some("a"), 9.0)]);
        let mut mru = Mru::default();
        mru.touch(&"child".into());
        assert_eq!(names(&mru.order(&store, None, 8)), ["a"]);
    }

    #[test]
    fn a_single_tap_goes_to_the_session_before() {
        let ids: Vec<Id> = ["a", "b", "c"].map(Id::from).to_vec();
        let open = Id::from("a");
        let mut flip = Flip::new(ids.clone(), Some(&open), false).unwrap();
        assert_eq!(&**flip.picked(), "b");
        flip.step(false);
        flip.step(false);
        assert_eq!(&**flip.picked(), "a");
        flip.step(true);
        assert_eq!(&**flip.picked(), "c");
        assert_eq!(&**Flip::new(ids.clone(), Some(&open), true).unwrap().picked(), "c");
        // On the new session screen the last used session is one tap away.
        assert_eq!(&**Flip::new(ids[..1].to_vec(), None, false).unwrap().picked(), "a");
        assert_eq!(&**Flip::new(ids[..1].to_vec(), Some(&open), false).unwrap().picked(), "a");
        assert_eq!(Flip::new(Vec::new(), None, false), None);
    }
}
