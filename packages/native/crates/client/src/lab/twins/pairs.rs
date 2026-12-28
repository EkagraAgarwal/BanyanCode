//! Which sessions are worth putting side by side.

use std::collections::BTreeSet;

use crate::model::{Id, MessageBody, Millis};
use crate::store::{Session, Store};

/// Two attempts started this close together were a race, not a retry.
const RACE: Millis = 5.0 * 60_000.0;

/// Why two sessions belong together, closest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kin {
    Race,
    Fork,
    SameTitle,
    SamePrompt,
    Different,
}

impl Kin {
    pub fn label(self) -> &'static str {
        match self {
            Self::Race => "Race",
            Self::Fork => "Fork",
            Self::SameTitle => "Same title",
            Self::SamePrompt => "Same first message",
            Self::Different => "Different tasks",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    /// The older one.
    pub left: Id,
    pub right: Id,
    pub kin: Kin,
}

/// Up to `most` pairs of a project's sessions. Alike ones come first; without any, the two last used ones.
pub fn pairs(store: &Store, project: Option<&str>, most: usize) -> Vec<Pair> {
    let mut sessions: Vec<Facts> = store
        .sessions
        .values()
        .filter(|session| session.info.time.archived.is_none())
        .filter(|session| project.is_none_or(|project| session.info.project == project))
        .map(|session| Facts::of(store, session))
        .collect();
    sessions.sort_by(|a, b| b.updated.total_cmp(&a.updated));
    let mut found = Vec::new();
    for (ix, a) in sessions.iter().enumerate() {
        found.extend(sessions[ix + 1..].iter().filter_map(|b| Some(a.beside(b, a.kin(b)?))));
    }
    found.sort_by_key(|pair| pair.kin);
    found.truncate(most);
    if found.is_empty() {
        // A session without steps would leave one half of the picture empty.
        let mut roots = sessions.iter().filter(|one| one.parent.is_none());
        if let (Some(a), Some(b)) = (roots.next(), roots.next()) {
            found.push(a.beside(b, Kin::Different));
        }
    }
    found
}

/// How two sessions the user picked by hand belong together.
pub fn kin(store: &Store, a: &Id, b: &Id) -> Kin {
    let facts = |id: &Id| store.session(id).map(|session| Facts::of(store, session));
    facts(a).zip(facts(b)).and_then(|(a, b)| a.kin(&b)).unwrap_or(Kin::Different)
}

struct Facts {
    id: Id,
    parent: Option<Id>,
    /// Without the mark a fork gets.
    title: String,
    fork: bool,
    prompt: String,
    created: Millis,
    updated: Millis,
}

impl Facts {
    fn of(store: &Store, session: &Session) -> Self {
        let info = &session.info;
        let full = info.title.as_deref().unwrap_or_default().trim();
        let title = fork_of(full);
        let first = store.transcript(&info.id).filter(|known| known.older.is_none()).and_then(|known| {
            known.messages.iter().find_map(|message| match &message.body {
                MessageBody::User { text, .. } | MessageBody::Synthetic { text, .. } => {
                    Some(text.trim().to_lowercase())
                }
                _ => None,
            })
        });
        Self {
            id: info.id.clone(),
            parent: info.parent.clone(),
            title: title.unwrap_or(full).to_lowercase(),
            fork: title.is_some(),
            prompt: first.unwrap_or_default(),
            created: info.time.created,
            updated: info.time.updated,
        }
    }

    fn kin(&self, other: &Self) -> Option<Kin> {
        // A helper is part of its lead's work, so only helpers of one lead compete.
        if self.parent != other.parent {
            return None;
        }
        let title = !self.title.is_empty() && self.title == other.title;
        let prompt = !self.prompt.is_empty() && self.prompt == other.prompt;
        if title && (self.fork || other.fork) {
            return Some(Kin::Fork);
        }
        if (title || prompt) && (self.created - other.created).abs() <= RACE {
            return Some(Kin::Race);
        }
        title.then_some(Kin::SameTitle).or(prompt.then_some(Kin::SamePrompt))
    }

