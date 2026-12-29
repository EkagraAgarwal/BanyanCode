use std::collections::HashSet;

use banyan_client::stress::{self, Size};
use banyan_client::{MessageBody, Part, Store};

const NOW: f64 = 1_767_225_600_000.0;

fn unique<'a>(ids: impl IntoIterator<Item = &'a str>) -> usize {
    let mut seen = HashSet::new();
    for id in ids {
        assert!(seen.insert(id.to_owned()), "{id} appears twice");
    }
    seen.len()
}

fn messages(store: &Store) -> usize {
    store.transcripts.values().map(|transcript| transcript.messages.len()).sum()
}

fn check(size: Size) {
    let seed = stress::seed(size, NOW);
    assert_eq!(seed.sessions.len(), size.agents + size.sessions);
    assert_eq!(seed.messages.len(), size.agents);
    assert!(seed.messages.iter().all(|(_, messages)| messages.len() == size.messages));
    assert_eq!(seed.files.len(), size.files);
    unique(seed.sessions.iter().map(|session| &*session.id));
    unique(seed.files.iter().map(|file| file.path.as_str()));
    unique(seed.files.iter().map(|file| file.id.as_str()));
    let nodes: HashSet<_> = seed.nodes.iter().map(|node| node.id.as_str()).collect();
    assert_eq!(unique(seed.nodes.iter().map(|node| node.id.as_str())), nodes.len());
    assert!(seed.edges.iter().all(|edge| nodes.contains(&*edge.from) && nodes.contains(&*edge.to)));

    let mut store = stress::store(&seed);
    assert_eq!(store.roots().len(), size.sessions + 1);
    assert_eq!(messages(&store), size.agents * size.messages);

    let events = stress::events(size, NOW);
    unique(events.iter().map(|event| event.id.as_str()));
    assert!(events.is_sorted_by(|a, b| a.created <= b.created));
    assert_eq!(stress::play(&mut store, &events), 0, "every event changes something");

    assert!(store.permissions.is_empty());
    assert!(store.inbox.values().all(Vec::is_empty));
    for id in store.sessions.keys() {
        assert!(!store.sessions[id].run.is_live(), "{id} still runs");
        assert!(id.starts_with("ses_root_") || &*store.root_of(id).unwrap().info.id == "ses_stress_0000");
    }
    assert!(messages(&store) > size.agents * size.messages);
    let all = store.transcripts.values().flat_map(|transcript| &transcript.messages);
    unique(all.clone().map(|message| &*message.id));
    for message in all {
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        assert!(message.time.completed.is_some(), "{} never ended", message.id);
        for part in &assistant.content {
            let Part::Tool(tool) = part else { continue };
            assert!(!tool.state.is_live(), "{} still runs", tool.id);
            assert!(tool.state.input().is_some_and(|input| input.as_object().is_some_and(|input| !input.is_empty())));
        }
    }
}

#[test]
fn small_sessions_fold() {
    check(Size::SMALL);
    check(Size { agents: 1, messages: 0, sessions: 0, files: 0 });
}

#[test]
fn large_sessions_fold() {
    check(Size::LARGE);
    assert!((4_900..5_100).contains(&(Size::LARGE.agents * Size::LARGE.messages)));
}

#[test]
fn the_same_size_gives_the_same_data() {
    let print = || {
        let seed = stress::seed(Size::SMALL, NOW);
        let events = stress::events(Size::SMALL, NOW);
        format!("{:?}{:?}{:?}{:?}{events:?}", seed.sessions, seed.messages, seed.edges, seed.diffs)
    };
    assert!(print() == print());
}

#[test]
fn events_interleave_agents() {
    let events = stress::events(Size::LARGE, NOW);
    let switches = events.windows(2).filter(|pair| pair[0].str("sessionID") != pair[1].str("sessionID")).count();
    assert!(switches * 2 > events.len(), "{switches} of {}", events.len());
}
