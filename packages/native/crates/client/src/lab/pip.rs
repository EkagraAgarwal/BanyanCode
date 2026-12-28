//! What the small window tells: how one session goes, what waits for the user, and what ended unseen.

use std::collections::HashMap;

use crate::model::{FormInfo, Id, Outcome, PermissionRequest};
use crate::store::{RunState, Store};

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Permission(PermissionRequest),
    Form(FormInfo),
}

impl Ask {
    pub fn id(&self) -> &str {
        match self {
            Self::Permission(ask) => &ask.id,
            Self::Form(form) => &form.id,
        }
    }

    pub fn session(&self) -> &Id {
        match self {
            Self::Permission(ask) => &ask.session,
            Self::Form(form) => &form.session,
        }
    }
}

/// One session with its subagents, in a few numbers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Glance {
    pub root: Option<Id>,
    pub title: String,
    pub working: usize,
    /// Agents that wait for an answer. They do not count as working.
    pub waiting: usize,
    pub failed: bool,
    pub asks: Vec<Ask>,
    /// Another session that waits for the user, and how many asks there are outside this one.
    pub elsewhere: Option<(Id, String)>,
    pub others: usize,
}

impl Glance {
    pub fn of(store: &Store, root: Option<&Id>) -> Self {
        let family = root.map(|root| family(store, root)).unwrap_or_default();
        let (asks, others): (Vec<Ask>, Vec<Ask>) = asks(store).partition(|ask| family.contains(ask.session()));
        let waits = |id: &Id| asks.iter().any(|ask| ask.session() == id);
        let live = |id: &Id| store.session(id).is_some_and(|session| session.run.is_live());
        let lead = root.and_then(|root| store.session(root));
        Self {
            root: root.cloned(),
            title: root.map(|root| title(store, root)).unwrap_or_default(),
            working: family.iter().filter(|id| live(id) && !waits(id)).count(),
            waiting: family.iter().filter(|id| waits(id)).count(),
            failed: lead.is_some_and(|lead| lead.run == RunState::Failed || lead.info.outcome == Some(Outcome::Failed)),
            elsewhere: others.first().map(|ask| {
                let id = lead_of(store, ask.session());
                let title = title(store, &id);
                (id, title)
            }),
            others: others.len(),
            asks,
        }
    }

    /// "3 working, 1 needs you".
    pub fn status(&self) -> String {
        let need = if self.waiting == 1 { "needs" } else { "need" };
        match (self.working, self.waiting) {
            (0, 0) if self.root.is_none() => "No session is open".to_owned(),
            (0, 0) if self.failed => "Stopped with an error".to_owned(),
            (0, 0) => "Nothing is running".to_owned(),
            (working, 0) => format!("{working} working"),
            (0, waiting) => format!("{waiting} {need} you"),
            (working, waiting) => format!("{working} working, {waiting} {need} you"),
        }
    }
}

fn asks(store: &Store) -> impl Iterator<Item = Ask> {
    let permissions = store.permissions.iter().cloned().map(Ask::Permission);
    permissions.chain(store.forms.iter().cloned().map(Ask::Form))
}

/// A session and all its subagents, parents before children.
pub fn family(store: &Store, root: &Id) -> Vec<Id> {
    let mut family = vec![root.clone()];
    let mut ix = 0;
    while ix < family.len() {
        for child in store.children(&family[ix]) {
            if !family.contains(&child.info.id) {
                family.push(child.info.id.clone());
            }
        }
        ix += 1;
    }
    family
}

pub fn title(store: &Store, id: &Id) -> String {
    store.session(id).and_then(|session| session.info.title.clone()).unwrap_or_else(|| "Untitled session".to_owned())
}

fn lead_of(store: &Store, id: &Id) -> Id {
    store.root_of(id).map_or_else(|| id.clone(), |root| root.info.id.clone())
}

/// Anything working or waiting, in any session.
pub fn busy(store: &Store) -> bool {
    !store.permissions.is_empty() || !store.forms.is_empty() || store.sessions.values().any(|one| one.run.is_live())
}

/// The session that needs the user most: one that waits, then one that works, then the last one used.
/// Stays with `current` as long as nothing else is more urgent, so the picture does not jump around.
pub fn neediest(store: &Store, current: Option<&Id>) -> Option<Id> {
    let keep = |found: &[Id]| current.filter(|id| found.contains(id)).or(found.first()).cloned();
    let waiting: Vec<Id> = asks(store).map(|ask| lead_of(store, ask.session())).collect();
    if let Some(id) = keep(&waiting) {
        return Some(id);
    }
    let mut live: Vec<_> = store.sessions.values().filter(|session| session.run.is_live()).collect();
    live.sort_by(|a, b| b.last_activity.total_cmp(&a.last_activity));
    let live: Vec<Id> = live.into_iter().map(|session| lead_of(store, &session.info.id)).collect();
    keep(&live)
        .or_else(|| current.filter(|id| store.session(id).is_some()).cloned())
        .or_else(|| store.roots().first().map(|root| root.info.id.clone()))
}

/// One line that stays until the user has seen it.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub session: Id,
    pub title: String,
    pub failed: bool,
}

/// Sessions that ended while the small window watched, newest last.
#[derive(Default)]
pub struct News {
    live: HashMap<Id, bool>,
    pub lines: Vec<Line>,
}