    fn beside(&self, other: &Self, kin: Kin) -> Pair {
        let (left, right) = if self.created <= other.created { (self, other) } else { (other, self) };
        Pair { left: left.id.clone(), right: right.id.clone(), kin }
    }
}

/// The title a fork had before the server marked it with "(fork #1)".
fn fork_of(title: &str) -> Option<&str> {
    let (source, mark) = title.rsplit_once(" (fork #")?;
    let number = mark.strip_suffix(')')?;
    (!number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())).then_some(source)
}

/// Every file both changed.
pub fn shared(a: &BTreeSet<String>, b: &BTreeSet<String>) -> Vec<String> {
    a.intersection(b).cloned().collect()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn store(sessions: &[(&str, &str, f64, Value)]) -> Store {
        let mut store = Store::default();
        for (id, title, created, extra) in sessions {
            let mut value = json!({
                "id": id, "title": title, "projectID": "p",
                "time": { "created": created * 60_000.0, "updated": created * 60_000.0 },
            });
            for (key, extra) in extra.as_object().into_iter().flatten() {
                value[key.as_str()] = extra.clone();
            }
            store.put_session(serde_json::from_value(value).unwrap());
        }
        store
    }

    fn told(store: &Store) -> Vec<(String, String, Kin)> {
        pairs(store, Some("p"), 9)
            .into_iter()
            .map(|pair| (pair.left.to_string(), pair.right.to_string(), pair.kin))
            .collect()
    }

    #[test]
    fn alike_sessions_come_first_and_the_older_one_stands_left() {
        let store = store(&[
            ("retry", "Fix login", 600.0, json!({})),
            ("first", "fix login", 10.0, json!({})),
            ("fast", "Add export", 21.0, json!({})),
            ("slow", "Add export", 20.0, json!({})),
            ("fork", "Dark mode (fork #2)", 90.0, json!({})),
            ("source", "Dark mode", 30.0, json!({})),
            ("else", "Add export", 20.0, json!({ "projectID": "q" })),
        ]);
        assert_eq!(
            told(&store),
            [
                ("slow".into(), "fast".into(), Kin::Race),
                ("source".into(), "fork".into(), Kin::Fork),
                ("first".into(), "retry".into(), Kin::SameTitle),
            ]
        );
    }

    #[test]
    fn without_alike_ones_the_last_two_stand_in_as_different_tasks() {
        let store = store(&[
            ("a", "One", 1.0, json!({})),
            ("b", "Two", 2.0, json!({})),
            ("c", "Three", 3.0, json!({})),
            ("help", "Two", 4.0, json!({ "parentID": "c" })),
        ]);
        assert_eq!(told(&store), [("b".into(), "c".into(), Kin::Different)]);
        assert!(told(&Store::default()).is_empty());
    }

    #[test]
    fn helpers_of_one_lead_can_race() {
        let store = store(&[
            ("lead", "Task", 1.0, json!({})),
            ("x", "Try it", 2.0, json!({ "parentID": "lead" })),
            ("y", "Try it", 3.0, json!({ "parentID": "lead" })),
        ]);
        assert_eq!(told(&store), [("x".into(), "y".into(), Kin::Race)]);
        assert_eq!(kin(&store, &"lead".into(), &"x".into()), Kin::Different);
    }

    #[test]
    fn the_same_first_message_is_enough() {
        let mut store = store(&[("a", "One", 1.0, json!({})), ("b", "Two", 90.0, json!({}))]);
        for id in ["a", "b"] {
            let message = json!({ "id": format!("m{id}"), "type": "user", "text": "Make it fast " });
            store.set_messages(&id.into(), vec![serde_json::from_value(message).unwrap()], None);
        }
        assert_eq!(told(&store), [("a".into(), "b".into(), Kin::SamePrompt)]);
    }
}
