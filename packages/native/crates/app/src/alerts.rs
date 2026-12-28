//! System notifications: an agent finished, failed, or waits for an answer while the user looks elsewhere.

use std::collections::{HashMap, HashSet};

use banyan_client::store::{Session, Store};
use banyan_client::{Id, RunState};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub session: Id,
    pub title: String,
    pub body: String,
}

/// What was already known, so each change is told once.
#[derive(Default)]
pub struct Alerts {
    live: HashMap<Id, bool>,
    asked: HashSet<String>,
}

impl Alerts {
    /// The alerts for whatever changed since the last call. The first call only takes note.
    ///
    /// Subagents stay quiet when they finish, because their lead goes on, but not when they ask.
    pub fn next(&mut self, store: &Store) -> Vec<Alert> {
        let mut alerts = Vec::new();
        for session in store.sessions.values().filter(|session| session.info.parent.is_none()) {
            let live = session.run.is_live();
            let was = self.live.insert(session.info.id.clone(), live).unwrap_or(false);
            let title = match session.run {
                RunState::Idle if was => "Done",
                RunState::Failed if was => "Stopped with an error",
                _ => continue,
            };
            alerts.push(Alert { session: session.info.id.clone(), title: title.into(), body: name(session) });
        }
        let permissions = store.permissions.iter().map(|ask| (&ask.id, &ask.session, "Needs your permission"));
        let forms = store.forms.iter().map(|form| (&form.id, &form.session, "Has a question for you"));
        let open: Vec<_> = permissions.chain(forms).collect();
        self.asked.retain(|id| open.iter().any(|(known, ..)| *known == id));
        for (id, session, title) in open {
            if self.asked.insert(id.clone()) {
                let body = store.session(session).map(name).unwrap_or_default();
                alerts.push(Alert { session: session.clone(), title: title.into(), body });
            }
        }
        alerts
    }
}

fn name(session: &Session) -> String {
    session.info.title.clone().unwrap_or_else(|| "Untitled session".into())
}

#[cfg(test)]
mod tests {
    use banyan_client::demo;

    use super::*;

    fn store() -> (Store, Id) {
        let seed = demo::seed(1_000_000.0);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for session in store.sessions.values_mut() {
            session.run = RunState::Idle;
        }
        (store, seed.active)
    }

    fn run(store: &mut Store, id: &Id, state: RunState) {
        store.sessions.get_mut(id).unwrap().run = state;
    }

    #[test]
    fn tells_once_that_a_session_finished() {
        let (mut store, id) = store();
        let mut alerts = Alerts::default();
        assert_eq!(alerts.next(&store), []);
        run(&mut store, &id, RunState::Writing);
        assert_eq!(alerts.next(&store), []);
        run(&mut store, &id, RunState::Idle);
        let told = alerts.next(&store);
        assert_eq!(told.len(), 1);
        assert_eq!((told[0].session.clone(), told[0].title.as_str()), (id, "Done"));
        assert_eq!(alerts.next(&store), []);
    }

    #[test]
    fn stays_quiet_when_the_user_stopped_it() {
        let (mut store, id) = store();
        let mut alerts = Alerts::default();
        run(&mut store, &id, RunState::Working);
        alerts.next(&store);
        run(&mut store, &id, RunState::Interrupted);
        assert_eq!(alerts.next(&store), []);
    }

    #[test]
    fn a_subagent_finishing_is_not_news() {
        let (mut store, id) = store();
        let child = store.children(&id)[0].info.id.clone();
        let mut alerts = Alerts::default();
        run(&mut store, &child, RunState::Working);
        alerts.next(&store);
        run(&mut store, &child, RunState::Idle);
        assert_eq!(alerts.next(&store), []);
    }
}