impl News {
    /// Takes note of what ended since the last call. A subagent that finishes is no news, because its lead goes on.
    pub fn update(&mut self, store: &Store) {
        self.lines.retain(|line| store.session(&line.session).is_some_and(|session| !session.run.is_live()));
        for session in store.sessions.values() {
            let id = &session.info.id;
            let was = self.live.insert(id.clone(), session.run.is_live()).unwrap_or(false);
            let failed = match session.run {
                RunState::Failed => true,
                RunState::Idle if session.info.parent.is_none() => false,
                _ => continue,
            };
            if was {
                self.lines.push(Line { session: id.clone(), title: title(store, id), failed });
            }
        }
    }

    pub fn seen(&mut self, session: &Id) {
        self.lines.retain(|line| line.session != *session);
    }
}

/// What a permission's action means, to follow "Wants to".
pub fn wish(action: &str) -> String {
    match action.split('.').next().unwrap_or_default() {
        "shell" | "bash" => "run a command".to_owned(),
        "edit" | "write" | "patch" => "change a file".to_owned(),
        "read" => "read a file".to_owned(),
        "webfetch" | "websearch" | "web" => "go online".to_owned(),
        "external_directory" => "work outside the project folder".to_owned(),
        "" => "continue".to_owned(),
        other => format!("use {}", other.replace('_', " ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (Store, Id) {
        let seed = crate::demo::seed(1_000_000_000.0);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        store.sessions.values_mut().for_each(|session| session.run = RunState::Idle);
        (store, seed.active)
    }

    fn run(store: &mut Store, id: &Id, state: RunState) {
        store.sessions.get_mut(id).unwrap().run = state;
    }

    fn ask(session: &Id) -> PermissionRequest {
        serde_json::from_value(serde_json::json!({ "id": format!("per_{session}"), "sessionID": session })).unwrap()
    }

    #[test]
    fn an_agent_that_waits_does_not_count_as_working() {
        let (mut store, lead) = store();
        let agents = family(&store, &lead);
        assert!(agents.len() > 3);
        assert_eq!(Glance::of(&store, Some(&lead)).status(), "Nothing is running");
        agents.iter().for_each(|id| run(&mut store, id, RunState::Working));
        store.permissions.push(ask(&agents[1]));
        let glance = Glance::of(&store, Some(&lead));
        assert_eq!(glance.status(), format!("{} working, 1 needs you", agents.len() - 1));
        assert_eq!(glance.asks[0].session(), &agents[1]);
        assert_eq!(glance.others, 0);
    }

    #[test]
    fn asks_of_other_sessions_are_named_but_not_counted() {
        let (mut store, lead) = store();
        let other = store.roots().iter().map(|root| root.info.id.clone()).find(|id| *id != lead).unwrap();
        store.permissions.push(ask(&other));
        let glance = Glance::of(&store, Some(&lead));
        assert_eq!((glance.waiting, glance.asks.len(), glance.others), (0, 0, 1));
        assert_eq!(glance.elsewhere, Some((other.clone(), title(&store, &other))));
    }

    #[test]
    fn the_neediest_waits_before_it_works_and_does_not_jump() {
        let (mut store, lead) = store();
        let others: Vec<Id> =
            store.roots().iter().map(|root| root.info.id.clone()).filter(|id| *id != lead).take(2).collect();
        assert_eq!(neediest(&store, Some(&others[1])), Some(others[1].clone()));
        run(&mut store, &others[0], RunState::Working);
        assert_eq!(neediest(&store, Some(&others[1])), Some(others[0].clone()));
        run(&mut store, &lead, RunState::Working);
        store.sessions.get_mut(&lead).unwrap().last_activity = f64::MAX;
        assert_eq!(neediest(&store, Some(&others[0])), Some(others[0].clone()));
        assert_eq!(neediest(&store, None), Some(lead.clone()));
        let child = family(&store, &lead)[1].clone();
        store.permissions.push(ask(&child));
        assert_eq!(neediest(&store, Some(&others[0])), Some(lead));
    }

    #[test]
    fn news_comes_once_and_goes_when_seen_or_resumed() {
        let (mut store, lead) = store();
        let child = family(&store, &lead)[1].clone();
        let mut news = News::default();
        news.update(&store);
        run(&mut store, &lead, RunState::Working);
        run(&mut store, &child, RunState::Working);
        news.update(&store);
        run(&mut store, &child, RunState::Idle);
        news.update(&store);
        assert!(news.lines.is_empty());
        run(&mut store, &lead, RunState::Failed);
        news.update(&store);
        news.update(&store);
        assert_eq!(news.lines.len(), 1);
        assert!(news.lines[0].failed);
        run(&mut store, &lead, RunState::Thinking);
        news.update(&store);
        assert!(news.lines.is_empty());
        run(&mut store, &lead, RunState::Idle);
        news.update(&store);
        assert!(!news.lines[0].failed);
        news.seen(&lead);
        assert!(news.lines.is_empty());
    }

    #[test]
    fn busy_means_working_or_waiting() {
        let (mut store, lead) = store();
        assert!(!busy(&store));
        store.permissions.push(ask(&lead));
        assert!(busy(&store));
        store.permissions.clear();
        run(&mut store, &lead, RunState::Retrying);
        assert!(busy(&store));
    }

    #[test]
    fn wishes_read_as_plain_words() {
        assert_eq!(wish("shell.execute"), "run a command");
        assert_eq!(wish("code_find"), "use code find");
    }
}
